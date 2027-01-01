//! Converts a video in a library with ffmpeg, as its library asks: another video format, a
//! smaller picture, another sound format, another file type.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use ar_catalog::Conversion;
use ar_db::now;
use ar_db::rusqlite::{self, OptionalExtension, params};
use serde_json::Value;

use crate::{ImportError, ImportResult, Importer};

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

/// What an encoder may write between two looks at the free room.
const ROOM_BETWEEN_LOOKS: u64 = 256 * 1024 * 1024;

/// Why ffmpeg was stopped: the disk has no more room than is to stay free.
const NO_ROOM: &str = "the room that is to stay free is reached";

/// Why ffmpeg did not come to an end: somebody or something else ended it. Nothing is wrong with the file.
const ENDED: &str = "ffmpeg was stopped from outside";

/// The same, but it crashed: that may come from the file, or not.
const CRASHED: &str = "ffmpeg crashed";

/// So often a file is begun again in one run of the server when ffmpeg was ended, as by a system without memory.
const MOST_ENDED: u32 = 3;

/// `full`: whether the disk has too little room now. It is asked every second, and then ffmpeg is stopped.
async fn run_ffmpeg(
    ffmpeg: &Path,
    source: &Path,
    arguments: &[String],
    target: &Path,
    full: &(dyn Fn() -> bool + Send + Sync),
) -> Result<(), String> {
    let work = tokio::process::Command::new(ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-i"])
        .arg(source)
        .args(arguments)
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output();
    tokio::pin!(work);
    let output = loop {
        tokio::select! {
            output = &mut work => break output,
            () = tokio::time::sleep(std::time::Duration::from_secs(1)) => {
                if full() {
                    return Err(NO_ROOM.into());
                }
            }
        }
    };
    let output = output.map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            "ffmpeg is not installed on this computer".to_string()
        } else {
            format!("ffmpeg could not be started: {e}")
        }
    })?;
    if output.status.success() {
        return Ok(());
    }
    if let Some(how) = ar_db::ended::not_by_itself_or_told(&output.status) {
        return Err(format!("{} ({})", if how.is_crash() { CRASHED } else { ENDED }, how.why()));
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

    /// The items whose conversion waits for room: their originals came with a takeover and are kept beside the new
    /// files. Each with the free room on its disk.
    fn wait_for_room(&self) -> ImportResult<HashMap<i64, u64>> {
        let files: Vec<(i64, i64, String, i64, Option<String>)> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT DISTINCT f.item_id, f.library_id, f.path, f.size_bytes, f.media_info
                   FROM media_file f JOIN library l ON l.id = f.library_id JOIN media_file o ON o.library_id = f.library_id
                        AND o.path = f.path AND o.deleted_at IS NULL
                   JOIN item i ON i.id = o.item_id JOIN takeover_go_title t ON t.title_id = i.title_id
                  WHERE l.convert IS NOT NULL AND l.kind != 'music' AND f.deleted_at IS NULL AND f.converted_at IS NULL
                    AND t.state IN ('free', 'done') AND o.added_at <= t.changed_at
                    AND NOT EXISTS (SELECT 1 FROM hands_off h JOIN media_file x ON x.item_id = h.item_id
                                     WHERE x.library_id = f.library_id AND x.path = f.path AND x.deleted_at IS NULL)",
            )?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
                .collect::<rusqlite::Result<_>>()?
        };
        let (mut libraries, mut waits) = (HashMap::new(), HashMap::new());
        let taken = self.room_to_keep(0, None);
        for (item, library, path, bytes, info) in files {
            let (convert, free) = match libraries.entry(library) {
                std::collections::hash_map::Entry::Occupied(known) => known.into_mut(),
                std::collections::hash_map::Entry::Vacant(new) => {
                    let library = self.catalog.library(library)?;
                    let free = (self.room)(&self.catalog.library_path(&library));
                    new.insert((library.convert, free))
                }
            };
            let (Some(convert), Some(free)) = (convert, free) else { continue };
            let as_it_should_be = info
                .and_then(|info| serde_json::from_str::<Value>(&info).ok())
                .is_some_and(|info| !needed(convert, &info, &extension_of(Path::new(&path))).anything());
            if !as_it_should_be && *free < taken.saturating_add(bytes.max(0) as u64) {
                waits.insert(item, *free);
            }
        }
        Ok(waits)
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

    /// The items with a file that waits to be converted, oldest first, skipping items currently playing,
    /// libraries whose disk is not mounted right now, and files whose original there is no room to keep.
    pub fn items_to_convert(&self, limit: i64) -> ImportResult<Vec<i64>> {
        let candidates = self.not_converted()?;
        let no_room = self.wait_for_room()?;
        let mut mounted: HashMap<i64, bool> = HashMap::new();
        let mut out = Vec::new();
        let want = limit.max(0) as usize;
        for (item_id, library_id) in candidates {
            if out.len() >= want {
                break;
            }
            if no_room.contains_key(&item_id) {
                continue;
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

    /// Whether a file whose conversion was ended from outside is begun again: not without end, or one that takes all
    /// memory would be.
    fn ended_again(&self, file_id: i64) -> bool {
        let mut ended = self.ended.lock().unwrap_or_else(|p| p.into_inner());
        let times = ended.entry(file_id).or_default();
        *times += 1;
        *times < MOST_ENDED || ended.remove(&file_id).is_none()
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

    /// Whether a file came with the import and was taken over, for one of the items it is of.
    fn came_with_a_takeover(&self, library_id: i64, relative: &str) -> ImportResult<bool> {
        let items: Vec<i64> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT DISTINCT item_id FROM media_file WHERE library_id = ?1 AND path = ?2 AND deleted_at IS NULL",
            )?;
            stmt.query_map(params![library_id, relative], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        for item in items {
            if ar_db::hands_off::came_with_it(&self.db, item)? {
                return Ok(true);
            }
        }
        Ok(false)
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
        let mut info = (self.read_facts)(source.clone()).await;
        let mut check = None;
        if info.is_none() {
            check = Some((self.check_video)(source.clone()).await);
            // ffprobe was ended the first time.
            if check == Some(crate::facts::VideoCheck::Readable) {
                info = (self.read_facts)(source.clone()).await;
            }
        }
        let Some(info) = info.map(|f| f.to_json()) else {
            // If ffprobe exists and still cannot parse the file, mark it checked so the 20-item
            // conversion queue does not stall forever on the same corrupt file.
            match check {
                Some(crate::facts::VideoCheck::CannotCheck(why)) => return Err(ImportError::Unusable(why)),
                Some(crate::facts::VideoCheck::Ended(how)) if !how.is_crash() && self.ended_again(file_id) => {
                    return Err(crate::cannot_tell(&how));
                }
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
        // What came with a takeover is never lost by this: the original is kept, as a replaced file is.
        let keep = self.came_with_a_takeover(library.id, relative)?;
        let working: PathBuf = folder.join(format!("{stem}.converting.{}", convert.container));
        let _ = std::fs::remove_file(&working);
        let bytes = std::fs::metadata(&source)?.len();
        // The night and other conversions leave it this room.
        let room = self.lifecycle.room_for_file(&working, bytes);
        if keep
            && let Some(free) = (self.room)(&folder)
            && free < self.room_to_keep(bytes, Some(&working))
        {
            return Ok(format!("it waits for room: the original is kept, and {}", self.rooms(free)));
        }
        let full = || keep && (self.room)(&folder).is_some_and(|free| free < self.room_to_keep(0, Some(&working)));
        let target: PathBuf = folder.join(format!("{stem}.{}", convert.container));
        let ffmpeg = (self.ffmpeg)();
        tracing::info!(file = %source.display(), ?needed, "converting");
        // Subtitles as pictures cannot go in an MP4 file: a second try leaves the subtitles out.
        let mut result = run_ffmpeg(&ffmpeg, &source, &ffmpeg_arguments(convert, needed, true), &working, &full).await;
        // One crash is not enough to give the subtitles up, or the conversion.
        if result.as_ref().is_err_and(|why| why.starts_with(CRASHED)) {
            result = run_ffmpeg(&ffmpeg, &source, &ffmpeg_arguments(convert, needed, true), &working, &full).await;
        }
        let was_ended = |why: &String| why.starts_with(ENDED);
        if result.as_ref().is_err_and(|why| why != NO_ROOM && !was_ended(why)) && convert.container == "mp4" {
            result = run_ffmpeg(&ffmpeg, &source, &ffmpeg_arguments(convert, needed, false), &working, &full).await;
        }
        drop(room);
        if let Err(reason) = result {
            let _ = std::fs::remove_file(&working);
            if reason == NO_ROOM {
                return Ok(
                    "it was stopped, as there was less room than is to stay free; it is tried again when there is more"
                        .into(),
                );
            }
            if was_ended(&reason) && self.ended_again(file_id) {
                return Err(ImportError::Unusable(reason));
            }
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
        let new_relative = match relative.rsplit_once('/') {
            Some((parent, _)) => format!("{parent}/{stem}.{}", convert.container),
            None => format!("{stem}.{}", convert.container),
        };
        let info = (self.read_facts)(working.clone()).await.map(|f| f.to_json());
        let (importer, root_now, path) = (self.clone(), root.to_path_buf(), relative.to_string());
        let (library_id, file) = (library.id, working.clone());
        let switched = tokio::task::spawn_blocking(move || {
            let new = crate::switch::New {
                library: library_id,
                root: &root_now,
                path: &path,
                becomes: &new_relative,
                working: &file,
                keep,
                brought: None,
            };
            importer.switch(new, info.as_ref())
        })
        .await
        .map_err(|error| ImportError::Unusable(format!("it broke off: {error}")))?;
        match switched {
            Ok(None) => Ok(format!("converted, {} MB to {} MB", old_size / 1_048_576, new_size / 1_048_576)),
            Ok(Some(why)) => {
                if target != source && target.exists() {
                    mark(None, relative, None)?;
                }
                Ok(why)
            }
            // The original is in its place again, and the same would happen the next time.
            Err(ImportError::Io(error)) if source.is_file() && error.kind() != std::io::ErrorKind::StorageFull => {
                tracing::warn!(file = %source.display(), %error, "a converted file could not be put in place; the original stays");
                mark(None, relative, None)?;
                Ok(format!("the converted file could not be put in its place, so it stays as it is ({error})"))
            }
            Err(error) => Err(error),
        }
    }

    /// The room there has to be for a file of this size beside its original, in bytes: what is to stay free stays so,
    /// what downloads and other files still need is there for them, and a little more, as a disk fills up between two
    /// looks at it. `own`: the file itself, when it is being written.
    pub(crate) fn room_to_keep(&self, bytes: u64, own: Option<&Path>) -> u64 {
        let taken = self.lifecycle.room_spoken_for(own).unwrap_or_else(|error| {
            tracing::warn!(%error, "what downloads still need could not be looked up");
            self.lifecycle.least_free()
        });
        taken.saturating_add(bytes).saturating_add(ROOM_BETWEEN_LOOKS)
    }

    fn rooms(&self, free: u64) -> String {
        const GB: u64 = 1024 * 1024 * 1024;
        let least = self.lifecycle.least_free();
        let others = self.lifecycle.room_spoken_for(None).map_or(0, |all| all.saturating_sub(least)) / GB;
        let others = if others > 0 {
            format!(" and {} GB are for what is on its way", ar_db::thousands(others as i64))
        } else {
            String::new()
        };
        let in_gb = |bytes: u64| ar_db::thousands((bytes / GB) as i64);
        format!("{} GB are free, of which {} GB are to stay free{others}", in_gb(free), in_gb(least))
    }

    /// Whether files wait for room before they are converted, in words. None when none does.
    pub fn conversions_wait_for_room(&self) -> ImportResult<Option<String>> {
        let waits = self.wait_for_room()?;
        let Some(free) = waits.values().min() else { return Ok(None) };
        let many = match waits.len() {
            1 => "1 movie or episode is".to_string(),
            many => format!("{} movies and episodes are", ar_db::thousands(many as i64)),
        };
        Ok(Some(format!(
            "Converting waits for room: {many} not converted yet. {}. The originals that came with the takeover are kept and never deleted to make room. Converting goes on by itself when there is room.",
            self.rooms(*free)
        )))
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
        let info = serde_json::json!({"videoCodec": "hevc", "height": 1080, "audioCodec": "eac3"});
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
