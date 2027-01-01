//! What a video file is, read from its streams: size of the picture, codec, bit depth, HDR,
//! bitrate and sound. From that a file whose quality was never recorded gets one, so that an
//! upgrade or a season pack can tell whether it is better.
//!
//! The reader here is the smallest that does this job: one ffprobe call. The streaming work has
//! a fuller file-facts reader in its own crate; once that is on main, [`ffprobe_reader`] is
//! swapped for it by giving the importer that reader with [`crate::Importer::with_facts_reader`].
//! Nothing else needs to change: everything else only sees [`FileFacts`].

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::Arc;

use serde_json::{Value, json};

/// The facts of one video file that the import keeps and judges quality by.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FileFacts {
    pub container: Option<String>,
    pub duration_seconds: Option<f64>,
    pub video_codec: Option<String>,
    pub width: Option<i64>,
    pub height: Option<i64>,
    /// 8, 10 or 12.
    pub bit_depth: Option<i64>,
    /// HDR10, HLG or Dolby Vision.
    pub hdr: bool,
    /// Bits per second of the whole file.
    pub bitrate: Option<i64>,
    pub audio_codec: Option<String>,
    pub audio_channels: Option<i64>,
    pub audio_languages: Vec<String>,
    pub subtitle_languages: Vec<String>,
}

impl FileFacts {
    /// As the file's facts are kept in the database and shown on the title page.
    pub fn to_json(&self) -> Value {
        json!({
            "container": self.container,
            "durationSeconds": self.duration_seconds,
            "videoCodec": self.video_codec,
            "width": self.width,
            "height": self.height,
            "bitDepth": self.bit_depth,
            "hdr": self.hdr,
            "bitrate": self.bitrate,
            "audioCodec": self.audio_codec,
            "audioChannels": self.audio_channels,
            "audioLanguages": self.audio_languages,
            "subtitleLanguages": self.subtitle_languages,
        })
    }
}

/// Whether a video file can be played, as far as reading it tells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VideoCheck {
    /// It reads, and it has a picture.
    Readable,
    /// It does not read, or holds no picture: why, in ffprobe's words.
    Unreadable(String),
    /// The reader itself could not run (no ffprobe), so nothing is known about the file.
    CannotCheck(String),
    /// The reader was ended before it said anything. Nothing is known about the file, and it is to be looked at again.
    Ended(ar_db::ended::Ended),
}

/// Checks one video file before it goes into a library.
pub type CheckVideo = Arc<dyn Fn(PathBuf) -> Pin<Box<dyn Future<Output = VideoCheck> + Send>> + Send + Sync>;

/// The check with the ffprobe found on the path.
pub fn ffprobe_check() -> CheckVideo {
    Arc::new(|path: PathBuf| Box::pin(async move { check_with(Path::new("ffprobe"), &path).await }))
}

/// Read a file's streams with `ffprobe`: it must open, and have a video stream.
pub async fn check_with(ffprobe: &Path, file: &Path) -> VideoCheck {
    let run = tokio::process::Command::new(ffprobe)
        .args(["-v", "error", "-print_format", "json", "-show_streams"])
        .arg(file)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = match tokio::time::timeout(std::time::Duration::from_secs(90), run).await {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => return VideoCheck::CannotCheck(format!("ffprobe could not be started: {error}")),
        Err(_) => return VideoCheck::CannotCheck("ffprobe took too long".into()),
    };
    if let Some(ended) = ar_db::ended::not_by_itself(&output.status) {
        return VideoCheck::Ended(ended);
    }
    if !output.status.success() {
        let why = String::from_utf8_lossy(&output.stderr);
        let why = why.lines().map(str::trim).rfind(|line| !line.is_empty()).unwrap_or("ffprobe could not read it");
        // ffprobe names the file first; the reason is what follows.
        let why = why.rsplit_once(": ").map(|(_, reason)| reason).unwrap_or(why);
        return VideoCheck::Unreadable(why.to_string());
    }
    let report: Value = serde_json::from_slice(&output.stdout).unwrap_or(Value::Null);
    let has_video = report["streams"].as_array().is_some_and(|streams| {
        streams.iter().any(|s| s["codec_type"] == "video" && s["disposition"]["attached_pic"] != 1)
    });
    if has_video { VideoCheck::Readable } else { VideoCheck::Unreadable("it holds no video".into()) }
}

/// Reads the facts of a file; `None` when it cannot be read.
pub type ReadFacts = Arc<dyn Fn(PathBuf) -> Pin<Box<dyn Future<Output = Option<FileFacts>> + Send>> + Send + Sync>;

/// The reader that asks ffprobe. To be replaced by the shared file-facts reader (see the top).
pub fn ffprobe_reader() -> ReadFacts {
    Arc::new(|path: PathBuf| Box::pin(async move { read_with(Path::new("ffprobe"), &path).await }))
}

/// Read file facts using a configured `ffprobe` binary path. Once more when it was ended before it said anything.
pub async fn read_with(ffprobe: &Path, file: &Path) -> Option<FileFacts> {
    let output = match facts_output(ffprobe, file).await? {
        output if ar_db::ended::not_by_itself(&output.status).is_some() => facts_output(ffprobe, file).await?,
        output => output,
    };
    if !output.status.success() {
        return None;
    }
    facts_from_ffprobe(&serde_json::from_slice(&output.stdout).ok()?)
}

async fn facts_output(ffprobe: &Path, file: &Path) -> Option<std::process::Output> {
    let run = tokio::process::Command::new(ffprobe)
        .args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams"])
        .arg(file)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output();
    tokio::time::timeout(std::time::Duration::from_secs(90), run).await.ok()?.ok()
}

/// The facts in an ffprobe report (`-show_format -show_streams`, as JSON).
pub fn facts_from_ffprobe(full: &Value) -> Option<FileFacts> {
    let streams = full["streams"].as_array()?;
    let pick = |kind: &str| streams.iter().find(|s| s["codec_type"] == kind);
    let video = pick("video");
    let audio = pick("audio");
    let text = |v: &Value| v.as_str().map(str::to_string);
    let number = |v: &Value| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok()));
    let languages = |kind: &str| -> Vec<String> {
        streams
            .iter()
            .filter(|s| s["codec_type"] == kind)
            .filter_map(|s| s["tags"]["language"].as_str().map(str::to_string))
            .collect()
    };
    let bit_depth = video.and_then(|v| {
        number(&v["bits_per_raw_sample"]).or_else(|| {
            let format = v["pix_fmt"].as_str().unwrap_or_default();
            if format.contains("12") {
                Some(12)
            } else if format.contains("10") {
                Some(10)
            } else if format.is_empty() {
                None
            } else {
                Some(8)
            }
        })
    });
    let hdr = video.is_some_and(|v| {
        matches!(v["color_transfer"].as_str(), Some("smpte2084" | "arib-std-b67"))
            || v["side_data_list"].as_array().is_some_and(|list| {
                list.iter().any(|d| d["side_data_type"].as_str().is_some_and(|t| t.contains("DOVI")))
            })
    });
    Some(FileFacts {
        container: text(&full["format"]["format_name"]),
        duration_seconds: full["format"]["duration"].as_str().and_then(|d| d.parse().ok()),
        video_codec: video.and_then(|v| text(&v["codec_name"])),
        width: video.and_then(|v| number(&v["width"])),
        height: video.and_then(|v| number(&v["height"])),
        bit_depth,
        hdr,
        bitrate: number(&full["format"]["bit_rate"]),
        audio_codec: audio.and_then(|a| text(&a["codec_name"])),
        audio_channels: audio.and_then(|a| number(&a["channels"])),
        audio_languages: languages("audio"),
        subtitle_languages: languages("subtitle"),
    })
}

/// The quality a file is, from its stream facts and, where it helps, its name.
///
/// The picture size gives the resolution; a picture cropped to a wide film keeps its width, so
/// the width counts as much as the height. The source (BluRay against WEB) cannot be read from
/// the streams: the file or release name gives it when it says one. Without it, the file ranks
/// as the lowest source of its resolution (HDTV, or SDTV below 720p), so that a better release
/// may still replace it and a worse one never does. A name that says another resolution than
/// the picture has is believed for its source only.
pub fn quality_from_facts(facts: &FileFacts, name: &str) -> Option<String> {
    let (width, height) = (facts.width.unwrap_or(0), facts.height.unwrap_or(0));
    let resolution = if width >= 3200 || height >= 1800 {
        "2160p"
    } else if width >= 1800 || height >= 1000 {
        "1080p"
    } else if width >= 1200 || height >= 700 {
        "720p"
    } else if width > 0 || height > 0 {
        "480p"
    } else {
        return None;
    };
    // Without its extension: the parser guesses a source from ".mkv" alone, and that is no source.
    let stem = name.rsplit_once('.').filter(|(_, ext)| ext.len() <= 4).map_or(name, |(stem, _)| stem);
    let named = ar_parser::quality::parse(stem);
    if named.ends_with(resolution) {
        return Some(named.to_string());
    }
    let source = named.split_once('-').map(|(source, _)| source);
    let with_source = |source: &str| -> Option<String> {
        let quality = format!("{source}-{resolution}");
        KNOWN.contains(&quality.as_str()).then_some(quality)
    };
    if let Some(quality) = source.and_then(with_source) {
        return Some(quality);
    }
    Some(
        match resolution {
            "2160p" => "HDTV-2160p",
            "1080p" => "HDTV-1080p",
            "720p" => "HDTV-720p",
            _ => "SDTV",
        }
        .to_string(),
    )
}

/// The qualities a source and a resolution can make.
const KNOWN: &[&str] = &[
    "Remux-2160p",
    "Bluray-2160p",
    "WEB-2160p",
    "HDTV-2160p",
    "Remux-1080p",
    "Bluray-1080p",
    "WEB-1080p",
    "HDTV-1080p",
    "Bluray-720p",
    "WEB-720p",
    "HDTV-720p",
    "Bluray-480p",
    "WEB-480p",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(width: i64, height: i64) -> FileFacts {
        FileFacts { width: Some(width), height: Some(height), ..Default::default() }
    }

    #[test]
    fn the_quality_comes_from_the_picture_and_the_name_gives_the_source() {
        // No source in the name: the lowest source of the resolution.
        assert_eq!(quality_from_facts(&picture(1920, 1080), "episode.mkv").as_deref(), Some("HDTV-1080p"));
        assert_eq!(quality_from_facts(&picture(3840, 2160), "episode.mkv").as_deref(), Some("HDTV-2160p"));
        assert_eq!(quality_from_facts(&picture(1280, 720), "episode.mkv").as_deref(), Some("HDTV-720p"));
        assert_eq!(quality_from_facts(&picture(720, 480), "episode.mkv").as_deref(), Some("SDTV"));
        // A wide film cropped to 1920x800 is still 1080p.
        assert_eq!(quality_from_facts(&picture(1920, 800), "film.mkv").as_deref(), Some("HDTV-1080p"));
        // The name says the source, and the same resolution.
        assert_eq!(
            quality_from_facts(&picture(1920, 1080), "Made.Up.Show.S01E01.1080p.BluRay.x264-GRP.mkv").as_deref(),
            Some("Bluray-1080p")
        );
        // The name says 1080p but the picture is 720p: the source is believed, the resolution not.
        assert_eq!(
            quality_from_facts(&picture(1280, 720), "Made.Up.Show.S01E01.1080p.WEB-DL.x264-GRP.mkv").as_deref(),
            Some("WEB-720p")
        );
        // Nothing to go by.
        assert_eq!(quality_from_facts(&FileFacts::default(), "episode.mkv"), None);
    }

    #[test]
    fn an_ffprobe_report_is_read() {
        let report = json!({
            "format": {"format_name": "matroska,webm", "duration": "1440.5", "bit_rate": "5200000"},
            "streams": [
                {"codec_type": "video", "codec_name": "hevc", "width": 3840, "height": 2160,
                 "pix_fmt": "yuv420p10le", "color_transfer": "smpte2084"},
                {"codec_type": "audio", "codec_name": "eac3", "channels": 6, "tags": {"language": "eng"}},
                {"codec_type": "subtitle", "codec_name": "subrip", "tags": {"language": "nld"}}
            ]
        });
        let facts = facts_from_ffprobe(&report).unwrap();
        assert_eq!((facts.width, facts.height, facts.bit_depth, facts.hdr), (Some(3840), Some(2160), Some(10), true));
        assert_eq!(facts.bitrate, Some(5_200_000));
        assert_eq!(facts.audio_codec.as_deref(), Some("eac3"));
        assert_eq!(facts.subtitle_languages, ["nld"]);
    }
}
