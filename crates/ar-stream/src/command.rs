//! The one place that turns a job into ffmpeg arguments. A play session and a convert job both
//! describe what they want in these terms (what to copy, what to encode and how, where it goes),
//! and nothing outside this module writes an ffmpeg flag. A Rust engine later takes the same
//! description.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::facts::Stream;

/// Where frames are decoded, filtered and encoded.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Hardware {
    /// The processor.
    #[default]
    None,
    VideoToolbox,
    Qsv,
    Vaapi,
    Nvenc,
}

impl Hardware {
    pub fn from_name(name: &str) -> Hardware {
        match name {
            "videotoolbox" => Hardware::VideoToolbox,
            "qsv" => Hardware::Qsv,
            "vaapi" => Hardware::Vaapi,
            "nvenc" => Hardware::Nvenc,
            _ => Hardware::None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Hardware::None => "none",
            Hardware::VideoToolbox => "videotoolbox",
            Hardware::Qsv => "qsv",
            Hardware::Vaapi => "vaapi",
            Hardware::Nvenc => "nvenc",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Hash)]
#[serde(rename_all = "lowercase")]
pub enum VideoCodec {
    #[default]
    H264,
    Hevc,
    Av1,
}

impl VideoCodec {
    pub fn name(self) -> &'static str {
        match self {
            VideoCodec::H264 => "h264",
            VideoCodec::Hevc => "hevc",
            VideoCodec::Av1 => "av1",
        }
    }

    /// The ffmpeg encoder for this codec on this hardware.
    pub fn encoder(self, hw: Hardware) -> &'static str {
        match (self, hw) {
            (VideoCodec::H264, Hardware::None) => "libx264",
            (VideoCodec::Hevc, Hardware::None) => "libx265",
            (VideoCodec::Av1, Hardware::None) => "libsvtav1",
            (VideoCodec::H264, Hardware::VideoToolbox) => "h264_videotoolbox",
            (VideoCodec::Hevc, Hardware::VideoToolbox) => "hevc_videotoolbox",
            (VideoCodec::Av1, Hardware::VideoToolbox) => "libsvtav1",
            (VideoCodec::H264, Hardware::Qsv) => "h264_qsv",
            (VideoCodec::Hevc, Hardware::Qsv) => "hevc_qsv",
            (VideoCodec::Av1, Hardware::Qsv) => "av1_qsv",
            (VideoCodec::H264, Hardware::Vaapi) => "h264_vaapi",
            (VideoCodec::Hevc, Hardware::Vaapi) => "hevc_vaapi",
            (VideoCodec::Av1, Hardware::Vaapi) => "av1_vaapi",
            (VideoCodec::H264, Hardware::Nvenc) => "h264_nvenc",
            (VideoCodec::Hevc, Hardware::Nvenc) => "hevc_nvenc",
            (VideoCodec::Av1, Hardware::Nvenc) => "av1_nvenc",
        }
    }
}

/// How HDR is turned into SDR, best first. Chosen from what the ffmpeg build has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Hash)]
#[serde(rename_all = "lowercase")]
pub enum ToneMap {
    /// On the GPU of the hardware path (scale_vt, vpp_qsv, tonemap_vaapi, tonemap_cuda).
    Hardware,
    /// HLG on a chip that has no way for it: HLG was made to be shown by an ordinary screen, so only
    /// its colours are made stronger (VA-API). Near the right picture, not the same.
    Colours,
    /// jellyfin-ffmpeg's fast software filter.
    Tonemapx,
    /// zimg: correct, slower.
    Zscale,
    /// Without zimg: an approximation, better than the pale picture of no tone mapping.
    Basic,
}

/// What an HDR picture gets before Intel's chip makes SDR of it, which by itself comes out too dark.
/// Chosen by the start-up test, which measures grey steps against the right curve.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Hash)]
pub struct Lift {
    /// Added to the picture's values, in steps of 8 bits.
    pub brightness: i32,
    /// They are stretched by this first, in hundredths.
    pub contrast: u32,
    /// The colours are made stronger by this, in hundredths. Only with `ToneMap::Colours`.
    #[serde(default = "hundred", skip_serializing_if = "is_hundred")]
    pub saturation: u32,
    /// The colours are changed in 10 bits, so that their steps stay as small as they were. It takes the
    /// chip longer. Only with `ToneMap::Colours`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ten_bit: bool,
}

fn hundred() -> u32 {
    100
}

fn is_hundred(n: &u32) -> bool {
    *n == 100
}

impl Lift {
    /// The picture as it is.
    pub const NONE: Lift = Lift { brightness: 0, contrast: 100, saturation: 100, ten_bit: false };
}

impl ToneMap {
    /// The graphics chip does it all; else the picture goes through the processor.
    pub fn on_the_chip(self) -> bool {
        matches!(self, ToneMap::Hardware | ToneMap::Colours)
    }
}

/// A subtitle drawn into the picture.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Burn {
    /// A text subtitle (SRT, ASS): drawn by libass. `nth` counts subtitle streams from 0.
    Text { nth: u32 },
    /// A picture subtitle (PGS, VobSub): laid over the picture. `index` is the stream index.
    Image { index: u32 },
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct VideoEncode {
    pub codec: VideoCodec,
    pub hardware: Hardware,
    /// Never larger than the source; the aspect ratio is kept.
    pub max_height: Option<u32>,
    /// Bits per second (capped, for streaming).
    pub bitrate: Option<u64>,
    /// Constant quality instead of a bitrate (for files): x264 CRF scale.
    pub quality: Option<u32>,
    pub tone_map: Option<ToneMap>,
    /// With `ToneMap::Hardware` or `ToneMap::Colours` on VA-API.
    pub lift: Option<Lift>,
    /// 10-bit output (HEVC, AV1); else 8-bit.
    pub ten_bit: bool,
    /// Keyframes at these source times (the segment grid), as well as wherever the encoder likes.
    pub keyframes_at: Vec<f64>,
    pub burn: Option<Burn>,
    /// Slower and smaller (files) instead of fast (streams).
    pub slow: bool,
    /// Repeat the encoder's headers at every keyframe. For a stream that goes on after another
    /// encoder failed in the middle: the player keeps the first one's init segment, and without
    /// these it cannot read a picture made by the second.
    pub inline_headers: bool,
    /// The processor reads the film and the hardware only encodes: for what the chip cannot read (AV1
    /// on older ones). 10-bit H.264, which no chip reads, is always done so.
    pub decode_on_processor: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum VideoOp {
    Copy,
    Encode(Box<VideoEncode>),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum AudioOp {
    Copy,
    Encode { codec: String, channels: u32, bitrate: u32 },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Map {
    Video {
        index: u32,
        op: VideoOp,
        source: Box<Stream>,
    },
    /// `default` marks the track players pick first (the Atmos track, say); the others are
    /// marked not default.
    Audio {
        index: u32,
        op: AudioOp,
        default: bool,
    },
    /// Copy a subtitle stream (files only); `mov_text` turns text into MP4's own format.
    Subtitle {
        index: u32,
        mov_text: bool,
    },
    /// A SubRip file beside the source, for a text track of an MP4.
    SubtitleFile {
        path: PathBuf,
        language: Option<String>,
        default: bool,
        forced: bool,
    },
    /// The picture from pieces that were made before, as a list for ffmpeg. `offset`: when its first one shows.
    Joined {
        list: PathBuf,
        offset: f64,
        codec: VideoCodec,
    },
    /// Font attachments of an MKV (files only), so ASS keeps its look.
    Attachments,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Output {
    /// Fragmented MP4 on stdout for a stream: source timestamps moved `offset` seconds forward.
    Stream { offset: f64 },
    /// A file (convert job).
    File { path: PathBuf, container: Container },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Container {
    Mkv,
    Mp4,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub input: PathBuf,
    /// Start reading here (seconds of the source).
    pub start: Option<f64>,
    /// And for so many seconds; None to the end.
    pub length: Option<f64>,
    pub maps: Vec<Map>,
    pub output: Output,
}

/// Locate the Linux DRM render node for VA-API: `/dev/dri/renderD128` when present, else the
/// lowest-numbered `renderD*` node in `/dev/dri`.
pub fn vaapi_device() -> String {
    let default = Path::new("/dev/dri/renderD128");
    if default.exists() {
        return "/dev/dri/renderD128".into();
    }
    if let Ok(entries) = std::fs::read_dir("/dev/dri") {
        let mut nodes: Vec<String> = entries
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                name.starts_with("renderD").then(|| format!("/dev/dri/{name}"))
            })
            .collect();
        nodes.sort();
        if let Some(first) = nodes.into_iter().next() {
            return first;
        }
    }
    "/dev/dri/renderD128".into()
}

fn quote_filter_path(path: &Path) -> String {
    // FFmpeg parses `-vf` in two passes (`avfilter_graph_parse2` then the filter's option parser).
    // If the path has no filter/option metacharacters, keep it bare; otherwise wrap it in single
    // quotes for the option parser and backslash-escape metacharacters for the graph parser.
    let raw = path.to_string_lossy();
    if !raw.chars().any(|c| matches!(c, '\\' | ':' | '\'' | ',' | '[' | ']' | ';')) {
        return raw.into_owned();
    }
    let mut level1 = String::from("'");
    for c in raw.chars() {
        if c == '\'' {
            level1.push_str("'\\''");
        } else {
            level1.push(c);
        }
    }
    level1.push('\'');
    let mut level2 = String::with_capacity(level1.len() * 2);
    for c in level1.chars() {
        if matches!(c, '\\' | '\'' | ':' | ',' | '[' | ']' | ';') {
            level2.push('\\');
        }
        level2.push(c);
    }
    level2
}

/// Names for the colours of Dolby Vision without a base layer that the scaler takes.
const DOVI_NAMES: &str = "setparams=color_primaries=bt2020:color_trc=smpte2084:colorspace=bt2020nc";

/// The software filter chain that turns HDR into SDR BT.709.
fn software_tone_map(how: ToneMap) -> &'static str {
    match how {
        ToneMap::Tonemapx => "tonemapx=tonemap=bt2390:desat=0:peak=100:t=bt709:m=bt709:p=bt709:format=yuv420p",
        ToneMap::Zscale => {
            "zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,tonemap=tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv,format=yuv420p"
        }
        // No zimg: tone curve on the coded values, then the colour space. Not exact.
        ToneMap::Basic | ToneMap::Hardware | ToneMap::Colours => {
            "format=gbrpf32le,tonemap=tonemap=hable:desat=0,colorspace=all=bt709:iall=bt2020:itrc=bt2020-10:format=yuv420p"
        }
    }
}

/// The same for pictures that are small already, from HDR of this kind. Dolby Vision without a base layer
/// needs its names first.
pub(crate) fn tone_map_small(how: ToneMap, base: &str) -> String {
    let names = if base == "dovi" { format!("{DOVI_NAMES},") } else { String::new() };
    format!("{names}format=yuv420p10le,{}", software_tone_map(how))
}

/// Arguments for one ffmpeg run (without the program name).
pub fn args(job: &Job) -> Vec<String> {
    let mut a: Vec<String> = ["-hide_banner", "-loglevel", "error", "-nostdin"].map(String::from).to_vec();
    let stream = matches!(job.output, Output::Stream { .. });
    let mp4_out = matches!(job.output, Output::Stream { .. } | Output::File { container: Container::Mp4, .. });
    let video = job.maps.iter().find_map(|m| match m {
        Map::Video { index, op, source } => Some((*index, op, source)),
        _ => None,
    });
    let encode = video.and_then(|(_, op, _)| match op {
        VideoOp::Encode(e) => Some(e.as_ref()),
        VideoOp::Copy => None,
    });
    // A burned-in subtitle needs the frames in memory: the hardware then only encodes. So does tone
    // mapping on the processor for Quick Sync (whose hardware decoder drops HDR data) and for Dolby
    // Vision without a base layer (whose RPU reshaping data only software decoding preserves, and
    // whose tonemapx path requires yuv420p10le rather than GPU p010le).
    let soft_tonemap = encode.is_some_and(|e| e.tone_map.is_some_and(|t| !t.on_the_chip()));
    let dovi_only = video.is_some_and(|(_, _, s)| s.hdr_base() == Some("dovi"));
    let hw_frames = encode.is_some_and(|e| {
        e.hardware != Hardware::None
            && e.burn.is_none()
            && !e.decode_on_processor
            && !video.is_some_and(|(_, _, s)| s.codec == "h264" && s.bit_depth.unwrap_or(8) > 8)
            && !(soft_tonemap && (dovi_only || e.hardware == Hardware::Qsv))
    });

    // Input options.
    if let Some(e) = encode {
        match (e.hardware, hw_frames) {
            (Hardware::VideoToolbox, true) => {
                a.extend(["-hwaccel", "videotoolbox", "-hwaccel_output_format", "videotoolbox_vld"].map(String::from))
            }
            (Hardware::Qsv, _) => {
                a.extend(["-init_hw_device", "qsv=hw", "-filter_hw_device", "hw"].map(String::from));
                if hw_frames {
                    a.extend(["-hwaccel", "qsv", "-hwaccel_output_format", "qsv"].map(String::from));
                }
            }
            (Hardware::Vaapi, _) => {
                let dev = vaapi_device();
                a.extend([
                    "-init_hw_device".into(),
                    format!("vaapi=va:{dev}"),
                    "-filter_hw_device".into(),
                    "va".into(),
                ]);
                if hw_frames {
                    a.extend(["-hwaccel", "vaapi", "-hwaccel_output_format", "vaapi"].map(String::from));
                }
            }
            (Hardware::Nvenc, true) => {
                a.extend(["-hwaccel", "cuda", "-hwaccel_output_format", "cuda"].map(String::from))
            }
            _ => {}
        }
    }
    if stream {
        a.push("-copyts".into());
    }
    if let Some(start) = job.start.filter(|s| *s > 0.0) {
        a.extend(["-ss".into(), format!("{start:.6}")]);
    }
    if let Some(length) = job.length {
        a.extend(["-t".into(), format!("{length:.3}")]);
    }
    a.extend(["-i".into(), job.input.to_string_lossy().into_owned()]);
    for map in &job.maps {
        match map {
            Map::SubtitleFile { path, .. } => a.extend(["-i".into(), path.to_string_lossy().into_owned()]),
            Map::Joined { list, offset, .. } => {
                a.extend(["-itsoffset".into(), format!("{offset:.6}")]);
                a.extend(["-f", "concat", "-safe", "0", "-i"].map(String::from));
                a.push(list.to_string_lossy().into_owned());
            }
            _ => {}
        }
    }

    let mut files = 0usize;
    let mut audio_out = 0usize;
    let mut subtitle_out = 0usize;
    for map in &job.maps {
        match map {
            Map::Video { index, op: VideoOp::Copy, source } => {
                a.extend(["-map".into(), format!("0:{index}"), "-c:v".into(), "copy".into()]);
                // As the playlist names it: a level far above what the picture needs is set lower.
                let level = crate::level::lower(source);
                if let Some(level) = level.filter(|_| source.codec == "h264") {
                    a.extend(["-bsf:v".into(), format!("h264_metadata=level={level}")]);
                }
                // The playlist says hvc1 (what Apple players need); ffmpeg writes hev1 unless told.
                if source.codec == "hevc" {
                    let mut filters = Vec::new();
                    if mp4_out {
                        // Some Matroska releases store VPS/SPS/PPS in-band with an empty 23-byte
                        // hvcC record; routing through Annex-B makes ffmpeg's MP4 muxer populate
                        // hvcC in init.mp4 (required by Apple's hvc1 and dvh1 decoders).
                        filters.push("hevc_mp4toannexb".to_string());
                    }
                    filters.extend(level.map(|l| format!("hevc_metadata=level={l}")));
                    if !filters.is_empty() {
                        a.extend(["-bsf:v".into(), filters.join(",")]);
                    }
                    // With Dolby Vision, ffmpeg writes its record only when told that unofficial
                    // things are fine. Profile 5 has no other name than dvh1.
                    let dolby = source.dovi_profile.filter(|_| source.hdr.as_deref() == Some("dovi") && mp4_out);
                    a.extend(["-tag:v".into(), if dolby == Some(5) { "dvh1".into() } else { "hvc1".into() }]);
                    if dolby.is_some() {
                        a.extend(["-strict".into(), "unofficial".into()]);
                    }
                }
            }
            Map::Video { index, op: VideoOp::Encode(e), source } => {
                video_encode(&mut a, *index, e, source, hw_frames, job.start.unwrap_or(0.0))
            }
            Map::Audio { index, op, default } => {
                a.extend(["-map".into(), format!("0:{index}")]);
                a.extend([format!("-disposition:a:{audio_out}"), if *default { "default".into() } else { "0".into() }]);
                match op {
                    AudioOp::Copy => a.extend([format!("-c:a:{audio_out}"), "copy".into()]),
                    AudioOp::Encode { codec, channels, bitrate } => a.extend([
                        format!("-c:a:{audio_out}"),
                        codec.clone(),
                        format!("-ac:a:{audio_out}"),
                        channels.to_string(),
                        format!("-b:a:{audio_out}"),
                        format!("{bitrate}k"),
                    ]),
                }
                audio_out += 1;
            }
            Map::Subtitle { index, mov_text } => {
                a.extend(["-map".into(), format!("0:{index}")]);
                a.extend([format!("-c:s:{subtitle_out}"), if *mov_text { "mov_text".into() } else { "copy".into() }]);
                subtitle_out += 1;
            }
            Map::SubtitleFile { language, default, forced, .. } => {
                files += 1;
                a.extend(["-map".into(), format!("{files}:0"), format!("-c:s:{subtitle_out}"), "mov_text".into()]);
                if let Some(language) = language {
                    a.extend([format!("-metadata:s:s:{subtitle_out}"), format!("language={language}")]);
                }
                let marks = match (default, forced) {
                    (true, true) => "default+forced",
                    (true, false) => "default",
                    (false, true) => "forced",
                    (false, false) => "0",
                };
                a.extend([format!("-disposition:s:{subtitle_out}"), marks.into()]);
                subtitle_out += 1;
            }
            Map::Joined { codec, .. } => {
                files += 1;
                a.extend(["-map".into(), format!("{files}:v:0"), "-c:v".into(), "copy".into()]);
                if *codec == VideoCodec::Hevc {
                    a.extend(["-tag:v", "hvc1"].map(String::from));
                }
            }
            Map::Attachments => a.extend(["-map".into(), "0:t?".into(), "-c:t".into(), "copy".into()]),
        }
    }

    match &job.output {
        Output::Stream { offset } => {
            let flags = if video.is_some() {
                "+frag_keyframe+empty_moov+default_base_moof+frag_discont+dash+delay_moov+skip_sidx"
            } else {
                "+empty_moov+default_base_moof+frag_discont+dash+delay_moov+skip_sidx"
            };
            a.extend(["-movflags".into(), flags.into()]);
            // One track in every piece. Unasked, ffmpeg adds a text track for the film's chapters
            // and a data track for its timecode, and Apple's player then refuses the whole stream.
            a.extend(["-map_chapters", "-1", "-write_tmcd", "0"].map(String::from));
            if video.is_none() {
                // Sound in quarter-second fragments; it is grouped into segments by time.
                a.extend(["-frag_duration".into(), "250000".into()]);
                a.extend(["-use_editlist".into(), "0".into()]);
            }
            // Video keeps its edit list: the first frame shows after its decode time (B-frames),
            // and without it the player sees a hole at the start.
            a.extend(["-output_ts_offset".into(), format!("{offset}")]);
            a.extend(["-avoid_negative_ts", "disabled", "-f", "mp4", "pipe:1"].map(String::from));
        }
        Output::File { path, container } => {
            match container {
                Container::Mp4 => a.extend(["-movflags".into(), "+faststart".into(), "-f".into(), "mp4".into()]),
                Container::Mkv => a.extend(["-f".into(), "matroska".into()]),
            }
            a.extend(["-y".into(), path.to_string_lossy().into_owned()]);
        }
    }
    a
}

/// The layout pictures have on the graphics chip.
fn surface(e: &VideoEncode) -> &'static str {
    if e.ten_bit && e.codec != VideoCodec::H264 { "p010" } else { "nv12" }
}

fn join_options(options: &[&str]) -> String {
    options.iter().copied().filter(|o| !o.is_empty()).collect::<Vec<_>>().join(":")
}

fn video_encode(a: &mut Vec<String>, index: u32, e: &VideoEncode, source: &Stream, hw_frames: bool, start_at: f64) {
    let height = e.max_height.filter(|h| source.height.is_some_and(|s| s > *h));
    let mut chain: Vec<String> = Vec::new();
    let mut upload_tail: Vec<String> = Vec::new();
    let hdr_out = e.tone_map.is_none() && source.hdr.is_some();
    if let (true, Some(how)) = (hw_frames, e.tone_map.filter(|t| !t.on_the_chip())) {
        // Decoded and made smaller on the GPU, tone mapped on the processor, encoded on the GPU.
        let size = |w: &str| height.map(|h| format!("w={w}:h={h}")).unwrap_or_default();
        match e.hardware {
            Hardware::VideoToolbox if height.is_some() => chain.push(format!("scale_vt={}", size("-2"))),
            Hardware::Vaapi => chain.push(format!("scale_vaapi={}", join_options(&[&size("-2"), "format=p010"]))),
            Hardware::Nvenc => chain.push(format!("scale_cuda={}", join_options(&[&size("-2"), "format=p010le"]))),
            _ => {}
        }
        chain.push("hwdownload,format=p010le".into());
        chain.push(software_tone_map(how).into());
        upload_tail.push(if e.hardware == Hardware::Vaapi { "format=nv12,hwupload" } else { "format=yuv420p" }.into());
    } else if hw_frames {
        match e.hardware {
            Hardware::VideoToolbox => {
                let mut f = String::from("scale_vt");
                let mut parts = Vec::new();
                if let Some(h) = height {
                    parts.push(format!("w=-2:h={h}"));
                }
                if e.tone_map.is_some() {
                    parts.push("color_matrix=bt709:color_primaries=bt709:color_transfer=bt709".into());
                }
                if !parts.is_empty() {
                    f.push('=');
                    f.push_str(&parts.join(":"));
                    chain.push(f);
                }
            }
            Hardware::Qsv => {
                let mut parts = vec![format!("format={}", if e.ten_bit { "p010" } else { "nv12" })];
                if let Some(h) = height {
                    parts.push(format!("w=-1:h={h}"));
                }
                if e.tone_map.is_some() {
                    parts.push("tonemap=1".into());
                }
                chain.push(format!("vpp_qsv={}", parts.join(":")));
            }
            Hardware::Vaapi => {
                let scale = height.map(|h| format!("w=-2:h={h}:")).unwrap_or_default();
                if e.tone_map == Some(ToneMap::Colours) {
                    let lift = e.lift.unwrap_or(Lift::NONE);
                    let [contrast, strength] = [lift.contrast, lift.saturation].map(|v| f64::from(v) / 100.0);
                    let colours = format!("procamp_vaapi=b={}:c={contrast}:s={strength}", lift.brightness);
                    let made = "format=nv12:out_color_matrix=bt709";
                    if lift.ten_bit {
                        chain.extend([format!("scale_vaapi={scale}format=p010"), colours]);
                        chain.push(format!("scale_vaapi={made}"));
                    } else {
                        chain.extend([format!("scale_vaapi={scale}{made}"), colours]);
                    }
                } else if e.tone_map.is_some() {
                    // Smaller first: changing the colours of a 4K picture took a small chip as long
                    // as everything else together.
                    if height.is_some() {
                        chain.push(format!("scale_vaapi={scale}format=p010"));
                    }
                    if let Some(lift) = e.lift {
                        let contrast = f64::from(lift.contrast) / 100.0;
                        chain.push(format!("procamp_vaapi=b={}:c={contrast}", lift.brightness));
                    }
                    chain.push("tonemap_vaapi=format=nv12:t=bt709:m=bt709:p=bt709".into());
                } else {
                    chain.push(format!("scale_vaapi={scale}format={}", if e.ten_bit { "p010" } else { "nv12" }));
                }
            }
            Hardware::Nvenc => {
                if e.tone_map.is_some() {
                    chain.push("tonemap_cuda=format=yuv420p:t=bt709:m=bt709:p=bt709".into());
                }
                let need_8bit = !e.ten_bit && e.tone_map.is_none() && source.bit_depth.unwrap_or(8) > 8;
                match (height, need_8bit) {
                    (Some(h), true) => chain.push(format!("scale_cuda=w=-2:h={h}:format=yuv420p")),
                    (Some(h), false) => chain.push(format!("scale_cuda=w=-2:h={h}")),
                    (None, true) => chain.push("scale_cuda=format=yuv420p".into()),
                    (None, false) => {}
                }
            }
            Hardware::None => {}
        }
    } else {
        // Dolby Vision without a base layer: its colours are named "IPT" or not at all, and the scaler
        // refuses both ("Function not implemented"). The names say nothing here, as the filter below
        // takes the colours from the picture's own Dolby Vision data; so it gets names the scaler takes.
        let dovi_only = e.tone_map.is_some() && source.hdr_base() == Some("dovi");
        if dovi_only {
            chain.push(DOVI_NAMES.into());
        }
        if let Some(h) = height {
            chain.push(format!("scale=w=-2:h={h}"));
        }
        if dovi_only {
            // Any other layout (p010 of a GPU) ends ffmpeg itself: "has to be yuv420p10".
            chain.push("format=yuv420p10le".into());
        }
        if let Some(how) = e.tone_map {
            chain.push(software_tone_map(how).into());
        }
        if let Some(Burn::Text { nth }) = &e.burn {
            // Filled in below: the subtitles filter needs the input path.
            chain.push(format!("@subtitles:{nth}"));
        }
        let pix = if e.ten_bit && e.codec != VideoCodec::H264 { "yuv420p10le" } else { "yuv420p" };
        match e.hardware {
            Hardware::Vaapi => upload_tail.push(format!("format={},hwupload", surface(e))),
            Hardware::Qsv => upload_tail.push(format!("format={},hwupload=extra_hw_frames=64", surface(e))),
            _ => upload_tail.push(format!("format={pix}")),
        }
    }
    let input_path = a.iter().position(|x| x == "-i").and_then(|i| a.get(i + 1)).cloned().unwrap_or_default();
    let chain: Vec<String> = chain
        .into_iter()
        .map(|f| match f.strip_prefix("@subtitles:") {
            Some(nth) => format!("subtitles=filename={}:si={nth}", quote_filter_path(Path::new(&input_path))),
            None => f,
        })
        .collect();
    match &e.burn {
        Some(Burn::Image { index: sub }) => {
            // Scale and tone-map the video first, resize the bitmap subtitle stream to match the
            // video's dimensions with `scale2ref`, overlay, and then convert/upload pixel format.
            let pre = if chain.is_empty() {
                format!("[0:{index}]null[base]")
            } else {
                format!("[0:{index}]{}[base]", chain.join(","))
            };
            let post = if upload_tail.is_empty() { String::new() } else { format!(",{}", upload_tail.join(",")) };
            a.extend([
                "-filter_complex".into(),
                format!("{pre};[0:{sub}][base]scale2ref[sub][base];[base][sub]overlay=eof_action=pass{post}[v]"),
            ]);
            a.extend(["-map".into(), "[v]".into()]);
        }
        _ => {
            a.extend(["-map".into(), format!("0:{index}")]);
            let mut full = chain;
            full.extend(upload_tail);
            if !full.is_empty() {
                a.extend(["-vf".into(), full.join(",")]);
            }
        }
    }
    a.extend(["-c:v".into(), e.codec.encoder(e.hardware).into()]);
    if e.inline_headers {
        a.extend(["-bsf:v".into(), "dump_extra=freq=keyframe".into()]);
    }
    match (e.codec, e.hardware) {
        (VideoCodec::H264, Hardware::None) => {
            a.extend(["-preset".into(), if e.slow { "medium".into() } else { "veryfast".into() }]);
            a.extend(["-profile:v".into(), "high".into(), "-sc_threshold".into(), "0".into()]);
            if !e.slow {
                // For streams: the cheapest motion search that still looks right (measured: with these
                // a machine holds about twice as many conversions as with plain veryfast).
                a.extend(["-x264opts".into(), "subme=0:me_range=16:rc_lookahead=10:me=hex:open_gop=0".into()]);
            }
        }
        (VideoCodec::Hevc, Hardware::None) => {
            a.extend(["-preset".into(), if e.slow { "medium".into() } else { "veryfast".into() }]);
            a.extend(["-x265-params".into(), "log-level=error:scenecut=0".into(), "-tag:v".into(), "hvc1".into()]);
        }
        (VideoCodec::Av1, Hardware::None) => {
            a.extend(["-preset".into(), if e.slow { "6".into() } else { "10".into() }])
        }
        (codec, Hardware::VideoToolbox) => {
            if codec == VideoCodec::H264 {
                a.extend(["-profile:v".into(), "high".into()]);
            } else {
                a.extend(["-tag:v".into(), "hvc1".into()]);
            }
            // No -realtime: it paces the encoder (3 s of picture every 360 ms instead of every
            // 210 ms, measured), which makes every seek wait.
        }
        (_, Hardware::Qsv) => a.extend([
            "-preset".into(),
            if e.slow { "slow".into() } else { "veryfast".into() },
            "-forced_idr".into(),
            "1".into(),
        ]),
        (_, Hardware::Nvenc) => a.extend([
            "-preset".into(),
            if e.slow { "p5".into() } else { "p1".into() },
            "-forced-idr".into(),
            "1".into(),
        ]),
        // The chip's fastest way. Measured for HEVC on a Celeron J4125: twice as fast, the same size and
        // the same picture. H.264 gained nothing from it there and keeps the driver's own choice.
        (VideoCodec::Hevc, Hardware::Vaapi) => a.extend(["-compression_level".into(), "7".into()]),
        (_, Hardware::Vaapi) => {}
    }
    if e.codec == VideoCodec::Hevc && e.hardware != Hardware::None && e.hardware != Hardware::VideoToolbox {
        a.extend(["-tag:v".into(), "hvc1".into()]);
    }
    match (e.bitrate, e.quality) {
        // A software stream: constant quality, never above the bitrate allowed. Simple pictures
        // then cost fewer bits and less work than a fixed bitrate.
        (Some(b), _) if e.hardware == Hardware::None && !e.slow && e.codec == VideoCodec::H264 => a.extend([
            "-crf".into(),
            "23".into(),
            "-maxrate".into(),
            b.to_string(),
            "-bufsize".into(),
            (b * 2).to_string(),
        ]),
        (Some(b), _) => a.extend([
            "-b:v".into(),
            b.to_string(),
            "-maxrate".into(),
            b.to_string(),
            "-bufsize".into(),
            (b * 2).to_string(),
        ]),
        (None, Some(q)) => match e.hardware {
            Hardware::None => a.extend(["-crf".into(), q.to_string()]),
            Hardware::Qsv => a.extend(["-global_quality".into(), q.to_string()]),
            Hardware::Nvenc => a.extend(["-cq".into(), q.to_string()]),
            Hardware::Vaapi => a.extend(["-qp".into(), q.to_string()]),
            Hardware::VideoToolbox => a.extend(["-q:v".into(), (100 - q.min(50) * 2).to_string()]),
        },
        (None, None) => {}
    }
    if e.keyframes_at.is_empty() && e.quality.is_some() {
        // A file that is watched later: a jump finds a place to begin within a few seconds.
        a.extend(["-g".into(), "120".into()]);
    }
    if !e.keyframes_at.is_empty() {
        let times: Vec<f64> = e.keyframes_at.iter().copied().filter(|t| *t + 1e-3 >= start_at).collect();
        if !times.is_empty() {
            a.extend(["-force_key_frames".into(), key_frame_places(&times)]);
            // Long gaps between the forced ones; the encoder adds no keyframes of its own.
            a.extend(["-g".into(), "600".into()]);
        }
    }
    // Colour flags on the output make ffmpeg add a software conversion, which frames on the GPU
    // cannot go through: the hardware filters set the colour themselves.
    if hw_frames {
        return;
    }
    if hdr_out {
        // HDR kept (10-bit HEVC or AV1): pass the colour description on.
        for (flag, value) in [
            ("-color_primaries", source.color_primaries.as_deref()),
            ("-color_trc", source.color_transfer.as_deref()),
            ("-colorspace", source.color_space.as_deref()),
        ] {
            if let Some(v) = value {
                a.extend([flag.into(), v.into()]);
            }
        }
    } else if e.tone_map.is_some() {
        a.extend(["-color_primaries", "bt709", "-color_trc", "bt709", "-colorspace", "bt709"].map(String::from));
    }
}

/// Where ffmpeg must make keyframes, for `-force_key_frames`: every time in `times`, however long
/// the film, or the segments after the last one would have no place to begin. (Not as a formula:
/// ffmpeg counts the time in one from the first frame it makes, which is up to a frame off.)
///
/// Windows takes a command line of 32,767 characters. The list stops short of that there, which
/// only a film of well over three hours reaches.
pub fn key_frame_places(times: &[f64]) -> String {
    let longest = if cfg!(windows) { 27_000 } else { usize::MAX };
    let mut list = String::new();
    for time in times {
        if list.len() > longest {
            break;
        }
        if !list.is_empty() {
            list.push(',');
        }
        // "1203" for 1203.000: short, as there are thousands.
        let text = format!("{time:.3}");
        list.push_str(text.trim_end_matches('0').trim_end_matches('.'));
    }
    list
}

/// The format a subtitle is extracted to for a client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubtitleFormat {
    /// Text for any player. Carries the HLS time map, so cues line up with the shifted stream.
    WebVtt,
    /// Styled ASS, for players that draw it.
    Ass,
    /// Blu-ray pictures (PGS), for players that draw them.
    Sup,
    /// DVD pictures (VobSub) as they are, to be kept: no player here draws them.
    Mks,
}

impl SubtitleFormat {
    pub fn extension(self) -> &'static str {
        match self {
            SubtitleFormat::WebVtt => "vtt",
            SubtitleFormat::Ass => "ass",
            SubtitleFormat::Sup => "sup",
            SubtitleFormat::Mks => "mks",
        }
    }

    /// ffmpeg's encoder and container for it.
    fn written_as(self) -> (&'static str, &'static str) {
        match self {
            SubtitleFormat::WebVtt => ("webvtt", "webvtt"),
            SubtitleFormat::Ass => ("ass", "ass"),
            SubtitleFormat::Sup => ("copy", "sup"),
            SubtitleFormat::Mks => ("copy", "matroska"),
        }
    }
}

/// Arguments that extract one subtitle stream of the whole file into `out`.
pub fn subtitle_args(input: &Path, index: u32, format: SubtitleFormat, out: &Path) -> Vec<String> {
    subtitles_args(input, &[(index, format, out.to_path_buf())])
}

/// Arguments that extract several subtitles in one reading of the film.
pub fn subtitles_args(input: &Path, wanted: &[(u32, SubtitleFormat, PathBuf)]) -> Vec<String> {
    let mut a: Vec<String> = ["-hide_banner", "-loglevel", "error", "-nostdin", "-i"].map(String::from).to_vec();
    a.push(input.to_string_lossy().into_owned());
    for (index, format, out) in wanted {
        let (codec, muxer) = format.written_as();
        a.extend(["-map".into(), format!("0:{index}")]);
        a.extend(["-c:s", codec, "-f", muxer, "-y"].map(String::from));
        a.push(out.to_string_lossy().into_owned());
    }
    a
}

/// Arguments that read the picture and the sound of a file, from `from` on and for `length` seconds or to the
/// end, and write nothing: every error in it is told, each time.
pub fn read_through_args(input: &Path, hardware: Hardware, from: f64, length: Option<f64>) -> Vec<String> {
    let mut a: Vec<String> = ["-hide_banner", "-loglevel", "repeat+error", "-nostdin"].map(String::from).to_vec();
    let on_chip: &[&str] = match hardware {
        Hardware::None => &[],
        Hardware::VideoToolbox => &["-hwaccel", "videotoolbox", "-hwaccel_output_format", "videotoolbox_vld"],
        Hardware::Qsv => &["-init_hw_device", "qsv=hw", "-hwaccel", "qsv", "-hwaccel_output_format", "qsv"],
        Hardware::Vaapi => &["-hwaccel", "vaapi", "-hwaccel_output_format", "vaapi"],
        Hardware::Nvenc => &["-hwaccel", "cuda", "-hwaccel_output_format", "cuda"],
    };
    a.extend(on_chip.iter().map(|s| s.to_string()));
    if hardware == Hardware::Vaapi {
        a.extend(["-hwaccel_device".into(), vaapi_device()]);
    }
    if from > 0.0 {
        a.extend(["-ss".into(), format!("{from:.3}")]);
    }
    if let Some(length) = length {
        a.extend(["-t".into(), format!("{length:.3}")]);
    }
    a.extend(["-i".into(), input.to_string_lossy().into_owned()]);
    a.extend(["-map", "0:v:0", "-map", "0:a?", "-f", "null", "-"].map(String::from));
    a
}

/// Arguments that write `count` pictures of a film from `at` seconds on to stdout, as plain values in
/// 4:2:0 with 10 bits, in this size. Read by the processor, whose word counts. `tone_map`: as SDR.
pub fn pictures_args(
    input: &Path,
    source: &Stream,
    tone_map: Option<ToneMap>,
    at: f64,
    count: usize,
    (w, h): (u32, u32),
) -> Vec<String> {
    let mut chain = Vec::new();
    if source.hdr_base() == Some("dovi") && tone_map.is_some() {
        chain.push(DOVI_NAMES.to_string());
    }
    chain.push(format!("scale=w={w}:h={h}:out_range=tv"));
    if let Some(how) = tone_map {
        chain.push(format!("format=yuv420p10le,{}", software_tone_map(how)));
    }
    chain.push("format=yuv420p10le".into());
    let mut a: Vec<String> = ["-hide_banner", "-loglevel", "error", "-nostdin", "-ss"].map(String::from).to_vec();
    a.extend([format!("{at:.4}"), "-i".into(), input.to_string_lossy().into_owned()]);
    a.extend(["-map".into(), format!("0:{}", source.index), "-vf".into(), chain.join(",")]);
    // As many as there are: none is made twice where the times have a hole.
    a.extend(["-fps_mode", "passthrough", "-frames:v"].map(String::from));
    a.extend([count.to_string(), "-f".into(), "rawvideo".into(), "pipe:1".into()]);
    a
}

/// Arguments that extract one font attachment stream from an MKV into `out`.
pub fn font_args(input: &Path, index: u32, out: &Path) -> Vec<String> {
    vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-nostdin".into(),
        "-y".into(),
        format!("-dump_attachment:{index}"),
        out.to_string_lossy().into_owned(),
        "-i".into(),
        input.to_string_lossy().into_owned(),
        "-t".into(),
        "0".into(),
        "-f".into(),
        "null".into(),
        "-".into(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hdr_4k() -> Stream {
        Stream {
            index: 0,
            kind: "video".into(),
            codec: "hevc".into(),
            width: Some(3840),
            height: Some(2160),
            bit_depth: Some(10),
            hdr: Some("hdr10".into()),
            color_transfer: Some("smpte2084".into()),
            ..Default::default()
        }
    }

    fn encode(hardware: Hardware, tone_map: Option<ToneMap>, burn: Option<Burn>) -> Job {
        Job {
            input: PathBuf::from("/m/a b.mkv"),
            start: Some(13.013),
            length: None,
            maps: vec![Map::Video {
                index: 0,
                op: VideoOp::Encode(Box::new(VideoEncode {
                    codec: VideoCodec::H264,
                    hardware,
                    max_height: Some(1080),
                    bitrate: Some(8_000_000),
                    quality: None,
                    tone_map,
                    ten_bit: false,
                    keyframes_at: vec![13.013, 16.5],
                    burn,
                    slow: false,
                    inline_headers: false,
                    ..Default::default()
                })),
                source: Box::new(hdr_4k()),
            }],
            output: Output::Stream { offset: 10.0 },
        }
    }

    fn joined(job: &Job) -> String {
        args(job).join(" ")
    }

    #[test]
    fn software_transcode_of_hdr_tone_maps_scales_and_forces_keyframes() {
        let a = joined(&encode(Hardware::None, Some(ToneMap::Zscale), None));
        assert!(a.contains("-copyts -ss 13.013000 -i /m/a b.mkv"), "{a}");
        assert!(a.contains("-vf scale=w=-2:h=1080,zscale=t=linear"), "{a}");
        assert!(a.contains("-c:v libx264 -preset veryfast"), "{a}");
        assert!(a.contains("-x264opts subme=0:me_range=16:rc_lookahead=10:me=hex:open_gop=0"), "{a}");
        assert!(a.contains("-crf 23 -maxrate 8000000 -bufsize 16000000"), "{a}");
        assert!(a.contains("-force_key_frames 13.013,16.5 "), "{a}");
        assert!(a.contains("-color_trc bt709"), "{a}");
        assert!(a.ends_with("-output_ts_offset 10 -avoid_negative_ts disabled -f mp4 pipe:1"), "{a}");
    }

    #[test]
    fn what_no_chip_reads_is_read_by_the_processor_and_encoded_on_the_chip() {
        let anime = Stream { codec: "h264".into(), bit_depth: Some(10), height: Some(1080), ..Default::default() };
        for (depth, by_processor, read) in [(10, false, true), (8, false, false), (8, true, true)] {
            let mut job = encode(Hardware::Vaapi, None, None);
            if let Map::Video { op: VideoOp::Encode(e), source, .. } = &mut job.maps[0] {
                (e.codec, e.ten_bit, e.decode_on_processor) = (VideoCodec::Hevc, true, by_processor);
                **source = Stream { bit_depth: Some(depth), ..anime.clone() };
            }
            let a = joined(&job);
            assert_eq!(a.contains("-vf format=p010,hwupload -c:v hevc_vaapi -compression_level 7"), read, "{a}");
            assert_eq!(a.contains("-hwaccel vaapi"), !read, "{a}");
        }
    }

    #[test]
    fn each_hardware_path_keeps_frames_on_the_gpu() {
        let vt = joined(&encode(Hardware::VideoToolbox, Some(ToneMap::Hardware), None));
        assert!(!vt.contains("-colorspace"), "colour flags break frames on the GPU: {vt}");
        assert!(!vt.contains("-realtime"), "-realtime paces the encoder: {vt}");
        assert!(vt.contains("-hwaccel videotoolbox -hwaccel_output_format videotoolbox_vld"), "{vt}");
        assert!(vt.contains("scale_vt=w=-2:h=1080:color_matrix=bt709"), "{vt}");
        let qsv = joined(&encode(Hardware::Qsv, Some(ToneMap::Hardware), None));
        assert!(qsv.contains("-hwaccel qsv") && qsv.contains("vpp_qsv=format=nv12:w=-1:h=1080:tonemap=1"), "{qsv}");
        assert!(qsv.contains("-c:v h264_qsv") && qsv.contains("-forced_idr 1"), "{qsv}");
        let va = joined(&encode(Hardware::Vaapi, Some(ToneMap::Hardware), None));
        assert!(va.contains("-vf scale_vaapi=w=-2:h=1080:format=p010,tonemap_vaapi=format=nv12"), "{va}");
        // A chip that is too dark gets the picture brighter; H.264 keeps the driver's own speed.
        let mut lifted = encode(Hardware::Vaapi, Some(ToneMap::Hardware), None);
        if let Map::Video { op: VideoOp::Encode(e), .. } = &mut lifted.maps[0] {
            e.lift = Some(Lift { brightness: 12, contrast: 110, ..Lift::NONE });
        }
        let lifted = joined(&lifted);
        assert!(lifted.contains(":format=p010,procamp_vaapi=b=12:c=1.1,tonemap_vaapi=format=nv12"), "{lifted}");
        assert!(!lifted.contains("compression_level"), "{lifted}");
        // HLG: only the colours, in 8 bits after the scaling, or in 10 bits where there is time.
        let mut hlg = encode(Hardware::Vaapi, Some(ToneMap::Colours), None);
        for (ten_bit, wanted) in [
            (false, "-vf scale_vaapi=w=-2:h=1080:format=nv12:out_color_matrix=bt709,procamp_vaapi=b=-2:c=0.9:s=1.5 "),
            (
                true,
                "-vf scale_vaapi=w=-2:h=1080:format=p010,procamp_vaapi=b=-2:c=0.9:s=1.5,scale_vaapi=format=nv12:out_color_matrix=bt709 ",
            ),
        ] {
            if let Map::Video { op: VideoOp::Encode(e), .. } = &mut hlg.maps[0] {
                e.lift = Some(Lift { brightness: -2, contrast: 90, saturation: 150, ten_bit });
            }
            let hlg = joined(&hlg);
            assert!(hlg.contains(wanted) && hlg.contains("-hwaccel vaapi"), "{hlg}");
        }
        let nv = joined(&encode(Hardware::Nvenc, None, None));
        assert!(
            nv.contains("-hwaccel cuda") && nv.contains("scale_cuda=w=-2:h=1080") && nv.contains("-forced-idr 1"),
            "{nv}"
        );
    }

    #[test]
    fn tone_mapping_on_the_processor_decodes_on_the_gpu_where_the_hdr_data_survives() {
        let va = joined(&encode(Hardware::Vaapi, Some(ToneMap::Tonemapx), None));
        assert!(va.contains("-hwaccel vaapi"), "{va}");
        assert!(va.contains("-vf scale_vaapi=w=-2:h=1080:format=p010,hwdownload,format=p010le,tonemapx="), "{va}");
        assert!(va.contains("format=yuv420p,format=nv12,hwupload"), "{va}");
        let qsv = joined(&encode(Hardware::Qsv, Some(ToneMap::Tonemapx), None));
        assert!(!qsv.contains("-hwaccel qsv") && qsv.contains("-c:v h264_qsv"), "{qsv}");
        assert!(qsv.contains("-vf scale=w=-2:h=1080,tonemapx=") && qsv.contains("hwupload=extra"), "{qsv}");
        let nv = joined(&encode(Hardware::Nvenc, Some(ToneMap::Zscale), None));
        assert!(nv.contains("scale_cuda=w=-2:h=1080:format=p010le,hwdownload"), "{nv}");
    }

    #[test]
    fn a_burned_subtitle_filters_on_the_processor_and_uploads_for_the_encoder() {
        let image = joined(&encode(Hardware::Vaapi, None, Some(Burn::Image { index: 3 })));
        assert!(!image.contains("-hwaccel vaapi"), "{image}");
        assert!(
            image.contains(
                "[0:0]scale=w=-2:h=1080[base];[0:3][base]scale2ref[sub][base];[base][sub]overlay=eof_action=pass,format=nv12,hwupload[v]"
            ),
            "{image}"
        );
        let text = joined(&encode(Hardware::None, None, Some(Burn::Text { nth: 1 })));
        assert!(text.contains("subtitles=filename=/m/a b.mkv:si=1"), "{text}");

        // Windows drive letters, apostrophes, brackets, commas, and semicolons are two-level escaped.
        let escaped = quote_filter_path(Path::new(r"D:\Movies\Schindler's List [1993], Pt;1\film.mkv"));
        assert!(escaped.starts_with("\\'") && escaped.ends_with("\\'"), "{escaped}");
        assert!(escaped.contains("D\\:\\\\Movies"), "{escaped}");
    }

    #[test]
    fn a_file_job_keeps_fonts_and_converts_sound() {
        let job = Job {
            input: PathBuf::from("in.mkv"),
            start: None,
            length: None,
            maps: vec![
                Map::Video { index: 0, op: VideoOp::Copy, source: Box::new(hdr_4k()) },
                Map::Audio { index: 2, op: AudioOp::Copy, default: true },
                Map::Audio {
                    index: 1,
                    op: AudioOp::Encode { codec: "eac3".into(), channels: 6, bitrate: 1024 },
                    default: false,
                },
                Map::Subtitle { index: 3, mov_text: false },
                Map::Attachments,
            ],
            output: Output::File { path: PathBuf::from("out.mkv"), container: Container::Mkv },
        };
        let a = joined(&job);
        assert!(a.contains("-map 0:2 -disposition:a:0 default -c:a:0 copy -map 0:1 -disposition:a:1 0 -c:a:1 eac3 -ac:a:1 6 -b:a:1 1024k"), "{a}");
        assert!(a.contains("-map 0:t? -c:t copy -f matroska -y out.mkv"), "{a}");
        assert!(!a.contains("-copyts"), "{a}");
        assert!(a.contains("-map 0:0 -c:v copy -tag:v hvc1"), "{a}");
    }

    /// From the facts of the film to the command, the way a play and a download go: what the client is
    /// told of the picture must not reach the conversion.
    #[test]
    fn dolby_vision_5_keeps_its_name_all_the_way_to_the_command() {
        let mut film = hdr_4k();
        film.hdr = Some("dovi".into());
        (film.dovi_profile, film.dovi_compat) = (Some(5), Some(0));
        (film.color_space, film.color_transfer) = (Some("ipt-c2".into()), Some("smpte2084".into()));
        let facts = crate::facts::MediaFacts { duration: 60.0, streams: vec![film.clone()], ..Default::default() };
        let plan =
            crate::plan::decide(&facts, &crate::plan::devices::most_support(), &Default::default()).video.unwrap();
        assert!(plan.tone_map, "{plan:?}");
        for hardware in [Hardware::None, Hardware::VideoToolbox, Hardware::Vaapi, Hardware::Qsv, Hardware::Nvenc] {
            let op = VideoOp::Encode(Box::new(VideoEncode {
                codec: VideoCodec::H264,
                hardware,
                max_height: Some(720),
                bitrate: Some(4_000_000),
                quality: None,
                tone_map: Some(ToneMap::Tonemapx),
                ten_bit: false,
                keyframes_at: vec![0.0],
                burn: None,
                slow: false,
                inline_headers: false,
                ..Default::default()
            }));
            let source = Box::new(crate::plan::worked_on_as(&film, &plan, &op));
            let a = joined(&Job {
                input: PathBuf::from("film.mkv"),
                start: None,
                length: None,
                maps: vec![Map::Video { index: 0, op, source }],
                output: Output::Stream { offset: 10.0 },
            });
            assert!(a.contains("-vf setparams=color_primaries=bt2020:color_trc=smpte2084:colorspace=bt2020nc,scale=w=-2:h=720,format=yuv420p10le,tonemapx="), "{hardware:?}: {a}");
            assert!(!a.contains("-hwaccel "), "{hardware:?}: {a}");
        }
        // A copy still says only what the client can show.
        assert_eq!(crate::plan::worked_on_as(&film, &plan, &VideoOp::Copy).hdr, None);
    }

    #[test]
    fn dolby_vision_copy_to_mp4_populates_hvcc_and_profile_5_converts_via_cpu_decode() {
        let mut dovi5 = hdr_4k();
        dovi5.width = Some(1920);
        dovi5.height = Some(1080);
        dovi5.hdr = Some("dovi".into());
        dovi5.dovi_profile = Some(5);
        dovi5.dovi_compat = Some(0);
        dovi5.color_transfer = None;

        let copy_job = Job {
            input: PathBuf::from("ep04.mkv"),
            start: None,
            length: None,
            maps: vec![Map::Video { index: 0, op: VideoOp::Copy, source: Box::new(dovi5.clone()) }],
            output: Output::Stream { offset: 10.0 },
        };
        let copy_args = joined(&copy_job);
        assert!(
            copy_args.contains("-map 0:0 -c:v copy -bsf:v hevc_mp4toannexb -tag:v dvh1 -strict unofficial"),
            "{copy_args}"
        );
        // A level named too high is set lower in the headers too; one that fits is left alone.
        let copied = |codec: &str, level: i64| {
            let source = Stream {
                codec: codec.into(),
                level: Some(level),
                frame_rate: Some(24.0),
                hdr: None,
                dovi_profile: None,
                ..dovi5.clone()
            };
            let maps = vec![Map::Video { index: 0, op: VideoOp::Copy, source: Box::new(source) }];
            joined(&Job { maps, ..copy_job.clone() })
        };
        let hevc = "-c:v copy -bsf:v hevc_mp4toannexb,hevc_metadata=level=150 -tag:v hvc1";
        assert!(copied("hevc", 186).contains(hevc), "{}", copied("hevc", 186));
        assert!(copied("hevc", 120).contains("-bsf:v hevc_mp4toannexb -tag:v hvc1"));
        assert!(copied("h264", 52).contains("-c:v copy -bsf:v h264_metadata=level=51"));
        assert!(!copied("h264", 41).contains("-bsf"));

        let encode_job = Job {
            input: PathBuf::from("ep04.mkv"),
            start: None,
            length: None,
            maps: vec![Map::Video {
                index: 0,
                op: VideoOp::Encode(Box::new(VideoEncode {
                    codec: VideoCodec::H264,
                    hardware: Hardware::Vaapi,
                    max_height: Some(720),
                    bitrate: Some(4_000_000),
                    quality: None,
                    tone_map: Some(ToneMap::Tonemapx),
                    ten_bit: false,
                    keyframes_at: vec![0.0, 1.0],
                    burn: None,
                    slow: false,
                    inline_headers: false,
                    ..Default::default()
                })),
                source: Box::new(dovi5),
            }],
            output: Output::Stream { offset: 10.0 },
        };
        let enc_args = joined(&encode_job);
        assert!(
            !enc_args.contains("-hwaccel vaapi"),
            "DoVi 5 must decode on CPU to keep RPU and yuv420p10le: {enc_args}"
        );
        assert!(
            enc_args.contains("-vf setparams=color_primaries=bt2020:color_trc=smpte2084:colorspace=bt2020nc,scale=w=-2:h=720,format=yuv420p10le,tonemapx=tonemap=bt2390:desat=0:peak=100:t=bt709:m=bt709:p=bt709:format=yuv420p,format=nv12,hwupload"),
            "{enc_args}"
        );
        assert!(enc_args.contains("-c:v h264_vaapi"), "{enc_args}");
    }
}
