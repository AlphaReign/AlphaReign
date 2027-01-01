//! Converts a video in a library with ffmpeg, as its library asks: another video format, a
//! smaller picture, another sound format, another file type.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use ar_catalog::Conversion;
use ar_db::now;
use ar_db::rusqlite::{self, OptionalExtension, params};
use serde_json::{Value, json};

use crate::{ImportError, ImportResult, Importer, JOB_LIBRARY_CHANGED};

/// Job that converts the files of one item: `{"itemId": 1}`.
pub const JOB_CONVERT: &str = "convert_item";

/// What has to change in a file. All false means the file is as the library wants it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Needed {
    pub video: bool,
    pub audio: bool,
    pub container: bool,
}

impl Needed {
    pub fn anything(self) -> bool {
        self.video || self.audio || self.container
    }
}

/// Compare what ffprobe says about a file with what the library wants.
pub fn needed(convert: &Conversion, info: &Value, extension: &str) -> Needed {
    let codec = info["videoCodec"].as_str().unwrap_or_default();
    let wanted_codec = match convert.video.as_str() {
        "h264" => "h264",
        "h265" => "hevc",
        _ => "",
    };
    let too_large = convert.max_height > 0 && info["height"].as_i64().is_some_and(|h| h > convert.max_height);
    let sound = info["audioCodec"].as_str().unwrap_or_default();
    Needed {
        video: !wanted_codec.is_empty() && (codec != wanted_codec || too_large),
        audio: convert.audio != "keep" && !sound.is_empty() && sound != convert.audio,
        container: !extension.eq_ignore_ascii_case(&convert.container),
    }
}

fn extension_of(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// The ffmpeg arguments between the input and the output file.
pub fn ffmpeg_arguments(convert: &Conversion, needed: Needed, with_subtitles: bool) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    let mut push = |parts: &[&str]| args.extend(parts.iter().map(|p| p.to_string()));
    // The first video stream, every sound stream, and the subtitles when the file type can hold them.
    push(&["-map", "0:v:0", "-map", "0:a?"]);
    if with_subtitles {
        push(&["-map", "0:s?"]);
    }
    if needed.video {
        // A lower number is a better picture and a larger file.
        let (encoder, quality) = match (convert.video.as_str(), convert.quality.as_str()) {
            ("h265", "high") => ("libx265", "20"),
            ("h265", "small") => ("libx265", "28"),
            ("h265", _) => ("libx265", "24"),
            (_, "high") => ("libx264", "18"),
            (_, "small") => ("libx264", "26"),
            _ => ("libx264", "22"),
        };
        push(&["-c:v", encoder, "-preset", "medium", "-crf", quality, "-pix_fmt", "yuv420p"]);
        if convert.max_height > 0 {
            // Never larger than it was; the width follows and stays even.
            let scale = format!("scale=-2:'min({},ih)'", convert.max_height);
            push(&["-vf", &scale]);
        }
        if encoder == "libx265" && convert.container == "mp4" {
            // Without this mark Apple players do not open H.265 in an MP4 file.
            push(&["-tag:v", "hvc1"]);
        }
    } else {
        push(&["-c:v", "copy"]);
    }
    if needed.audio {
        match convert.audio.as_str() {
            "ac3" => push(&["-c:a", "ac3", "-b:a", "640k"]),
            _ => push(&["-c:a", "aac", "-ac", "2", "-b:a", "192k"]),
        }
    } else {
        push(&["-c:a", "copy"]);
    }
    if with_subtitles {
        // MP4 holds text subtitles in its own form only.
        push(&["-c:s", if convert.container == "mp4" { "mov_text" } else { "copy" }]);
    }
    if convert.container == "mp4" {
        push(&["-movflags", "+faststart"]);
    }
    args
}

async fn run_ffmpeg(ffmpeg: &Path, source: &Path, arguments: &[String], target: &Path) -> Result<(), String> {
    let output = tokio::process::Command::new(ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-i"])
        .arg(source)
        .args(arguments)
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "ffmpeg is not installed on this computer".to_string()
            } else {
                format!("ffmpeg could not be started: {e}")
            }
        })?;
    if output.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&output.stderr);
    let last = said.lines().rev().find(|line| !line.trim().is_empty()).unwrap_or("no reason given");
    Err(format!("ffmpeg stopped: {}", last.trim()))
}

impl Importer {
    /// Items with a file that no conversion has looked at, each with its library, oldest first.
    fn not_converted(&self) -> ImportResult<Vec<(i64, i64)>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT f.item_id, f.library_id FROM media_file f JOIN library l ON l.id = f.library_id
              WHERE l.convert IS NOT NULL AND l.kind != 'music' AND f.deleted_at IS NULL AND f.converted_at IS NULL
                AND NOT EXISTS (SELECT 1 FROM hands_off h JOIN media_file o ON o.item_id = h.item_id
                                 WHERE o.library_id = f.library_id AND o.path = f.path AND o.deleted_at IS NULL)
              GROUP BY f.item_id ORDER BY min(f.id)",
        )?;
        Ok(stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?)
    }

    /// The files that wait for a conversion, each with what has to change in it, as far as what was read of it
    /// before says; none when nobody has read it. Converts nothing and reads no file.
    pub fn would_convert(&self) -> ImportResult<Vec<(i64, Option<Needed>)>> {
        let mut out = Vec::new();
        for (item_id, _) in self.not_converted()? {
            for (file_id, library_id, relative) in self.files_of_item(item_id)? {
                let Some(convert) = self.catalog.library(library_id)?.convert else { continue };
                let info: Option<String> =
                    self.db
                        .read()?
                        .query_row("SELECT media_info FROM media_file WHERE id = ?1", [file_id], |r| r.get(0))?;
                let info = info.and_then(|info| serde_json::from_str::<Value>(&info).ok());
                let needed = info.map(|info| needed(&convert, &info, &extension_of(Path::new(&relative))));
                if needed.is_none_or(Needed::anything) {
                    out.push((file_id, needed));
                }
            }
        }
        Ok(out)
    }

    /// The items with a file that waits to be converted, oldest first, skipping items currently playing
    /// and libraries whose disk is not mounted right now.
    pub fn items_to_convert(&self, limit: i64) -> ImportResult<Vec<i64>> {
        let candidates = self.not_converted()?;
        let mut mounted: std::collections::HashMap<i64, bool> = std::collections::HashMap::new();
        let mut out = Vec::new();
        let want = limit.max(0) as usize;
        for (item_id, library_id) in candidates {
            if out.len() >= want {
                break;
            }
            let online = *mounted.entry(library_id).or_insert_with(|| {
                self.catalog.library(library_id).ok().is_some_and(|lib| {
                    let root = self.catalog.library_path(&lib);
                    std::fs::read_dir(&root).is_ok_and(|mut entries| entries.next().is_some())
                })
            });
            if online && !self.lifecycle.is_item_active(item_id) {
                out.push(item_id);
            }
        }
        Ok(out)
    }

    /// Convert the video files of an item, when its library asks for it. Returns what was done,
    /// in words for the job list.
    pub async fn convert_item(&self, item_id: i64) -> ImportResult<String> {
        if self.lifecycle.is_item_active(item_id) {
            return Ok("someone is watching this item right now; it will be converted later".into());
        }
        if let Some(why) = ar_db::hands_off::reason_for_item(&*self.db.read()?, item_id)? {
            return Ok(why);
        }
        let files = self.files_of_item(item_id)?;
        let mut done: Vec<String> = Vec::new();
        for (file_id, library_id, relative) in files {
            let library = self.catalog.library(library_id)?;
            let Some(convert) = library.convert.clone() else { return Ok("the library does not convert".into()) };
            let root = self.catalog.library_path(&library);
            done.push(self.convert_file(file_id, &library, &root, &relative, &convert).await?);
        }
        Ok(if done.is_empty() { "the item has no file".into() } else { done.join("; ") })
    }

    /// The files of an item: id, library, path in it.
    fn files_of_item(&self, item_id: i64) -> ImportResult<Vec<(i64, i64, String)>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT id, library_id, path FROM media_file WHERE item_id = ?1 AND deleted_at IS NULL ORDER BY id",
        )?;
        Ok(stmt.query_map([item_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?)
    }

    async fn convert_file(
        &self,
        file_id: i64,
        library: &ar_catalog::Library,
        root: &Path,
        relative: &str,
        convert: &Conversion,
    ) -> ImportResult<String> {
        let source = root.join(relative);
        if !source.is_file() {
            // The disk of the library may not be connected now. Nothing is said about the file.
            if std::fs::read_dir(root).map_or(true, |mut entries| entries.next().is_none()) {
                return Err(ImportError::Unusable("the folder of the library cannot be read now".into()));
            }
            return Ok("the file is not there now".into());
        }
        let extension = extension_of(&source);
        let mark = |media_info: Option<&Value>, path: &str, size: Option<u64>| -> ImportResult<()> {
            // A file that holds two episodes has a row for each: all of them follow the file.
            self.db.write().execute(
                "UPDATE media_file SET converted_at = ?1, path = ?2,
                        size_bytes = coalesce(?3, size_bytes), media_info = coalesce(?4, media_info)
                  WHERE library_id = ?5 AND path = ?6 AND deleted_at IS NULL",
                params![now(), path, size.map(|s| s as i64), media_info.map(Value::to_string), library.id, relative],
            )?;
            Ok(())
        };
        let Some(info) = (self.read_facts)(source.clone()).await.map(|f| f.to_json()) else {
            // If ffprobe exists and still cannot parse the file, mark it checked so the 20-item
            // conversion queue does not stall forever on the same corrupt file.
            match (self.check_video)(source.clone()).await {
                crate::facts::VideoCheck::CannotCheck(why) => return Err(ImportError::Unusable(why)),
                _ => {
                    mark(None, relative, None)?;
                    return Ok("the file could not be read with ffprobe, so it was left as it is".into());
                }
            }
        };
        let needed = needed(convert, &info, &extension);
        if !needed.anything() {
            mark(None, relative, None)?;
            return Ok("it is already as the library wants it".into());
        }

        let stem = source.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "video".into());
        let folder = source.parent().unwrap_or(root).to_path_buf();
        let working: PathBuf = folder.join(format!("{stem}.converting.{}", convert.container));
        let _ = std::fs::remove_file(&working);
        let target: PathBuf = folder.join(format!("{stem}.{}", convert.container));
        let ffmpeg = (self.ffmpeg)();
        tracing::info!(file = %source.display(), ?needed, "converting");
        // Subtitles as pictures cannot go in an MP4 file: a second try leaves the subtitles out.
        let mut result = run_ffmpeg(&ffmpeg, &source, &ffmpeg_arguments(convert, needed, true), &working).await;
        if result.is_err() && convert.container == "mp4" {
            result = run_ffmpeg(&ffmpeg, &source, &ffmpeg_arguments(convert, needed, false), &working).await;
        }
        if let Err(reason) = result {
            let _ = std::fs::remove_file(&working);
            let lower = reason.to_ascii_lowercase();
            let transient_io = lower.contains("no space left")
                || lower.contains("disk quota")
                || lower.contains("input/output error")
                || lower.contains("enospc");
            if reason.contains("not installed") || reason.contains("could not be started") || transient_io {
                // Nothing is wrong with the file: retry later when ffmpeg or disk space is available.
                return Err(ImportError::Unusable(reason));
            }
            // ffmpeg refuses this file. It stays as it is and is not tried again and again.
            tracing::warn!(file = %source.display(), %reason, "a file could not be converted");
            mark(None, relative, None)?;
            return Ok(format!("it could not be converted and stays as it is ({reason})"));
        }
        // The file may have been watched and removed while ffmpeg worked.
        let still_there: Option<i64> = self
            .db
            .read()?
            .query_row("SELECT id FROM media_file WHERE id = ?1 AND deleted_at IS NULL", [file_id], |r| r.get(0))
            .optional()?;
        if still_there.is_none() || !source.exists() {
            let _ = std::fs::remove_file(&working);
            return Ok("the file was removed while it was converted".into());
        }
        // If someone started watching while ffmpeg worked, leave the source file untouched for now.
        let shared_items: Vec<i64> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT DISTINCT item_id FROM media_file WHERE library_id = ?1 AND path = ?2 AND deleted_at IS NULL",
            )?;
            stmt.query_map(params![library.id, relative], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        // Its takeover may have been undone while ffmpeg worked.
        for item in &shared_items {
            if let Some(why) = ar_db::hands_off::reason_for_item(&*self.db.read()?, *item)? {
                let _ = std::fs::remove_file(&working);
                return Ok(why);
            }
        }
        if shared_items.iter().any(|id| self.lifecycle.is_item_active(*id)) {
            let _ = std::fs::remove_file(&working);
            return Ok("someone started watching while it was converted; left for later".into());
        }
        if target != source && target.exists() && !crate::rename::same_entry(&source, &target) {
            let _ = std::fs::remove_file(&working);
            mark(None, relative, None)?;
            return Ok("another file has the name it would get, so it was left as it is".into());
        }
        let new_size = std::fs::metadata(&working)?.len();
        let old_size = std::fs::metadata(&source)?.len();
        // What came with a takeover is never lost by this: the original is kept, as a replaced file is.
        let taken_over = shared_items
            .iter()
            .map(|id| ar_db::hands_off::came_with_it(&self.db, *id))
            .collect::<Result<Vec<_>, _>>()?;
        let kept = match taken_over.contains(&true) {
            true => Some(keep_original(root, relative)?),
            false => None,
        };
        std::fs::rename(&working, &target)?;
        if target != source && source.exists() {
            std::fs::remove_file(&source)?;
        }
        let new_relative = match relative.rsplit_once('/') {
            Some((parent, _)) => format!("{parent}/{stem}.{}", convert.container),
            None => format!("{stem}.{}", convert.container),
        };
        let new_info = (self.read_facts)(target.clone()).await.map(|f| f.to_json());
        if let Some(kept) = &kept {
            self.note_original(library.id, root, relative, kept)?;
        }
        mark(new_info.as_ref(), &new_relative, Some(new_size))?;
        self.jobs.enqueue(JOB_LIBRARY_CHANGED, json!({"libraryId": library.id}), 5).map_err(ImportError::Db)?;
        Ok(format!("converted, {} MB to {} MB", old_size / 1_048_576, new_size / 1_048_576))
    }
}

/// Put the original of a file that is converted where replaced files are kept, with a copy of the subtitles beside it.
/// Where the disk can do it, the original stays where it is too until the new one takes its place.
fn keep_original(root: &Path, relative: &str) -> std::io::Result<PathBuf> {
    let source = root.join(relative);
    let aside =
        crate::place_aside(root, relative, &root.join(crate::REPLACED_FOLDER).join(crate::manual::day_name(now())))?;
    if std::fs::hard_link(&source, &aside).is_err() {
        crate::move_file(&source, &aside)?;
    }
    let (from, to) = (source.with_extension(""), aside.with_extension(""));
    for subtitle in ar_catalog::subtitle_siblings(&source) {
        let name = subtitle.to_string_lossy().into_owned();
        if let Some(ending) = name.strip_prefix(&*from.to_string_lossy()) {
            let _ = std::fs::copy(&subtitle, format!("{}{ending}", to.display()));
        }
    }
    Ok(aside)
}

impl Importer {
    /// The original of a converted file as a file that was replaced, for each item it is of, so that it can be put back.
    /// It is not converted again then.
    fn note_original(&self, library_id: i64, root: &Path, path: &str, aside: &Path) -> ImportResult<()> {
        let Ok(kept) = aside.strip_prefix(root) else { return Ok(()) };
        let mut conn = self.db.write();
        let tx = conn.transaction()?;
        let rows: Vec<i64> = tx
            .prepare("SELECT id FROM media_file WHERE library_id = ?1 AND path = ?2 AND deleted_at IS NULL")?
            .query_map(params![library_id, path], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for id in rows {
            // The new file is the newer row.
            tx.execute(
                "INSERT INTO media_file (item_id, library_id, path, size_bytes, quality, release_name, release_group, added_at)
                 SELECT item_id, library_id, path, size_bytes, quality, release_name, release_group, added_at
                   FROM media_file WHERE id = ?1",
                [id],
            )?;
            tx.execute(
                "UPDATE media_file SET deleted_at = ?2, converted_at = ?2, kept_path = ?3 WHERE id = ?1",
                params![id, now(), kept.to_string_lossy()],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conversion(video: &str, max_height: i64, audio: &str, container: &str) -> Conversion {
        Conversion {
            video: video.into(),
            max_height,
            audio: audio.into(),
            container: container.into(),
            quality: "medium".into(),
        }
    }

    #[test]
    fn only_what_differs_is_converted() {
        let info = json!({"videoCodec": "hevc", "height": 1080, "audioCodec": "eac3"});
        // The same format and size, the same file type: nothing to do.
        assert!(!needed(&conversion("h265", 1080, "keep", "mkv"), &info, "mkv").anything());
        // Another video format.
        let n = needed(&conversion("h264", 0, "keep", "mkv"), &info, "MKV");
        assert_eq!(n, Needed { video: true, audio: false, container: false });
        // The right format, but too large a picture.
        assert!(needed(&conversion("h265", 720, "keep", "mkv"), &info, "mkv").video);
        // Only the sound and the file type.
        let n = needed(&conversion("keep", 0, "aac", "mp4"), &info, "mkv");
        assert_eq!(n, Needed { video: false, audio: true, container: true });
    }

    #[test]
    fn the_ffmpeg_arguments_copy_what_stays() {
        let convert = conversion("h265", 720, "aac", "mp4");
        let all = ffmpeg_arguments(&convert, Needed { video: true, audio: true, container: true }, true).join(" ");
        assert!(all.contains("-c:v libx265") && all.contains("-crf 24"), "{all}");
        assert!(all.contains("scale=-2:'min(720,ih)'") && all.contains("-tag:v hvc1"), "{all}");
        assert!(all.contains("-c:a aac -ac 2") && all.contains("-c:s mov_text") && all.contains("+faststart"), "{all}");
        let copy = ffmpeg_arguments(
            &conversion("keep", 0, "keep", "mkv"),
            Needed { container: true, ..Default::default() },
            true,
        )
        .join(" ");
        assert_eq!(copy, "-map 0:v:0 -map 0:a? -map 0:s? -c:v copy -c:a copy -c:s copy");
    }
}
