//! How a file is played on a client: the decision per stream, the segment grid, and the HLS
//! playlists. Pure functions; nothing here runs ffmpeg.

use serde::{Deserialize, Serialize};

use crate::facts::{MediaFacts, Stream};

/// What a client says it can play (contract draft 1, `docs/streaming/api.md`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Profile {
    /// Containers it plays as files: mp4, webm, mkv.
    pub containers: Vec<String>,
    pub video: Vec<VideoSupport>,
    pub audio: Vec<AudioSupport>,
    pub subtitles: SubtitleSupport,
    /// Bits per second, 0 for no limit.
    pub max_bitrate: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VideoSupport {
    pub codec: String,
    /// Bit depths it decodes; empty means 8 only.
    pub bit_depth: Vec<u32>,
    /// HDR formats it shows: hdr10, hlg, dovi. Empty means SDR only.
    pub hdr: Vec<String>,
    pub max_width: Option<u32>,
    pub max_height: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AudioSupport {
    pub codec: String,
    pub max_channels: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SubtitleSupport {
    /// Text formats it shows itself (webvtt).
    pub text: Vec<String>,
    /// Styled formats it draws itself (ass).
    pub styled: Vec<String>,
    /// Picture formats it draws itself (pgs).
    pub image: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Method {
    Direct,
    Remux,
    Transcode,
}

/// What happens to one stream.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamPlan {
    /// copy, convert, client (subtitle drawn by the client) or burn.
    pub action: &'static str,
    pub index: u32,
    pub codec: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channels: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Decision {
    pub method: Method,
    /// Fixed codes, so each client can say them in its own words.
    pub reasons: Vec<&'static str>,
    pub video: Option<StreamPlan>,
    pub audio: Option<StreamPlan>,
}

/// Audio codecs that fit in fMP4 segments for HLS players.
const HLS_AUDIO: &[&str] = &["aac", "ac3", "eac3", "opus", "flac", "mp3"];

/// The containers ffmpeg names and the names a client uses for them.
fn container_name(facts: &MediaFacts) -> &'static str {
    let c = facts.container.as_str();
    if c.starts_with("mov,mp4") {
        "mp4"
    } else if c.starts_with("matroska") {
        // ffmpeg reports both as "matroska,webm"; WebM holds only VP8, VP9, AV1, Opus, Vorbis.
        let webm = facts
            .streams
            .iter()
            .filter(|s| s.kind == "video" || s.kind == "audio")
            .all(|s| matches!(s.codec.as_str(), "vp8" | "vp9" | "av1" | "opus" | "vorbis"));
        if webm { "webm" } else { "mkv" }
    } else {
        "other"
    }
}

fn video_ok(stream: &Stream, profile: &Profile, reasons: &mut Vec<&'static str>) -> bool {
    let Some(support) = profile.video.iter().find(|v| v.codec == stream.codec) else {
        reasons.push("video_codec_not_supported");
        return false;
    };
    let depth = stream.bit_depth.unwrap_or(8);
    if depth > 8 && !support.bit_depth.contains(&depth) {
        reasons.push("video_bit_depth_not_supported");
        return false;
    }
    if let Some(hdr) = &stream.hdr {
        // Dolby Vision with an HDR10 base layer plays as HDR10.
        let shown = support.hdr.iter().any(|h| h == hdr)
            || (hdr == "dovi" && stream.dovi_compat == Some(1) && support.hdr.iter().any(|h| h == "hdr10"))
            || (hdr == "hdr10plus" && support.hdr.iter().any(|h| h == "hdr10"));
        if !shown {
            reasons.push("hdr_not_supported");
            return false;
        }
    }
    if support.max_width.is_some_and(|w| stream.width.unwrap_or(0) > w)
        || support.max_height.is_some_and(|h| stream.height.unwrap_or(0) > h)
    {
        reasons.push("video_resolution_not_supported");
        return false;
    }
    true
}

/// Decide how to play `facts` with audio stream `audio_index` (the file's stream index) on a
/// client with `profile`.
pub fn decide(facts: &MediaFacts, profile: &Profile, audio_index: Option<u32>) -> Decision {
    let mut reasons = Vec::new();
    let video = facts.video();
    let audio = match audio_index {
        Some(i) => facts.audio().find(|a| a.index == i),
        None => facts.audio().find(|a| a.default).or_else(|| facts.audio().next()),
    };
    let video_copy = video.map(|v| video_ok(v, profile, &mut reasons)).unwrap_or(true);
    let bitrate_ok = profile.max_bitrate == 0 || facts.bit_rate.unwrap_or(0) <= profile.max_bitrate;
    if !bitrate_ok {
        reasons.push("bitrate_over_limit");
    }
    let audio_plan = audio.map(|a| {
        let support = profile.audio.iter().find(|s| s.codec == a.codec);
        let channels_ok = support.is_some_and(|s| s.max_channels.is_none_or(|m| a.channels.unwrap_or(2) <= m));
        if support.is_some() && channels_ok && HLS_AUDIO.contains(&a.codec.as_str()) {
            StreamPlan { action: "copy", index: a.index, codec: a.codec.clone(), from: None, channels: a.channels }
        } else {
            if support.is_none() {
                reasons.push("audio_codec_not_supported");
            } else if !channels_ok {
                reasons.push("audio_channels_not_supported");
            } else {
                reasons.push("audio_codec_not_supported");
            }
            let aac_channels =
                profile.audio.iter().find(|s| s.codec == "aac").and_then(|s| s.max_channels).unwrap_or(2);
            StreamPlan {
                action: "convert",
                index: a.index,
                codec: "aac".into(),
                from: Some(a.codec.clone()),
                channels: Some(a.channels.unwrap_or(2).min(aac_channels).min(6)),
            }
        }
    });
    let audio_direct = audio.is_none_or(|a| profile.audio.iter().any(|s| s.codec == a.codec))
        && audio_plan.as_ref().is_none_or(|p| p.action == "copy");
    let container_ok = profile.containers.iter().any(|c| c == container_name(facts));
    let video_plan = video.map(|v| StreamPlan {
        action: if video_copy && bitrate_ok { "copy" } else { "convert" },
        index: v.index,
        codec: v.codec.clone(),
        from: None,
        channels: None,
    });
    let method = if !(video_copy && bitrate_ok) {
        Method::Transcode
    } else if container_ok && audio_direct {
        Method::Direct
    } else {
        if !container_ok {
            reasons.insert(0, "container_not_supported");
        }
        Method::Remux
    };
    if method == Method::Direct {
        reasons.clear();
    }
    Decision { method, reasons, video: video_plan, audio: audio_plan }
}

/// Segment boundaries on the source's timeline: segment n plays from `starts[n]` to `starts[n+1]`
/// (the last to `end`).
#[derive(Debug, Clone, PartialEq)]
pub struct Grid {
    pub starts: Vec<f64>,
    pub end: f64,
}

/// How far a video fragment's decode time may be before its keyframe's presentation time.
const DECODE_LEAD: f64 = 0.3;

impl Grid {
    /// Cut on keyframes, each segment at least `min_len` seconds (except the last).
    pub fn from_keyframes(keyframes: &[f64], end: f64, min_len: f64) -> Grid {
        let mut starts: Vec<f64> = Vec::new();
        for &k in keyframes {
            if k >= end {
                break;
            }
            match starts.last() {
                None => starts.push(k),
                Some(&last) if k - last >= min_len => starts.push(k),
                _ => {}
            }
        }
        if starts.is_empty() {
            starts.push(0.0);
        }
        // A last piece shorter than a second joins the one before.
        if starts.len() > 1 && end - starts[starts.len() - 1] < 1.0 {
            starts.pop();
        }
        Grid { starts, end }
    }

    pub fn len(&self) -> usize {
        self.starts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.starts.is_empty()
    }

    pub fn duration_of(&self, n: usize) -> f64 {
        let next = self.starts.get(n + 1).copied().unwrap_or(self.end);
        (next - self.starts[n]).max(0.0)
    }

    /// The segment a video fragment starting (in decode time) at `time` belongs to.
    pub fn segment_of_video(&self, time: f64) -> usize {
        self.segment_at(time + DECODE_LEAD)
    }

    /// The segment that plays at `time`.
    pub fn segment_at(&self, time: f64) -> usize {
        self.starts.partition_point(|s| *s <= time + 1e-6).saturating_sub(1)
    }

    pub fn target_duration(&self) -> u64 {
        (0..self.len()).map(|n| self.duration_of(n)).fold(0.0, f64::max).ceil() as u64
    }

    pub fn average(&self) -> f64 {
        if self.is_empty() { 4.0 } else { (self.end - self.starts[0]) / self.len() as f64 }
    }
}

/// The CODECS name of a stream for an HLS playlist, as far as the facts tell it.
pub fn codecs_name(stream: &Stream) -> Option<String> {
    let level = stream.level.unwrap_or(0).max(0) as u32;
    Some(match stream.codec.as_str() {
        "h264" => {
            let profile = match stream.profile.as_deref().unwrap_or("High") {
                p if p.contains("Constrained Baseline") => "4240",
                p if p.contains("Baseline") => "4200",
                p if p.contains("Main") => "4d40",
                p if p.contains("High 10") => "6e00",
                p if p.contains("High 4:2:2") => "7a00",
                _ => "6400",
            };
            format!("avc1.{profile}{:02x}", if level == 0 { 40 } else { level })
        }
        "hevc" => {
            let main10 = stream.profile.as_deref().is_some_and(|p| p.contains("10"));
            format!("hvc1.{}.L{}.B0", if main10 { "2.4" } else { "1.6" }, if level == 0 { 120 } else { level })
        }
        "av1" => {
            let depth = stream.bit_depth.unwrap_or(8);
            format!("av01.0.{:02}M.{:02}", if level == 0 { 8 } else { level }, depth)
        }
        "vp9" => format!("vp09.00.{}.{:02}", if level == 0 { 40 } else { level }, stream.bit_depth.unwrap_or(8)),
        "aac" => "mp4a.40.2".into(),
        "mp3" => "mp4a.40.34".into(),
        "ac3" => "ac-3".into(),
        "eac3" => "ec-3".into(),
        "opus" => "Opus".into(),
        "flac" => "fLaC".into(),
        _ => return None,
    })
}

/// One audio choice in the master playlist.
pub struct AudioEntry<'a> {
    pub index: u32,
    pub name: String,
    pub language: Option<&'a str>,
    pub default: bool,
    pub codecs: String,
    pub channels: u32,
}

pub fn master_playlist(video: &Stream, bandwidth: u64, audio: &[AudioEntry]) -> String {
    let mut out = String::from("#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-INDEPENDENT-SEGMENTS\n");
    for a in audio {
        let language = a.language.map(|l| format!(",LANGUAGE=\"{l}\"")).unwrap_or_default();
        let name = a.name.replace('"', "'");
        out.push_str(&format!(
            "#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio\",NAME=\"{name}\"{language},DEFAULT={yes},AUTOSELECT={yes},CHANNELS=\"{ch}\",URI=\"a/{i}/index.m3u8\"\n",
            yes = if a.default { "YES" } else { "NO" },
            ch = a.channels,
            i = a.index,
        ));
    }
    let mut codecs = vec![codecs_name(video).unwrap_or_else(|| "avc1.640028".into())];
    if let Some(first) = audio.iter().find(|a| a.default).or(audio.first()) {
        codecs.push(first.codecs.clone());
    }
    let resolution = match (video.width, video.height) {
        (Some(w), Some(h)) => format!(",RESOLUTION={w}x{h}"),
        _ => String::new(),
    };
    let range = match video.hdr.as_deref() {
        Some("hlg") => ",VIDEO-RANGE=HLG",
        Some(_) => ",VIDEO-RANGE=PQ",
        None => "",
    };
    let rate = video.frame_rate.map(|r| format!(",FRAME-RATE={r:.3}")).unwrap_or_default();
    let audio_group = if audio.is_empty() { "" } else { ",AUDIO=\"audio\"" };
    out.push_str(&format!(
        "#EXT-X-STREAM-INF:BANDWIDTH={bandwidth},CODECS=\"{}\"{resolution}{rate}{range}{audio_group}\nv/index.m3u8\n",
        codecs.join(",")
    ));
    out
}

/// A complete VOD media playlist over the grid.
pub fn media_playlist(grid: &Grid) -> String {
    let mut out = format!(
        "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:{}\n#EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-INDEPENDENT-SEGMENTS\n#EXT-X-MAP:URI=\"init.mp4\"\n",
        grid.target_duration().max(1)
    );
    for n in 0..grid.len() {
        out.push_str(&format!("#EXTINF:{:.6},\n{n}.m4s\n", grid.duration_of(n)));
    }
    out.push_str("#EXT-X-ENDLIST\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(kind: &str, codec: &str) -> Stream {
        Stream { kind: kind.into(), codec: codec.into(), ..Default::default() }
    }

    fn facts(container: &str, video: &str, audio: &str) -> MediaFacts {
        let mut a = stream("audio", audio);
        a.index = 1;
        a.channels = Some(6);
        a.default = true;
        MediaFacts {
            container: container.into(),
            duration: 60.0,
            streams: vec![stream("video", video), a],
            ..Default::default()
        }
    }

    fn browser() -> Profile {
        Profile {
            containers: vec!["mp4".into(), "webm".into()],
            video: vec![VideoSupport { codec: "h264".into(), ..Default::default() }],
            audio: vec![AudioSupport { codec: "aac".into(), max_channels: Some(6) }],
            ..Default::default()
        }
    }

    #[test]
    fn mp4_with_playable_streams_is_played_as_it_is() {
        let d = decide(&facts("mov,mp4,m4a,3gp,3g2,mj2", "h264", "aac"), &browser(), None);
        assert_eq!(d.method, Method::Direct);
        assert!(d.reasons.is_empty());
    }

    #[test]
    fn mkv_with_dts_is_repackaged_and_only_the_sound_converted() {
        let d = decide(&facts("matroska,webm", "h264", "dts"), &browser(), None);
        assert_eq!(d.method, Method::Remux);
        assert_eq!(d.reasons, vec!["container_not_supported", "audio_codec_not_supported"]);
        assert_eq!(d.video.unwrap().action, "copy");
        let audio = d.audio.unwrap();
        assert_eq!((audio.action, audio.codec.as_str(), audio.channels), ("convert", "aac", Some(6)));
    }

    #[test]
    fn a_video_codec_the_client_lacks_means_a_transcode() {
        let d = decide(&facts("matroska,webm", "hevc", "aac"), &browser(), None);
        assert_eq!(d.method, Method::Transcode);
        assert_eq!(d.reasons, vec!["video_codec_not_supported"]);
    }

    #[test]
    fn segments_start_on_keyframes_and_last_at_least_the_minimum() {
        let kf = [0.0, 2.419, 5.005, 9.968, 12.429, 14.973, 19.937, 22.439, 27.402, 59.5];
        let grid = Grid::from_keyframes(&kf, 60.0, 3.0);
        assert_eq!(grid.starts, vec![0.0, 5.005, 9.968, 14.973, 19.937, 27.402]);
        assert_eq!(grid.segment_at(27.402), 5);
        assert_eq!(grid.segment_at(27.401), 4);
        // A video fragment's decode time can be a little before its keyframe.
        assert_eq!(grid.segment_of_video(27.319), 5);
        assert_eq!(grid.target_duration(), 33);
        let playlist = media_playlist(&grid);
        assert!(playlist.contains("#EXTINF:5.005000,\n0.m4s\n"));
        assert!(playlist.ends_with("5.m4s\n#EXT-X-ENDLIST\n"));
    }

    #[test]
    fn codec_names_for_playlists() {
        let mut h264 = stream("video", "h264");
        h264.profile = Some("High".into());
        h264.level = Some(41);
        assert_eq!(codecs_name(&h264).unwrap(), "avc1.640029");
        let mut hevc = stream("video", "hevc");
        hevc.profile = Some("Main 10".into());
        hevc.level = Some(153);
        assert_eq!(codecs_name(&hevc).unwrap(), "hvc1.2.4.L153.B0");
    }
}
