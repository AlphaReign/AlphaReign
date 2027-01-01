//! What is in a file: every stream, its chapters, and its keyframes. Read once in the background
//! and kept in `media_facts`, so pressing Play never waits for ffprobe.

use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ar_db::Db;
use ar_db::rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::keyframes::{self, Keyframes};
use crate::{Error, Result};

/// Everything playback needs to know about one file.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct MediaFacts {
    /// ffmpeg's name of the container: "matroska,webm", "mov,mp4,m4a,3gp,3g2,mj2", ...
    pub container: String,
    pub duration: f64,
    pub start_time: f64,
    pub bit_rate: Option<u64>,
    pub streams: Vec<Stream>,
    pub chapters: Vec<Chapter>,
    /// The language to begin with when nobody chose a track: that of the file this one replaced. Not a
    /// fact of the file, so it is not stored with them.
    #[serde(skip)]
    pub begin_in: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Stream {
    /// The stream's index in the file, as ffmpeg numbers it.
    pub index: u32,
    /// video, audio, subtitle, attachment or data.
    pub kind: String,
    pub codec: String,
    pub profile: Option<String>,
    pub level: Option<i64>,
    pub bit_rate: Option<u64>,
    pub language: Option<String>,
    pub title: Option<String>,
    pub default: bool,
    pub forced: bool,
    pub hearing_impaired: bool,
    // Video.
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub pix_fmt: Option<String>,
    pub bit_depth: Option<u32>,
    pub frame_rate: Option<f64>,
    pub color_primaries: Option<String>,
    pub color_transfer: Option<String>,
    pub color_space: Option<String>,
    /// hdr10, hdr10plus, hlg or dovi; None for SDR.
    pub hdr: Option<String>,
    pub dovi_profile: Option<u32>,
    /// The Dolby Vision base layer's compatibility: 1 HDR10, 2 SDR, 4 HLG, 0 none.
    pub dovi_compat: Option<u32>,
    // Audio.
    pub channels: Option<u32>,
    pub channel_layout: Option<String>,
    pub sample_rate: Option<u32>,
    /// Dolby Atmos (E-AC-3 JOC or TrueHD with objects), as ffmpeg names it in the profile.
    #[serde(default)]
    pub atmos: bool,
    /// Attachment filename/MIME type (e.g. embedded MKV TrueType/OpenType fonts).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mimetype: Option<String>,
    /// In a kept version (`versions`): the stream of the original this one was made from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_index: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct Chapter {
    pub start: f64,
    pub end: f64,
    pub title: Option<String>,
}

impl Stream {
    /// The language the track is marked with, such as `ja` for `jpn`; None when the file does not say.
    pub fn spoken(&self) -> Option<String> {
        ar_parser::language::track_language(self.language.as_deref()?)
    }

    /// What a screen without Dolby Vision gets from the picture: hdr10, hlg or sdr, or dovi when
    /// there is no such base layer (profile 5, whose colours only Dolby Vision explains). None for
    /// an SDR picture.
    pub fn hdr_base(&self) -> Option<&str> {
        match self.hdr.as_deref()? {
            "dovi" => Some(match (self.dovi_profile, self.dovi_compat) {
                (Some(5), _) => "dovi",
                // Profile 7 (UHD Blu-ray) says 6; its base layer is HDR10.
                (_, Some(1 | 6)) | (Some(7), _) => "hdr10",
                (_, Some(2)) => "sdr",
                (_, Some(4)) => "hlg",
                _ => match self.color_transfer.as_deref() {
                    Some("arib-std-b67") => "hlg",
                    Some("smpte2084") if self.color_space.as_deref() == Some("bt2020nc") => "hdr10",
                    _ => "dovi",
                },
            }),
            "hdr10plus" => Some("hdr10"),
            other => Some(other),
        }
    }
}

impl MediaFacts {
    /// The first video stream that is a real picture (not cover art).
    pub fn video(&self) -> Option<&Stream> {
        self.streams.iter().find(|s| s.kind == "video" && !matches!(s.codec.as_str(), "mjpeg" | "png" | "bmp"))
    }

    pub fn audio(&self) -> impl Iterator<Item = &Stream> {
        self.streams.iter().filter(|s| s.kind == "audio")
    }

    /// The sound a plain player starts with: the default track, else the first.
    pub fn first_sound(&self) -> Option<&Stream> {
        self.audio().find(|a| a.default).or_else(|| self.audio().next())
    }

    pub fn subtitles(&self) -> impl Iterator<Item = &Stream> {
        self.streams.iter().filter(|s| s.kind == "subtitle")
    }

    /// Embedded font attachments as `(stream_index, safe_url_filename)`.
    pub fn font_attachments(&self) -> Vec<(u32, String)> {
        let mut out = Vec::new();
        for s in self.streams.iter().filter(|s| s.kind == "attachment") {
            let raw_name = s.filename.as_deref().unwrap_or("");
            let lower_name = raw_name.to_ascii_lowercase();
            let lower_mime = s.mimetype.as_deref().unwrap_or("").to_ascii_lowercase();
            let is_font = matches!(s.codec.as_str(), "ttf" | "otf")
                || [".ttf", ".otf", ".ttc", ".woff", ".woff2"].iter().any(|ext| lower_name.ends_with(ext))
                || lower_mime.contains("font")
                || lower_mime.contains("truetype")
                || lower_mime.contains("opentype");
            if !is_font {
                continue;
            }
            let cleaned: String = raw_name
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or("")
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
                .take(80)
                .collect();
            let ext = if s.codec == "otf" || lower_name.ends_with(".otf") { "otf" } else { "ttf" };
            let base = if cleaned.is_empty() || !cleaned.contains('.') {
                format!("font-{}.{ext}", s.index)
            } else {
                format!("{}-{cleaned}", s.index)
            };
            out.push((s.index, base));
        }
        out
    }
}

/// Turn ffprobe's JSON (`-show_format -show_streams -show_chapters`) into facts.
pub fn from_ffprobe(report: &Value) -> Option<MediaFacts> {
    let format = &report["format"];
    let number = |v: &Value| v.as_str().and_then(|s| s.parse::<f64>().ok()).or_else(|| v.as_f64());
    let int = |v: &Value| v.as_str().and_then(|s| s.parse::<u64>().ok()).or_else(|| v.as_u64());
    let text = |v: &Value| v.as_str().filter(|s| !s.is_empty() && *s != "unknown").map(str::to_string);
    let streams = report["streams"].as_array()?;
    let mut out = MediaFacts {
        container: format["format_name"].as_str().unwrap_or_default().to_string(),
        duration: number(&format["duration"]).unwrap_or(0.0),
        start_time: number(&format["start_time"]).unwrap_or(0.0),
        bit_rate: int(&format["bit_rate"]),
        ..Default::default()
    };
    for s in streams {
        let disposition = &s["disposition"];
        let flag = |name: &str| disposition[name].as_i64() == Some(1);
        let tags = &s["tags"];
        let side = s["side_data_list"].as_array().cloned().unwrap_or_default();
        let dovi = side.iter().find(|d| d["side_data_type"].as_str().is_some_and(|t| t.contains("DOVI")));
        let transfer = text(&s["color_transfer"]);
        let hdr10plus = side.iter().any(|d| {
            d["side_data_type"]
                .as_str()
                .is_some_and(|t| t.contains("HDR10+") || t.contains("HDR Dynamic Metadata SMPTE2094-40"))
        });
        let hdr = if dovi.is_some() {
            Some("dovi".to_string())
        } else if hdr10plus {
            Some("hdr10plus".to_string())
        } else {
            match transfer.as_deref() {
                Some("smpte2084") => Some("hdr10".to_string()),
                Some("arib-std-b67") => Some("hlg".to_string()),
                _ => None,
            }
        };
        let pix_fmt = text(&s["pix_fmt"]);
        let bit_depth = int(&s["bits_per_raw_sample"]).map(|b| b as u32).or_else(|| {
            pix_fmt.as_deref().map(|p| {
                if p.contains("p10") {
                    10
                } else if p.contains("p12") {
                    12
                } else {
                    8
                }
            })
        });
        let frame_rate = s["avg_frame_rate"].as_str().and_then(|r| {
            let (n, d) = r.split_once('/')?;
            let (n, d) = (n.parse::<f64>().ok()?, d.parse::<f64>().ok()?);
            (d > 0.0 && n > 0.0).then_some(n / d)
        });
        out.streams.push(Stream {
            source_index: None,
            index: s["index"].as_u64().unwrap_or(0) as u32,
            kind: s["codec_type"].as_str().unwrap_or("data").to_string(),
            codec: s["codec_name"].as_str().unwrap_or("unknown").to_string(),
            profile: text(&s["profile"]),
            level: s["level"].as_i64().filter(|l| *l > 0),
            bit_rate: int(&s["bit_rate"]).or_else(|| int(&tags["BPS"])),
            language: text(&tags["language"]).filter(|l| l != "und"),
            title: text(&tags["title"]),
            default: flag("default"),
            forced: flag("forced"),
            hearing_impaired: flag("hearing_impaired"),
            width: s["width"].as_u64().map(|w| w as u32),
            height: s["height"].as_u64().map(|h| h as u32),
            pix_fmt,
            bit_depth: if s["codec_type"] == "video" { bit_depth } else { None },
            frame_rate: if s["codec_type"] == "video" { frame_rate } else { None },
            color_primaries: text(&s["color_primaries"]),
            color_transfer: transfer,
            color_space: text(&s["color_space"]),
            hdr: if s["codec_type"] == "video" { hdr } else { None },
            dovi_profile: dovi.and_then(|d| d["dv_profile"].as_u64()).map(|p| p as u32),
            dovi_compat: dovi.and_then(|d| d["dv_bl_signal_compatibility_id"].as_u64()).map(|p| p as u32),
            channels: s["channels"].as_u64().map(|c| c as u32),
            channel_layout: text(&s["channel_layout"]),
            sample_rate: int(&s["sample_rate"]).map(|r| r as u32),
            atmos: s["codec_type"] == "audio" && s["profile"].as_str().is_some_and(|p| p.contains("Atmos")),
            filename: text(&tags["filename"]).or_else(|| text(&tags["FILENAME"])),
            mimetype: text(&tags["mimetype"]).or_else(|| text(&tags["MIMETYPE"])),
        });
    }
    for c in report["chapters"].as_array().into_iter().flatten() {
        out.chapters.push(Chapter {
            start: number(&c["start_time"]).unwrap_or(0.0),
            end: number(&c["end_time"]).unwrap_or(0.0),
            title: text(&c["tags"]["title"]),
        });
    }
    Some(out)
}

/// The longest a program may take to read a whole file of this many bytes: as if the disk gave
/// 15 MB a second, and never under five minutes.
pub(crate) fn time_to_read(bytes: i64) -> Duration {
    Duration::from_secs((bytes.max(0) as u64 / 15_000_000).max(300))
}

/// Run ffprobe on a file.
pub async fn probe(ffprobe: &Path, file: &Path) -> Result<MediaFacts> {
    // A disk that slept takes a while.
    probe_within(ffprobe, file, Duration::from_secs(90)).await
}

/// Running out of time says nothing about the file: see [`Error::is_not_about_the_file`].
async fn probe_within(ffprobe: &Path, file: &Path, limit: Duration) -> Result<MediaFacts> {
    let fut = tokio::process::Command::new(ffprobe)
        .args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams", "-show_chapters"])
        .arg(file)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(limit, fut)
        .await
        .map_err(|_| Error::Timeout)?
        .map_err(|e| Error::Tool(format!("ffprobe could not be started ({}): {e}", ffprobe.display())))?;
    if let Some(how) = ar_db::ended::not_by_itself(&output.status) {
        return Err(Error::ended("ffprobe", &how));
    }
    if !output.status.success() {
        let why = String::from_utf8_lossy(&output.stderr);
        return Err(Error::Unreadable(why.lines().last().unwrap_or("ffprobe failed").to_string()));
    }
    let report: Value = serde_json::from_slice(&output.stdout).map_err(|e| Error::Unreadable(e.to_string()))?;
    from_ffprobe(&report).ok_or_else(|| Error::Unreadable("ffprobe listed no streams".into()))
}

/// Whether the first picture carries HDR10's mastering or light level data. Intel's tone mapper
/// needs it and passes the picture on unchanged without it.
/// None when ffprobe was ended before it said so.
pub async fn has_hdr_metadata(ffprobe: &Path, file: &Path) -> Option<bool> {
    let fut = tokio::process::Command::new(ffprobe)
        .args(["-v", "error", "-select_streams", "v:0", "-read_intervals", "%+#1", "-show_frames"])
        .args(["-show_entries", "frame=pts:frame_side_data=side_data_type", "-of", "csv=p=0"])
        .arg(file)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(Duration::from_secs(10), fut).await {
        Ok(Ok(out)) if ar_db::ended::not_by_itself(&out.status).is_some() => None,
        Ok(Ok(out)) => {
            let text = String::from_utf8_lossy(&out.stdout);
            Some(text.contains("Mastering display metadata") || text.contains("Content light level metadata"))
        }
        _ => Some(false),
    }
}

/// Keyframe times of the first video stream from its packets. Reads the whole file, so it is
/// only for files whose own index cannot be read.
pub async fn keyframes_from_packets(ffprobe: &Path, file: &Path) -> Result<Keyframes> {
    let fut = tokio::process::Command::new(ffprobe)
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries", "packet=pts_time,flags", "-of", "csv=p=0"])
        .arg(file)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let bytes = std::fs::metadata(file).map(|m| m.len() as i64).unwrap_or(0);
    let output = tokio::time::timeout(time_to_read(bytes), fut)
        .await
        .map_err(|_| Error::Unreadable("ffprobe timed out scanning packets".into()))?
        .map_err(|e| Error::Tool(format!("ffprobe could not be started: {e}")))?;
    // What it listed so far is not all of them.
    if let Some(how) = ar_db::ended::not_by_itself(&output.status) {
        return Err(Error::ended("ffprobe", &how));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut times: Vec<f64> = text
        .lines()
        .filter_map(|line| {
            let (time, flags) = line.split_once(',')?;
            flags.starts_with('K').then(|| time.parse::<f64>().ok()).flatten()
        })
        .collect();
    times.sort_by(|a, b| a.total_cmp(b));
    times.dedup();
    if times.is_empty() {
        return Err(Error::Unreadable("no keyframes found".into()));
    }
    Ok(Keyframes { times, from: "packets" })
}

/// Facts and keyframes as stored for one media file.
#[derive(Debug, Clone)]
pub struct Stored {
    pub facts: Option<MediaFacts>,
    pub keyframes: Vec<f64>,
    pub keyframes_from: Option<String>,
    pub error: Option<String>,
    pub size_bytes: i64,
    pub modified_at: i64,
}

pub fn load(db: &Db, media_file_id: i64) -> Result<Option<Stored>> {
    let conn = db.read()?;
    let row = conn
        .query_row(
            "SELECT facts, keyframes, keyframes_from, error, size_bytes, modified_at FROM media_facts WHERE media_file_id = ?1",
            [media_file_id],
            |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?,
                    r.get::<_, Option<Vec<u8>>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            },
        )
        .optional()
        .map_err(ar_db::DbError::from)?;
    Ok(row.map(|(facts, keyframes, from, error, size_bytes, modified_at)| Stored {
        facts: facts.and_then(|f| serde_json::from_str(&f).ok()),
        keyframes: keyframes.map(|b| keyframes::from_blob(&b)).unwrap_or_default(),
        keyframes_from: from,
        error,
        size_bytes,
        modified_at,
    }))
}

pub fn save(db: &Db, media_file_id: i64, stored: &Stored) -> Result<()> {
    let facts = stored.facts.as_ref().map(|f| serde_json::to_string(f).unwrap_or_default());
    let keyframes = (!stored.keyframes.is_empty()).then(|| keyframes::to_blob(&stored.keyframes));
    db.write()
        .execute(
            "INSERT INTO media_facts (media_file_id, read_at, size_bytes, modified_at, facts, keyframes, keyframes_from, error)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(media_file_id) DO UPDATE SET read_at = excluded.read_at, size_bytes = excluded.size_bytes,
               modified_at = excluded.modified_at, facts = excluded.facts, keyframes = excluded.keyframes,
               keyframes_from = excluded.keyframes_from, error = excluded.error,
               sound_marks = iif(size_bytes = excluded.size_bytes AND modified_at = excluded.modified_at, sound_marks, NULL),
               service_marks = iif(size_bytes = excluded.size_bytes AND modified_at = excluded.modified_at, service_marks, NULL),
               service_at = iif(size_bytes = excluded.size_bytes AND modified_at = excluded.modified_at, service_at, NULL)",
            params![media_file_id, now(), stored.size_bytes, stored.modified_at, facts, keyframes, stored.keyframes_from, stored.error],
        )
        .map_err(ar_db::DbError::from)?;
    Ok(())
}

pub(crate) fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Size and change time of a file, to tell whether stored facts are still about it.
pub fn file_stamp(path: &Path) -> std::io::Result<(i64, i64)> {
    let meta = std::fs::metadata(path)?;
    let modified = meta.modified()?.duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    Ok((meta.len() as i64, modified))
}

/// Read a file's facts and keyframes and store them. The file's own index is used when it has
/// one; otherwise, when `scan_packets`, every packet is read.
pub async fn read_and_store(
    db: &Db,
    ffprobe: &Path,
    media_file_id: i64,
    path: &Path,
    scan_packets: bool,
) -> Result<Stored> {
    let (size_bytes, modified_at) =
        file_stamp(path).map_err(|e| Error::Unreadable(format!("{}: {e}", path.display())))?;
    let mut stored =
        Stored { facts: None, keyframes: Vec::new(), keyframes_from: None, error: None, size_bytes, modified_at };
    let mut read = probe(ffprobe, path).await;
    // The second crash counts as the file's: else it would be read again and again.
    if matches!(read, Err(Error::Crashed(_))) {
        read = probe(ffprobe, path).await;
    }
    match read {
        Ok(facts) => {
            let has_video = facts.video().is_some();
            stored.facts = Some(facts);
            if has_video {
                let owned = path.to_path_buf();
                let index = tokio::task::spawn_blocking(move || keyframes::read_index(&owned)).await.ok().flatten();
                let index = match index {
                    Some(index) => Some(index),
                    None if scan_packets => match keyframes_from_packets(ffprobe, path).await {
                        Err(e @ Error::Killed(_)) => return Err(e),
                        scanned => scanned.ok(),
                    },
                    None => None,
                };
                if let Some(index) = index {
                    stored.keyframes = index.times;
                    stored.keyframes_from = Some(index.from.to_string());
                }
            }
        }
        Err(e) if e.is_not_about_the_file() && !matches!(e, Error::Crashed(_)) => return Err(e),
        Err(other) => stored.error = Some(other.to_string()),
    }
    save(db, media_file_id, &stored)?;
    Ok(stored)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[cfg(unix)]
    #[tokio::test]
    async fn running_out_of_time_says_nothing_about_the_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("ar-facts-slow-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let slow = dir.join("ffprobe");
        std::fs::write(&slow, "#!/bin/sh\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&slow, std::fs::Permissions::from_mode(0o755)).unwrap();
        let late = probe_within(&slow, Path::new("film.mkv"), Duration::from_millis(50)).await.unwrap_err();
        assert!(matches!(late, Error::Timeout) && late.is_not_about_the_file());
        let gone = probe(&dir.join("nothing"), Path::new("film.mkv")).await.unwrap_err();
        assert!(matches!(gone, Error::Tool(_)) && gone.is_not_about_the_file());
        assert!(!Error::Unreadable("it is broken".into()).is_not_about_the_file());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn what_ffprobe_said_before_it_was_ended_is_not_all() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("ar-facts-ended-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ended = dir.join("ffprobe");
        let text = "#!/bin/sh\necho '0.000000,K__'\necho '2.000000,K__'\nkill -KILL $$\n";
        std::fs::write(&ended, text).unwrap();
        std::fs::set_permissions(&ended, std::fs::Permissions::from_mode(0o755)).unwrap();
        let some = keyframes_from_packets(&ended, Path::new("film.mkv")).await;
        assert!(matches!(some, Err(Error::Killed(_))), "{some:?}");
        assert_eq!(has_hdr_metadata(&ended, Path::new("film.mkv")).await, None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn ffprobe_report_becomes_facts_with_hdr_and_languages() {
        let report = json!({
            "format": {"format_name": "matroska,webm", "duration": "1800.5", "start_time": "0.000000", "bit_rate": "20000000"},
            "streams": [
                {"index": 0, "codec_type": "video", "codec_name": "hevc", "profile": "Main 10", "level": 153,
                 "width": 3840, "height": 2160, "pix_fmt": "yuv420p10le", "avg_frame_rate": "24000/1001",
                 "color_transfer": "smpte2084", "color_primaries": "bt2020", "color_space": "bt2020nc",
                 "disposition": {"default": 1}},
                {"index": 1, "codec_type": "audio", "codec_name": "eac3", "channels": 6, "channel_layout": "5.1(side)",
                 "sample_rate": "48000", "tags": {"language": "eng", "title": "Surround"}, "disposition": {"default": 1}},
                {"index": 2, "codec_type": "subtitle", "codec_name": "hdmv_pgs_subtitle", "tags": {"language": "und"},
                 "disposition": {"forced": 1}}
            ],
            "chapters": [{"start_time": "0.0", "end_time": "60.0", "tags": {"title": "Opening"}}]
        });
        let facts = from_ffprobe(&report).unwrap();
        assert_eq!(facts.duration, 1800.5);
        let video = facts.video().unwrap();
        assert_eq!(video.hdr.as_deref(), Some("hdr10"));
        assert_eq!(video.bit_depth, Some(10));
        assert!((video.frame_rate.unwrap() - 23.976).abs() < 0.001);
        let audio: Vec<_> = facts.audio().collect();
        assert_eq!(audio[0].language.as_deref(), Some("eng"));
        assert_eq!(audio[0].channels, Some(6));
        let subtitle = facts.subtitles().next().unwrap();
        assert!(subtitle.forced);
        assert_eq!(subtitle.language, None);
        assert_eq!(facts.chapters[0].title.as_deref(), Some("Opening"));
    }

    #[test]
    fn dolby_vision_is_named_with_its_profile() {
        let report = json!({
            "format": {"format_name": "mov,mp4,m4a,3gp,3g2,mj2", "duration": "10"},
            "streams": [{"index": 0, "codec_type": "video", "codec_name": "hevc", "color_transfer": "smpte2084",
                "side_data_list": [{"side_data_type": "DOVI configuration record", "dv_profile": 8, "dv_bl_signal_compatibility_id": 1}]}]
        });
        let video = from_ffprobe(&report).unwrap().video().cloned().unwrap();
        assert_eq!((video.hdr.as_deref(), video.dovi_profile, video.dovi_compat), (Some("dovi"), Some(8), Some(1)));
    }
}

/// What a file's quality is, from its streams: for judging a file whose quality was never
/// recorded (an upgrade decision, a season pack). Source (WEB, BluRay) cannot be read from the
/// streams; the file name tells that, when it does.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Quality {
    /// 2160, 1080, 720, 576, 480: the height class, also for cropped pictures (1920x800 is 1080).
    pub resolution: u32,
    pub width: u32,
    pub height: u32,
    pub video_codec: String,
    pub bit_depth: u32,
    pub hdr: Option<String>,
    /// Bits per second of the whole file.
    pub bit_rate: Option<u64>,
    pub audio_codec: Option<String>,
    pub audio_channels: Option<u32>,
    pub atmos: bool,
}

impl MediaFacts {
    /// The quality of the file, or None when it has no picture.
    pub fn quality(&self) -> Option<Quality> {
        let v = self.video()?;
        let (w, h) = (v.width.unwrap_or(0), v.height.unwrap_or(0));
        // By width as much as by height: a scope film at 1920x800 is 1080p.
        let resolution = match (w, h) {
            (w, h) if w >= 3200 || h >= 1800 => 2160,
            (w, h) if w >= 1600 || h >= 900 => 1080,
            (w, h) if w >= 1100 || h >= 650 => 720,
            (_, h) if h >= 560 => 576,
            _ => 480,
        };
        let best_audio = self.audio().max_by_key(|a| (a.atmos, a.channels.unwrap_or(0)));
        Some(Quality {
            resolution,
            width: w,
            height: h,
            video_codec: v.codec.clone(),
            bit_depth: v.bit_depth.unwrap_or(8),
            hdr: v.hdr.clone(),
            bit_rate: self.bit_rate,
            audio_codec: best_audio.map(|a| a.codec.clone()),
            audio_channels: best_audio.and_then(|a| a.channels),
            atmos: self.audio().any(|a| a.atmos),
        })
    }
}

#[cfg(test)]
mod quality_tests {
    use super::*;

    #[test]
    fn a_scope_film_counts_as_1080p_and_atmos_is_seen() {
        let facts = MediaFacts {
            bit_rate: Some(9_000_000),
            streams: vec![
                Stream {
                    kind: "video".into(),
                    codec: "hevc".into(),
                    width: Some(1920),
                    height: Some(800),
                    bit_depth: Some(10),
                    ..Default::default()
                },
                Stream {
                    kind: "audio".into(),
                    codec: "eac3".into(),
                    channels: Some(6),
                    atmos: true,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let q = facts.quality().unwrap();
        assert_eq!((q.resolution, q.bit_depth, q.atmos, q.audio_codec.as_deref()), (1080, 10, true, Some("eac3")));
    }
}
