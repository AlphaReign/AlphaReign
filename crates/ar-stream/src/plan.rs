//! How a file is played on a client: the decision per stream, the segment grid, and the HLS
//! playlists. Pure functions; nothing here runs ffmpeg. The device tables at the end say what
//! known devices play, for a convert job as much as for a play session.

use serde::{Deserialize, Serialize};

use crate::command::VideoOp;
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
    /// The height of the screen in device pixels, when the client knows it: a converted picture
    /// is never made larger than the screen shows.
    pub display_height: Option<u32>,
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
    /// It plays Dolby Atmos carried in this codec (E-AC-3 JOC on Apple TV, for one).
    pub atmos: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SubtitleSupport {
    /// Text formats it shows itself (webvtt).
    pub text: Vec<String>,
    /// Styled formats it draws itself (ass).
    pub styled: Vec<String>,
    /// Picture formats it draws itself (pgs, vobsub).
    pub image: Vec<String>,
    /// Plain text it reads out of the original file and draws itself (subrip, mov_text, webvtt).
    pub embedded: Vec<String>,
}

/// What the person picked, beyond the profile.
#[derive(Debug, Clone, Default)]
pub struct Choice {
    /// The audio stream (file stream index); None picks.
    pub audio: Option<u32>,
    /// The subtitle stream; None is no subtitles.
    pub subtitle: Option<u32>,
    /// The quality asked for: the picture no higher than this.
    pub max_height: Option<u32>,
    /// Bits per second the server allows this person (0: none), on top of the profile's.
    pub max_bitrate: u64,
    /// Whether the server has a working (fast) HEVC encoder; `Some(false)` keeps conversions on H.264.
    pub allow_hevc_encode: Option<bool>,
    /// Force video conversion on a fixed grid (e.g. when a remux source lacks a keyframe index).
    pub force_transcode: bool,
    /// Not as the file it is: playing it that way failed.
    pub no_direct: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Method {
    Direct,
    Remux,
    Transcode,
}

impl Method {
    /// For the log.
    pub fn words(self) -> &'static str {
        match self {
            Method::Direct => "as it is",
            Method::Remux => "repackaged",
            Method::Transcode => "converted",
        }
    }
}

/// What happens to one stream.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamPlan {
    /// copy, convert; for subtitles also client (drawn by the client) and burn.
    pub action: &'static str,
    pub index: u32,
    /// The codec or format the client gets.
    pub codec: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channels: Option<u32>,
    /// Audio: whether the client gets Dolby Atmos.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub atmos: bool,
    /// Video when converted: the height and bitrate made, and whether HDR becomes SDR.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bitrate: Option<u64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub tone_map: bool,
    /// Video when copied: the Dolby Vision profile the client gets (5 or 8).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dolby_vision: Option<u32>,
}

impl StreamPlan {
    fn new(action: &'static str, index: u32, codec: &str) -> Self {
        Self {
            action,
            index,
            codec: codec.to_string(),
            from: None,
            channels: None,
            atmos: false,
            height: None,
            bitrate: None,
            tone_map: false,
            dolby_vision: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Decision {
    pub method: Method,
    /// Fixed codes, so each client can say them in its own words.
    pub reasons: Vec<&'static str>,
    pub video: Option<StreamPlan>,
    pub audio: Option<StreamPlan>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<StreamPlan>,
}

/// Audio codecs that fit in fMP4 segments for HLS players.
const HLS_AUDIO: &[&str] = &["aac", "ac3", "eac3", "opus", "flac", "mp3", "alac"];
const TEXT_SUBTITLES: &[&str] = &["subrip", "webvtt", "mov_text", "text"];
const STYLED_SUBTITLES: &[&str] = &["ass", "ssa"];
const IMAGE_SUBTITLES: &[(&str, &str)] =
    &[("hdmv_pgs_subtitle", "pgs"), ("dvd_subtitle", "vobsub"), ("dvb_subtitle", "dvb")];

/// The containers ffmpeg names and the names a client uses for them.
pub fn container_name(facts: &MediaFacts) -> &'static str {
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
    if let Some(hdr) = &stream.hdr
        && !shows_hdr(stream, hdr, support)
    {
        reasons.push("hdr_not_supported");
        return false;
    }
    if support.max_width.is_some_and(|w| stream.width.unwrap_or(0) > w)
        || support.max_height.is_some_and(|h| stream.height.unwrap_or(0) > h)
    {
        reasons.push("video_resolution_not_supported");
        return false;
    }
    true
}

fn shows_hdr(stream: &Stream, hdr: &str, support: &VideoSupport) -> bool {
    // Dolby Vision plays as its base layer (HDR10, HLG or SDR) where there is one; HDR10+ as HDR10.
    let base = stream.hdr_base();
    base == Some("sdr") || support.hdr.iter().any(|h| h == hdr || Some(h.as_str()) == base)
}

/// The Dolby Vision profile this client gets when the video is copied to HLS: 5 and 8, the two a
/// single-layer stream can carry. Profile 7 has a second layer and plays as its HDR10 base.
fn dolby_vision(stream: &Stream, profile: &Profile) -> Option<u32> {
    let shows = profile
        .video
        .iter()
        .any(|v| v.codec == stream.codec && v.hdr.iter().any(|h| h == "dovi" || h == "dolbyvision"));
    stream.dovi_profile.filter(|p| shows && stream.codec == "hevc" && matches!(p, 5 | 8))
}

/// The video stream as this client is told of it: with its Dolby Vision data only when it is
/// copied to a client that shows it, else as its base layer.
pub fn shown_as(source: &Stream, plan: &StreamPlan) -> Stream {
    let mut out = source.clone();
    if out.hdr.as_deref() == Some("dovi") && plan.dolby_vision.is_none() {
        out.hdr = source.hdr_base().filter(|b| !matches!(*b, "sdr" | "dovi")).map(str::to_string);
        (out.dovi_profile, out.dovi_compat) = (None, None);
    }
    out
}

/// The video stream as ffmpeg has to know it. A conversion that changes HDR to SDR needs the film as it
/// is: Dolby Vision without a base layer is decoded and mapped in its own way, and `shown_as` hides it.
pub fn worked_on_as(source: &Stream, plan: &StreamPlan, op: &VideoOp) -> Stream {
    match op {
        VideoOp::Encode(e) if e.tone_map.is_some() => source.clone(),
        _ => shown_as(source, plan),
    }
}

/// The audio track to play when the person did not pick one: an Atmos track the client plays as
/// Atmos first, then the file's default, then the first. When the file took the place of another, only
/// tracks in the language that one began with, if there are any.
pub fn pick_audio(facts: &MediaFacts, profile: &Profile) -> Option<u32> {
    let wanted = |a: &&Stream| facts.begin_in.is_some() && a.spoken() == facts.begin_in;
    let any = facts.audio().any(|a| wanted(&a));
    let sounds = || facts.audio().filter(|a| !any || wanted(a));
    let atmos = sounds().find(|a| a.atmos && profile.audio.iter().any(|s| s.atmos && s.codec == a.codec));
    atmos.or_else(|| sounds().find(|a| a.default)).or_else(|| sounds().next()).map(|a| a.index)
}

/// Whether a subtitle can only be seen by this client when it is drawn into the picture, which converts it.
pub fn must_be_burned(codec: &str, profile: &Profile) -> bool {
    if let Some((_, name)) = IMAGE_SUBTITLES.iter().find(|(c, _)| *c == codec) {
        return !profile.subtitles.image.iter().any(|f| f == name);
    }
    let styled = STYLED_SUBTITLES.contains(&codec);
    let text = profile.subtitles.text.iter().any(|t| t == "webvtt") && (styled || TEXT_SUBTITLES.contains(&codec));
    !(text || (styled && profile.subtitles.styled.iter().any(|f| f == "ass")))
}

/// Picture heights a conversion makes, largest first.
const RUNGS: [u32; 6] = [2160, 1440, 1080, 720, 480, 360];

/// The smallest picture height that fills a screen this tall.
pub(crate) fn screen_rung(screen: u32) -> u32 {
    RUNGS.iter().rev().copied().find(|h| *h * 10 >= screen * 9).unwrap_or(2160)
}

/// The bitrate a converted picture of this height gets, in bits per second.
pub fn bitrate_for(height: u32) -> u64 {
    match height {
        h if h > 1440 => 20_000_000,
        h if h > 1080 => 12_000_000,
        h if h > 720 => 8_000_000,
        h if h > 480 => 4_000_000,
        _ => 2_000_000,
    }
}

/// Decide how to play `facts` on a client with `profile`, with what the person picked.
pub fn decide(facts: &MediaFacts, profile: &Profile, choice: &Choice) -> Decision {
    // Plain text the client reads out of the original itself is no reason to do anything to the file. It is
    // not in what is repackaged, so that goes on below as for every other client.
    let in_file = |s: &&Stream| {
        s.filename.is_none()
            && TEXT_SUBTITLES.contains(&s.codec.as_str())
            && profile.subtitles.embedded.contains(&s.codec)
    };
    let wanted = choice.subtitle.and_then(|i| facts.subtitles().find(|s| s.index == i));
    if let Some(s) = wanted.filter(in_file) {
        let plain = decide(facts, profile, &Choice { subtitle: None, ..choice.clone() });
        if plain.method == Method::Direct {
            return Decision { subtitle: Some(StreamPlan::new("client", s.index, &s.codec)), ..plain };
        }
    }
    let mut reasons = Vec::new();
    let video = facts.video();
    let audio_index = choice.audio.or_else(|| pick_audio(facts, profile));
    let audio = audio_index.and_then(|i| facts.audio().find(|a| a.index == i));
    let limit = match (profile.max_bitrate, choice.max_bitrate) {
        (0, b) | (b, 0) => b,
        (a, b) => a.min(b),
    };

    // Subtitles first: a picture subtitle the client cannot draw means burning it in.
    let mut burn = false;
    let subtitle = choice.subtitle.and_then(|i| facts.subtitles().find(|s| s.index == i)).map(|s| {
        let codec = s.codec.as_str();
        let text_ok = profile.subtitles.text.iter().any(|t| t == "webvtt");
        if let Some((_, name)) = IMAGE_SUBTITLES.iter().find(|(c, _)| *c == codec) {
            if profile.subtitles.image.iter().any(|f| f == name) {
                StreamPlan::new("client", s.index, name)
            } else {
                burn = true;
                reasons.push("subtitle_burn_in");
                StreamPlan::new("burn", s.index, codec)
            }
        } else if STYLED_SUBTITLES.contains(&codec) && profile.subtitles.styled.iter().any(|f| f == "ass") {
            StreamPlan::new("client", s.index, "ass")
        } else if (TEXT_SUBTITLES.contains(&codec) || STYLED_SUBTITLES.contains(&codec)) && text_ok {
            let mut plan = StreamPlan::new("convert", s.index, "webvtt");
            plan.from = Some(codec.to_string());
            plan
        } else {
            burn = true;
            reasons.push("subtitle_burn_in");
            StreamPlan::new("burn", s.index, codec)
        }
    });

    let video_copy = video.map(|v| video_ok(v, profile, &mut reasons)).unwrap_or(true);
    let source_height = video.and_then(|v| v.height).unwrap_or(0);
    let asked_lower = choice.max_height.is_some_and(|h| h < source_height);
    if asked_lower {
        reasons.push("quality_chosen");
    }
    let bitrate_ok = limit == 0 || facts.bit_rate.unwrap_or(0) <= limit;
    if !bitrate_ok {
        reasons.push("bitrate_over_limit");
    }
    if choice.force_transcode && video_copy && bitrate_ok && !asked_lower && !burn {
        reasons.push("keyframes_not_read");
    }
    let transcode = choice.force_transcode || !(video_copy && bitrate_ok && !asked_lower && !burn);

    let audio_plan = audio.map(|a| {
        let support = profile.audio.iter().find(|s| s.codec == a.codec);
        let channels_ok = support.is_some_and(|s| s.max_channels.is_none_or(|m| a.channels.unwrap_or(2) <= m));
        if support.is_some() && channels_ok && HLS_AUDIO.contains(&a.codec.as_str()) {
            let mut plan = StreamPlan::new("copy", a.index, &a.codec);
            plan.channels = a.channels;
            plan.atmos = a.atmos && support.is_some_and(|s| s.atmos);
            plan
        } else {
            reasons.push(if support.is_some() && !channels_ok {
                "audio_channels_not_supported"
            } else {
                "audio_codec_not_supported"
            });
            // E-AC-3 5.1 when the client takes it (it keeps surround; there is no Atmos from
            // a converted track, ffmpeg cannot write it), else AAC.
            let eac3 = profile.audio.iter().find(|s| s.codec == "eac3");
            let aac_channels =
                profile.audio.iter().find(|s| s.codec == "aac").and_then(|s| s.max_channels).unwrap_or(2);
            let (codec, channels) = match eac3 {
                Some(s) if a.channels.unwrap_or(2) > 2 => {
                    ("eac3", a.channels.unwrap_or(6).min(s.max_channels.unwrap_or(6)).min(6))
                }
                _ => ("aac", a.channels.unwrap_or(2).min(aac_channels).min(6)),
            };
            let mut plan = StreamPlan::new("convert", a.index, codec);
            plan.from = Some(a.codec.clone());
            plan.channels = Some(channels);
            plan
        }
    });
    let audio_direct = audio.is_none_or(|a| profile.audio.iter().any(|s| s.codec == a.codec))
        && audio_plan.as_ref().is_none_or(|p| p.action == "copy");
    let container_ok = profile.containers.iter().any(|c| c == container_name(facts));
    // A browser given the file as it is plays the track the file starts with. A client that opens Matroska
    // files has a player of its own, which takes the track it is told.
    let right_sound = audio.is_none_or(|a| facts.first_sound().is_some_and(|first| first.index == a.index))
        || profile.containers.iter().any(|c| c == "mkv");

    let video_plan = video.map(|v| {
        if !transcode {
            let mut plan = StreamPlan::new("copy", v.index, &v.codec);
            plan.dolby_vision = dolby_vision(v, profile);
            return plan;
        }
        // Convert: HEVC when the client plays it and the server can encode it fast enough, else H.264.
        let hevc =
            profile.video.iter().find(|s| s.codec == "hevc").filter(|_| choice.allow_hevc_encode.unwrap_or(true));
        let target = if hevc.is_some() { "hevc" } else { "h264" };
        let support = hevc.or_else(|| profile.video.iter().find(|s| s.codec == "h264"));
        let mut height = source_height.max(1);
        for cap in [choice.max_height, support.and_then(|s| s.max_height), profile.display_height.map(screen_rung)]
            .into_iter()
            .flatten()
        {
            height = height.min(cap);
        }
        // No larger than the bitrate allowed can carry: 4K squeezed into 8 Mb/s looks worse and
        // costs four times the work of 1080p at the same bitrate.
        if limit > 0 {
            let fits = RUNGS.iter().copied().find(|h| *h <= height && bitrate_for(*h) <= limit + limit / 4);
            height = height.min(fits.unwrap_or(360));
        }
        let mut bitrate = bitrate_for(height);
        if limit > 0 {
            bitrate = bitrate.min(limit.saturating_sub(320_000).max(500_000));
        }
        let mut plan = StreamPlan::new("convert", v.index, target);
        plan.from = Some(v.codec.clone());
        plan.height = Some(height);
        plan.bitrate = Some(bitrate);
        plan.tone_map = match &v.hdr {
            Some(_) if v.hdr_base() == Some("sdr") => false,
            Some(hdr) => target == "h264" || !hevc.is_some_and(|s| shows_hdr(v, hdr, s)),
            None => false,
        };
        plan
    });
    let method = if transcode {
        Method::Transcode
    } else if !choice.no_direct
        && container_ok
        && audio_direct
        && right_sound
        && subtitle.as_ref().is_none_or(|s| s.action == "client")
    {
        Method::Direct
    } else {
        if !container_ok {
            reasons.insert(0, "container_not_supported");
        } else if !right_sound {
            reasons.push("audio_track_chosen");
        }
        Method::Remux
    };
    if method == Method::Direct {
        reasons.clear();
    }
    Decision { method, reasons, video: video_plan, audio: audio_plan, subtitle }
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
        Self::trim_end(&mut starts, end);
        Grid { starts, end }
    }

    /// For a transcode: short segments first, then even segments of `len` seconds. Keyframes are
    /// forced on these times. Playing starts after the first segment, so each next one must be
    /// made in less time than the ones before it play: with one second, then three, a stream had
    /// to be made at three times real time, and under load it stalled at once. With four of one
    /// second and three of two, 1.25 times is enough.
    pub fn fixed(start: f64, end: f64, len: f64) -> Grid {
        const OPENING: [f64; 7] = [1.0, 1.0, 1.0, 1.0, 2.0, 2.0, 2.0];
        let mut starts = vec![start];
        let mut t = start;
        let mut opening = OPENING.iter();
        loop {
            t += opening.next().copied().unwrap_or(len).min(len);
            if t >= end {
                break;
            }
            starts.push(t);
        }
        Self::trim_end(&mut starts, end);
        Grid { starts, end }
    }

    fn trim_end(starts: &mut Vec<f64>, end: f64) {
        // A last piece shorter than a second joins the one before.
        if starts.len() > 1 && end - starts[starts.len() - 1] < 1.0 {
            starts.pop();
        }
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

    /// A short fingerprint, so caches made on another grid are not mixed up.
    pub fn fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for s in &self.starts {
            ((s * 1000.0).round() as i64).hash(&mut h);
        }
        ((self.end * 1000.0).round() as i64).hash(&mut h);
        h.finish()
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
        "opus" => "opus".into(),
        "flac" => "fLaC".into(),
        "alac" => "alac".into(),
        _ => return None,
    })
}

/// The video stream as the client gets it: the source when copied, else what the encoder makes.
pub fn video_out(source: &Stream, plan: &StreamPlan) -> Stream {
    if plan.action == "copy" {
        return Stream { level: crate::level::lower(source).or(source.level), ..source.clone() };
    }
    let height = plan.height.unwrap_or(source.height.unwrap_or(1080));
    let width = match (source.width, source.height) {
        (Some(w), Some(h)) if h > 0 => ((w as u64 * height as u64 / h as u64) as u32 + 1) & !1,
        _ => height * 16 / 9,
    };
    let keep_hdr = !plan.tone_map && source.hdr.is_some();
    Stream {
        codec: plan.codec.clone(),
        profile: Some(if plan.codec == "hevc" && keep_hdr {
            "Main 10".into()
        } else if plan.codec == "hevc" {
            "Main".into()
        } else {
            "High".into()
        }),
        level: Some(match (plan.codec.as_str(), height) {
            ("hevc", h) if h > 1080 => 153,
            ("hevc", _) => 123,
            (_, h) if h > 1080 => 51,
            _ => 41,
        }),
        width: Some(width),
        height: Some(height),
        hdr: if keep_hdr { source.hdr.clone() } else { None },
        bit_depth: Some(if keep_hdr { 10 } else { 8 }),
        ..source.clone()
    }
}

/// The Dolby Vision name of a stream for a playlist, such as dvh1.08.06: its level goes by the
/// pictures a second and their size.
fn dolby_vision_name(video: &Stream) -> Option<String> {
    let profile = video.dovi_profile.filter(|_| video.hdr.as_deref() == Some("dovi"))?;
    let rate = video.frame_rate.unwrap_or(24.0);
    let level = match (video.width.unwrap_or(1920), rate) {
        (w, r) if w <= 1280 => {
            if r <= 24.5 {
                1
            } else {
                2
            }
        }
        (w, r) if w <= 1920 => {
            if r <= 24.5 {
                3
            } else if r <= 30.5 {
                4
            } else {
                5
            }
        }
        (_, r) if r <= 24.5 => 6,
        (_, r) if r <= 30.5 => 7,
        (_, r) if r <= 48.5 => 8,
        (_, r) if r <= 60.5 => 9,
        _ => 10,
    };
    Some(format!("dvh1.{profile:02}.{level:02}"))
}

/// One audio choice in the master playlist.
pub struct AudioEntry {
    pub index: u32,
    /// Unlike every other name in the group (`labels::make_unique`).
    pub name: String,
    /// A BCP 47 tag.
    pub language: Option<String>,
    pub default: bool,
    pub codecs: String,
    pub channels: u32,
    /// The client gets Dolby Atmos in E-AC-3.
    pub atmos: bool,
}

/// One subtitle choice in the master playlist (WebVTT).
pub struct SubtitleEntry {
    pub index: u32,
    pub name: String,
    pub language: Option<String>,
    pub forced: bool,
    /// For people who hear badly: it names speakers and sounds.
    pub hearing_impaired: bool,
}

pub fn master_playlist(video: &Stream, bandwidth: u64, audio: &[AudioEntry], subtitles: &[SubtitleEntry]) -> String {
    let mut out = String::from("#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-INDEPENDENT-SEGMENTS\n");
    for a in audio {
        let language = a.language.as_ref().map(|l| format!(",LANGUAGE=\"{l}\"")).unwrap_or_default();
        let name = &a.name;
        // Apple's way to say Atmos; 16 is what every such track is made with.
        let channels = if a.atmos { "16/JOC".to_string() } else { a.channels.to_string() };
        out.push_str(&format!(
            "#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio\",NAME=\"{name}\"{language},DEFAULT={yes},AUTOSELECT=YES,CHANNELS=\"{channels}\",URI=\"a/{i}/index.m3u8\"\n",
            yes = if a.default { "YES" } else { "NO" },
            i = a.index,
        ));
    }
    for s in subtitles {
        let language = s.language.as_ref().map(|l| format!(",LANGUAGE=\"{l}\"")).unwrap_or_default();
        let name = &s.name;
        let about = if s.hearing_impaired {
            ",CHARACTERISTICS=\"public.accessibility.transcribes-spoken-dialog,public.accessibility.describes-music-and-sound\""
        } else {
            ""
        };
        out.push_str(&format!(
            "#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"subs\",NAME=\"{name}\"{language},DEFAULT=NO,AUTOSELECT={},FORCED={}{about},URI=\"s/{}/index.m3u8\"\n",
            if s.forced { "YES" } else { "NO" },
            if s.forced { "YES" } else { "NO" },
            s.index,
        ));
    }
    // Profile 5 is Dolby Vision or nothing; profile 8 is named beside its base layer, for players
    // that show only that.
    let dolby = dolby_vision_name(video);
    let own = dolby.clone().filter(|_| video.dovi_profile == Some(5));
    let mut codecs = vec![own.or_else(|| codecs_name(video)).unwrap_or_else(|| "avc1.640028".into())];
    let supplemental = match (dolby, video.dovi_profile, video.hdr_base()) {
        (Some(name), Some(8), Some(base)) => {
            let brand = match base {
                "hlg" => "db4h",
                "sdr" => "db2g",
                _ => "db1p",
            };
            format!(",SUPPLEMENTAL-CODECS=\"{name}/{brand}\"")
        }
        _ => String::new(),
    };
    if let Some(first) = audio.iter().find(|a| a.default).or(audio.first()) {
        codecs.push(first.codecs.clone());
    }
    let resolution = match (video.width, video.height) {
        (Some(w), Some(h)) => format!(",RESOLUTION={w}x{h}"),
        _ => String::new(),
    };
    let range = match video.hdr_base() {
        Some("hlg") => ",VIDEO-RANGE=HLG",
        Some("sdr") | None => "",
        Some(_) => ",VIDEO-RANGE=PQ",
    };
    let rate = video.frame_rate.map(|r| format!(",FRAME-RATE={r:.3}")).unwrap_or_default();
    let audio_group = if audio.is_empty() { "" } else { ",AUDIO=\"audio\"" };
    let subtitle_group = if subtitles.is_empty() { "" } else { ",SUBTITLES=\"subs\"" };
    out.push_str(&format!(
        "#EXT-X-STREAM-INF:BANDWIDTH={bandwidth},CODECS=\"{}\"{supplemental}{resolution}{rate}{range}{audio_group}{subtitle_group}\nv/index.m3u8\n",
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

/// A subtitle playlist: the whole WebVTT file as one segment.
pub fn subtitle_playlist(duration: f64, file: &str) -> String {
    format!(
        "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:{}\n#EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXTINF:{duration:.3},\n{file}\n#EXT-X-ENDLIST\n",
        duration.ceil().max(1.0) as u64
    )
}

/// What known devices play. A convert job judges files against these; a client that cannot ask
/// its platform starts from one.
pub mod devices {
    use super::*;

    fn video(codec: &str, depths: &[u32], hdr: &[&str], max_height: Option<u32>) -> VideoSupport {
        VideoSupport {
            codec: codec.into(),
            bit_depth: depths.to_vec(),
            hdr: hdr.iter().map(|h| h.to_string()).collect(),
            max_width: max_height.map(|h| h * 16 / 9),
            max_height,
        }
    }

    fn audio(codec: &str, channels: u32, atmos: bool) -> AudioSupport {
        AudioSupport { codec: codec.into(), max_channels: Some(channels), atmos }
    }

    /// Apple TV 4K (2021 and later) through AVPlayer: HEVC with HDR10, HLG and Dolby Vision;
    /// Atmos only as E-AC-3 (JOC); no DTS, no TrueHD; text subtitles only.
    pub fn apple_tv_4k() -> Profile {
        Profile {
            containers: vec!["mp4".into()],
            video: vec![
                video("h264", &[8], &[], Some(2160)),
                video("hevc", &[8, 10], &["hdr10", "hlg", "dovi"], Some(2160)),
            ],
            audio: vec![
                audio("aac", 8, false),
                audio("ac3", 6, false),
                audio("eac3", 8, true),
                audio("alac", 8, false),
                audio("flac", 8, false),
            ],
            subtitles: SubtitleSupport { text: vec!["webvtt".into()], ..Default::default() },
            max_bitrate: 0,
            display_height: None,
        }
    }

    /// "Most support": what nearly every device plays: H.264 8-bit (4K stays 4K), AAC and AC-3,
    /// MP4, text subtitles.
    pub fn most_support() -> Profile {
        Profile {
            containers: vec!["mp4".into()],
            video: vec![video("h264", &[8], &[], Some(2160))],
            audio: vec![audio("aac", 6, false), audio("ac3", 6, false)],
            subtitles: SubtitleSupport { text: vec!["webvtt".into()], ..Default::default() },
            max_bitrate: 0,
            display_height: None,
        }
    }

    /// A desktop browser without hardware HEVC (Firefox, most Chrome): H.264, VP9 and AV1 8-bit,
    /// AAC, Opus, FLAC; the web player draws ASS and PGS.
    pub fn browser() -> Profile {
        Profile {
            containers: vec!["mp4".into(), "webm".into()],
            video: vec![video("h264", &[8], &[], None), video("vp9", &[8], &[], None), video("av1", &[8], &[], None)],
            audio: vec![
                audio("aac", 2, false),
                audio("opus", 2, false),
                audio("flac", 2, false),
                audio("mp3", 2, false),
            ],
            subtitles: SubtitleSupport {
                text: vec!["webvtt".into()],
                styled: vec!["ass".into()],
                image: vec!["pgs".into()],
                ..Default::default()
            },
            max_bitrate: 0,
            display_height: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(kind: &str, codec: &str) -> Stream {
        Stream { kind: kind.into(), codec: codec.into(), ..Default::default() }
    }

    fn facts(container: &str, video: &str, audio: &str) -> MediaFacts {
        let mut v = stream("video", video);
        v.height = Some(1080);
        v.width = Some(1920);
        let mut a = stream("audio", audio);
        a.index = 1;
        a.channels = Some(6);
        a.default = true;
        MediaFacts { container: container.into(), duration: 60.0, streams: vec![v, a], ..Default::default() }
    }

    fn browser() -> Profile {
        Profile {
            containers: vec!["mp4".into(), "webm".into()],
            video: vec![VideoSupport { codec: "h264".into(), ..Default::default() }],
            audio: vec![AudioSupport { codec: "aac".into(), max_channels: Some(6), atmos: false }],
            subtitles: SubtitleSupport { text: vec!["webvtt".into()], ..Default::default() },
            ..Default::default()
        }
    }

    fn none() -> Choice {
        Choice::default()
    }

    #[test]
    fn mp4_with_playable_streams_is_played_as_it_is() {
        let d = decide(&facts("mov,mp4,m4a,3gp,3g2,mj2", "h264", "aac"), &browser(), &none());
        assert_eq!(d.method, Method::Direct);
        assert!(d.reasons.is_empty());
    }

    #[test]
    fn plain_text_a_client_reads_out_of_the_original_never_changes_the_method() {
        let with = |container: &str, sound: &str, codec: &str| {
            let mut f = facts(container, "h264", sound);
            f.streams.push(Stream { index: 2, ..stream("subtitle", codec) });
            f
        };
        let mut app = browser();
        app.containers.push("mkv".into());
        let chosen = Choice { subtitle: Some(2), ..none() };
        let way = |f: &MediaFacts, p: &Profile| {
            let d = decide(f, p, &chosen);
            let s = d.subtitle.unwrap();
            (d.method, s.action, s.codec)
        };
        let (mkv, mp4) = ("matroska,webm", "mov,mp4,m4a,3gp,3g2,mj2");
        // Who does not say it gets what it got.
        assert_eq!(way(&with(mkv, "aac", "subrip"), &app), (Method::Remux, "convert", "webvtt".into()));
        app.subtitles.embedded = vec!["subrip".into(), "mov_text".into(), "ass".into()];
        assert_eq!(way(&with(mkv, "aac", "subrip"), &app), (Method::Direct, "client", "subrip".into()));
        assert_eq!(way(&with(mp4, "aac", "mov_text"), &app), (Method::Direct, "client", "mov_text".into()));
        // Not named, or no plain text.
        assert_eq!(way(&with(mkv, "aac", "webvtt"), &app), (Method::Remux, "convert", "webvtt".into()));
        assert_eq!(way(&with(mkv, "aac", "ass"), &app), (Method::Remux, "convert", "webvtt".into()));
        // What is repackaged for another reason does not have it: as text, as always.
        assert_eq!(way(&with(mkv, "dts", "subrip"), &app), (Method::Remux, "convert", "webvtt".into()));
        // Beside a version, not in it.
        let mut beside = with(mkv, "aac", "subrip");
        beside.streams[2].filename = Some("2.srt".into());
        assert_eq!(way(&beside, &app), (Method::Remux, "convert", "webvtt".into()));
    }

    #[test]
    fn mkv_with_dts_is_repackaged_and_only_the_sound_converted() {
        let d = decide(&facts("matroska,webm", "h264", "dts"), &browser(), &none());
        assert_eq!(d.method, Method::Remux);
        assert_eq!(d.reasons, vec!["container_not_supported", "audio_codec_not_supported"]);
        assert_eq!(d.video.unwrap().action, "copy");
        let audio = d.audio.unwrap();
        assert_eq!((audio.action, audio.codec.as_str(), audio.channels), ("convert", "aac", Some(6)));
    }

    #[test]
    fn a_video_codec_the_client_lacks_means_a_transcode_to_h264() {
        let d = decide(&facts("matroska,webm", "hevc", "aac"), &browser(), &none());
        assert_eq!(d.method, Method::Transcode);
        assert_eq!(d.reasons, vec!["video_codec_not_supported"]);
        let v = d.video.unwrap();
        assert_eq!((v.codec.as_str(), v.height, v.bitrate), ("h264", Some(1080), Some(8_000_000)));
    }

    #[test]
    fn the_playlist_names_dolby_vision_atmos_and_languages() {
        let mut f = facts("matroska,webm", "hevc", "eac3");
        let v = &mut f.streams[0];
        (v.hdr, v.dovi_profile, v.dovi_compat) = (Some("dovi".into()), Some(8), Some(1));
        (v.width, v.height, v.frame_rate, v.profile) = (Some(3840), Some(2160), Some(23.976), Some("Main 10".into()));
        let master = |f: &MediaFacts, p: &Profile| {
            let d = decide(f, p, &none());
            let (source, plan) = (f.video().unwrap(), d.video.unwrap());
            let sound = [AudioEntry {
                index: 1,
                name: "English".into(),
                language: Some("en".into()),
                default: true,
                codecs: "ec-3".into(),
                channels: 6,
                atmos: true,
            }];
            master_playlist(&video_out(&shown_as(source, &plan), &plan), 20_000_000, &sound, &[])
        };
        let tv = devices::apple_tv_4k();
        let m = master(&f, &tv);
        assert!(m.contains(r#"CODECS="hvc1.2.4.L"#) && m.contains(r#"SUPPLEMENTAL-CODECS="dvh1.08.06/db1p""#), "{m}");
        assert!(m.contains(r#"LANGUAGE="en",DEFAULT=YES,AUTOSELECT=YES,CHANNELS="16/JOC""#), "{m}");
        assert!(m.contains("VIDEO-RANGE=PQ"), "{m}");
        // A screen with HDR10 only is told of the base layer and nothing else.
        let mut plain = devices::apple_tv_4k();
        plain.video[1].hdr = vec!["hdr10".into()];
        let m = master(&f, &plain);
        assert!(!m.contains("dvh1") && m.contains("VIDEO-RANGE=PQ"), "{m}");
        (f.streams[0].dovi_profile, f.streams[0].dovi_compat) = (Some(5), Some(0));
        let m = master(&f, &tv);
        assert!(m.contains(r#"CODECS="dvh1.05.06,ec-3""#) && !m.contains("SUPPLEMENTAL"), "{m}");
    }

    #[test]
    fn dolby_vision_is_copied_when_the_screen_shows_its_base_layer() {
        let show = |profile, compat, hdr: &str| {
            let mut f = facts("matroska,webm", "hevc", "aac");
            let v = &mut f.streams[0];
            (v.hdr, v.dovi_profile, v.dovi_compat) = (Some("dovi".into()), Some(profile), Some(compat));
            let mut p = browser();
            p.video = vec![VideoSupport { codec: "hevc".into(), hdr: vec![hdr.into()], ..Default::default() }];
            decide(&f, &p, &none()).video.is_some_and(|v| v.action == "copy")
        };
        assert!(show(7, 6, "hdr10"));
        assert!(show(8, 1, "hdr10"));
        assert!(show(8, 4, "hlg"));
        assert!(!show(8, 4, "hdr10"));
        assert!(!show(5, 0, "hdr10"));
        assert!(show(5, 0, "dovi"));
    }

    #[test]
    fn hdr_to_an_sdr_client_is_tone_mapped_and_a_lower_quality_scales() {
        let mut f = facts("matroska,webm", "hevc", "aac");
        f.streams[0].hdr = Some("hdr10".into());
        f.streams[0].height = Some(2160);
        f.streams[0].width = Some(3840);
        let choice = Choice { max_height: Some(720), ..Default::default() };
        let v = decide(&f, &browser(), &choice).video.unwrap();
        assert!(v.tone_map);
        assert_eq!((v.height, v.bitrate), (Some(720), Some(4_000_000)));
        // Apple TV shows HDR10: a lower quality stays HEVC with HDR.
        let v = decide(&f, &devices::apple_tv_4k(), &choice).video.unwrap();
        assert_eq!((v.codec.as_str(), v.tone_map), ("hevc", false));
    }

    #[test]
    fn subtitles_are_drawn_converted_or_burned() {
        let mut f = facts("matroska,webm", "h264", "aac");
        let mut pgs = stream("subtitle", "hdmv_pgs_subtitle");
        pgs.index = 2;
        let mut ass = stream("subtitle", "ass");
        ass.index = 3;
        f.streams.extend([pgs, ass]);
        let mut p = browser();
        let d = decide(&f, &p, &Choice { subtitle: Some(3), ..Default::default() });
        assert_eq!((d.method, d.subtitle.unwrap().codec.as_str()), (Method::Remux, "webvtt"));
        let d = decide(&f, &p, &Choice { subtitle: Some(2), ..Default::default() });
        assert_eq!((d.method, d.subtitle.unwrap().action), (Method::Transcode, "burn"));
        assert!(d.reasons.contains(&"subtitle_burn_in"));
        p.subtitles.image = vec!["pgs".into()];
        p.subtitles.styled = vec!["ass".into()];
        let d = decide(&f, &p, &Choice { subtitle: Some(2), ..Default::default() });
        assert_eq!((d.method, d.subtitle.unwrap().action), (Method::Remux, "client"));
        let d = decide(&f, &p, &Choice { subtitle: Some(3), ..Default::default() });
        assert_eq!(d.subtitle.unwrap().codec, "ass");
    }

    #[test]
    fn apple_tv_gets_the_e_ac_3_atmos_track_and_never_atmos_from_truehd() {
        let mut f = facts("matroska,webm", "hevc", "truehd");
        f.streams[1].atmos = true;
        f.streams[1].channels = Some(8);
        let mut eac3 = stream("audio", "eac3");
        eac3.index = 2;
        eac3.channels = Some(6);
        eac3.atmos = true;
        f.streams.push(eac3);
        let tv = devices::apple_tv_4k();
        let d = decide(&f, &tv, &none());
        let a = d.audio.unwrap();
        assert_eq!((a.index, a.action, a.atmos), (2, "copy", true));
        // Asked for the TrueHD track: converted to E-AC-3 5.1, and not called Atmos.
        let a = decide(&f, &tv, &Choice { audio: Some(1), ..Default::default() }).audio.unwrap();
        assert_eq!((a.action, a.codec.as_str(), a.channels, a.atmos), ("convert", "eac3", Some(6), false));
    }

    #[test]
    fn segments_start_on_keyframes_and_last_at_least_the_minimum() {
        let kf = [0.0, 2.419, 5.005, 9.968, 12.429, 14.973, 19.937, 22.439, 27.402, 59.5];
        let grid = Grid::from_keyframes(&kf, 60.0, 3.0);
        assert_eq!(grid.starts, vec![0.0, 5.005, 9.968, 14.973, 19.937, 27.402]);
        assert_eq!(grid.segment_at(27.402), 5);
        assert_eq!(grid.segment_at(27.401), 4);
        assert_eq!(grid.segment_of_video(27.319), 5);
        assert_eq!(grid.target_duration(), 33);
        let playlist = media_playlist(&grid);
        assert!(playlist.contains("#EXTINF:5.005000,\n0.m4s\n"));
        assert!(playlist.ends_with("5.m4s\n#EXT-X-ENDLIST\n"));
        let fixed = Grid::fixed(0.0, 10.5, 3.0);
        assert_eq!(fixed.starts, vec![0.0, 1.0, 2.0, 3.0, 4.0, 6.0, 8.0]);
        let long = Grid::fixed(0.0, 30.0, 3.0);
        assert_eq!(long.starts[7..], [10.0, 13.0, 16.0, 19.0, 22.0, 25.0, 28.0]);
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
        assert_eq!(codecs_name(&stream("audio", "opus")).unwrap(), "opus");
    }

    #[test]
    fn hevc_transcode_falls_back_to_h264_when_server_lacks_hevc_encoder() {
        let mut f = facts("matroska,webm", "av1", "aac");
        f.streams[0].hdr = Some("hdr10".into());
        let tv = devices::apple_tv_4k();
        let without_hevc = Choice { allow_hevc_encode: Some(false), ..Default::default() };
        let d = decide(&f, &tv, &without_hevc);
        let v = d.video.unwrap();
        assert_eq!(v.codec, "h264");
        assert!(v.tone_map, "H.264 fallback tone-maps HDR to SDR");
    }
}

#[cfg(test)]
mod size_tests {
    use super::*;

    fn hdr_4k() -> MediaFacts {
        let v = Stream {
            kind: "video".into(),
            codec: "hevc".into(),
            height: Some(2160),
            width: Some(3840),
            bit_depth: Some(10),
            hdr: Some("hdr10".into()),
            ..Default::default()
        };
        MediaFacts { container: "matroska,webm".into(), duration: 60.0, streams: vec![v], ..Default::default() }
    }

    #[test]
    fn a_converted_picture_fits_the_bitrate_and_the_screen() {
        let mut p = devices::browser();
        // 8 Mb/s carries 1080p, not 4K.
        let d = decide(&hdr_4k(), &p, &Choice { max_bitrate: 7_600_000, ..Default::default() });
        assert_eq!(d.video.unwrap().height, Some(1080));
        // 4 Mb/s: 720p.
        let d = decide(&hdr_4k(), &p, &Choice { max_bitrate: 4_000_000, ..Default::default() });
        assert_eq!(d.video.unwrap().height, Some(720));
        // No limit, a 1440-line screen: 1440p, not 4K.
        p.display_height = Some(1440);
        let d = decide(&hdr_4k(), &p, &Choice::default());
        assert_eq!(d.video.unwrap().height, Some(1440));
        assert_eq!(screen_rung(1117), 1080);
    }
}
