//! What the installed ffmpeg can do on this machine, found at start by asking it and by a short
//! real encode with each encoder: a hardware encoder that is listed may still fail (no driver,
//! no device in the container), and only a test shows it.

use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::command::{Hardware, Job, Lift, Map, Output, ToneMap, VideoCodec, VideoEncode, VideoOp};

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    /// The first line of `ffmpeg -version`; None when ffmpeg cannot be run.
    pub ffmpeg: Option<String>,
    pub ffprobe: bool,
    pub encoders: Vec<EncoderTest>,
    /// Filters that matter for streaming, and whether this build has them.
    pub filters: Vec<(String, bool)>,
    /// The hardware path chosen for converting video, or None for the processor.
    pub hardware: Option<String>,
    /// Frames per second of 1080p the chosen encoder makes (6 s test, start-up taken off).
    pub fps_1080: Option<f64>,
    /// Ways to turn HDR into SDR on the chosen hardware, best first, and whether the picture that
    /// came out was really SDR.
    #[serde(default)]
    pub tone_maps: Vec<ToneMapTest>,
    /// When the test ran, seconds since 1970.
    pub tested_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToneMapTest {
    /// hdr10, hdr10-plain (without light data, as many files are) or hlg.
    pub source: String,
    /// The hardware that decodes and encodes.
    pub hardware: String,
    /// How the colours are changed: on that hardware, or with a filter on the processor.
    pub method: ToneMap,
    /// How fast 4K becomes 1080p this way, 1 being as fast as it plays; None when the colours were
    /// wrong already, or when it did not end in time.
    pub speed: Option<f64>,
    /// What the picture gets first so that it is as bright as it should be (VA-API).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lift: Option<Lift>,
    /// How far grey steps are from the right curve, in values of 0 to 255: as the chip makes them, and
    /// with `lift`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brightness_off: Option<(f64, f64)>,
    /// The colours are right, and it is fast enough to watch.
    pub works: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EncoderTest {
    pub encoder: String,
    /// videotoolbox, qsv, vaapi, nvenc; None for software.
    pub hardware: Option<String>,
    pub works: bool,
    /// Frames per second of 720p in the test, when it worked.
    pub fps: Option<f64>,
    pub error: Option<String>,
}

impl Capabilities {
    pub fn has_filter(&self, name: &str) -> bool {
        self.filters.iter().any(|(f, has)| f == name && *has)
    }

    /// How HDR becomes SDR on the processor with this ffmpeg: the best filter it has.
    pub fn software_tone_map(&self) -> ToneMap {
        if self.has_filter("tonemapx") {
            ToneMap::Tonemapx
        } else if self.has_filter("zscale") {
            ToneMap::Zscale
        } else {
            ToneMap::Basic
        }
    }

    /// What an HDR10 picture gets first on a chip that makes it too dark; `light`: it has light data.
    pub(crate) fn lift(&self, hardware: Hardware, light: bool) -> Option<Lift> {
        let source = if light { "hdr10" } else { "hdr10-plain" };
        let of = |t: &&ToneMapTest| t.hardware == hardware.name() && t.method == ToneMap::Hardware && t.works;
        self.tone_maps.iter().filter(of).find(|t| t.source == source)?.lift
    }

    /// How the colours of HLG are made stronger on a chip that has no way of its own for it.
    pub(crate) fn colours(&self, hardware: Hardware) -> Option<Lift> {
        let of = |t: &&ToneMapTest| t.hardware == hardware.name() && t.method == ToneMap::Colours && t.works;
        self.tone_maps.iter().find(of)?.lift
    }

    pub fn encoder_works(&self, name: &str) -> bool {
        self.encoders.iter().any(|e| e.encoder == name && e.works)
    }

    /// Problems worth showing on the Health page: (level, message, what to do).
    pub fn health(&self) -> Vec<(&'static str, String, &'static str)> {
        let mut out = Vec::new();
        if self.ffmpeg.is_none() {
            out.push(("warning", "ffmpeg cannot be run, so nothing can be watched in AlphaReign unless the device plays the file as it is.".into(), "Install ffmpeg, put it beside the AlphaReign program, or set its folder under Settings, Streaming."));
            return out;
        }
        if !self.ffprobe {
            out.push((
                "warning",
                "ffprobe cannot be run, so AlphaReign cannot read what is in a video file.".into(),
                "Install ffprobe beside ffmpeg.",
            ));
        }
        if !self.encoder_works("libx264") && self.hardware.is_none() {
            out.push((
                "warning",
                "This ffmpeg cannot convert video to H.264, so files a device cannot play as they are will not play."
                    .into(),
                "Use an ffmpeg built with libx264, such as jellyfin-ffmpeg.",
            ));
        }
        if !self.has_filter("subtitles") {
            out.push(("info", "This ffmpeg has no libass, so styled subtitles cannot be burned into the picture for devices that cannot draw them.".into(), "Use an ffmpeg built with libass, such as jellyfin-ffmpeg."));
        }
        if !self.has_filter("zscale") && !self.has_filter("tonemapx") && self.hardware.is_none() {
            out.push(("info", "This ffmpeg cannot turn HDR into SDR well (no zscale), so HDR movies look pale on SDR screens when converted.".into(), "Use an ffmpeg built with zimg, such as jellyfin-ffmpeg."));
        }
        out
    }
}

/// An encoder to test: its name, the hardware it uses, arguments before the input and after it.
type Candidate = (&'static str, Option<&'static str>, Vec<String>, Vec<&'static str>);

/// Encoders to test, with the hardware they use and the arguments they need.
fn candidates() -> Vec<Candidate> {
    let vaapi = crate::command::vaapi_device();
    vec![
        ("libx264", None, vec![], vec!["-preset", "veryfast"]),
        ("libx265", None, vec![], vec!["-preset", "veryfast", "-x265-params", "log-level=error"]),
        ("h264_videotoolbox", Some("videotoolbox"), vec![], vec![]),
        ("hevc_videotoolbox", Some("videotoolbox"), vec![], vec![]),
        (
            "h264_qsv",
            Some("qsv"),
            vec!["-init_hw_device".into(), "qsv=hw".into(), "-filter_hw_device".into(), "hw".into()],
            vec!["-vf", "format=nv12,hwupload=extra_hw_frames=64"],
        ),
        (
            "hevc_qsv",
            Some("qsv"),
            vec!["-init_hw_device".into(), "qsv=hw".into(), "-filter_hw_device".into(), "hw".into()],
            vec!["-vf", "format=nv12,hwupload=extra_hw_frames=64"],
        ),
        ("h264_vaapi", Some("vaapi"), vec!["-vaapi_device".into(), vaapi.clone()], vec!["-vf", "format=nv12,hwupload"]),
        ("hevc_vaapi", Some("vaapi"), vec!["-vaapi_device".into(), vaapi], vec!["-vf", "format=nv12,hwupload"]),
        ("h264_nvenc", Some("nvenc"), vec![], vec![]),
        ("hevc_nvenc", Some("nvenc"), vec![], vec![]),
    ]
}

const FILTERS: &[&str] = &[
    "subtitles",
    "ass",
    "zscale",
    "tonemap",
    "tonemapx",
    "libplacebo",
    "scale_vt",
    "tonemap_opencl",
    "tonemap_vaapi",
    "vpp_qsv",
    "overlay",
];

async fn run(program: &Path, args: &[&str], limit: Duration) -> Result<(String, String), String> {
    let child = tokio::process::Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(limit, child).await {
        Err(_) => Err("took too long".into()),
        Ok(Err(e)) => Err(e.to_string()),
        Ok(Ok(out)) if out.status.success() => {
            Ok((String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned()))
        }
        Ok(Ok(out)) => {
            let err = String::from_utf8_lossy(&out.stderr);
            Err(err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("failed").trim().to_string())
        }
    }
}

/// Ask ffmpeg what it has and test each encoder. `wanted` is the setting streaming.hardware:
/// auto, none, or a hardware name. `work` is a folder for the small test films.
pub async fn detect(ffmpeg: &Path, ffprobe: &Path, wanted: &str, work: &Path) -> Capabilities {
    let mut caps = Capabilities { tested_at: crate::facts::now(), ..Default::default() };
    let Ok((version, _)) = run(ffmpeg, &["-hide_banner", "-version"], Duration::from_secs(10)).await else {
        return caps;
    };
    caps.ffmpeg = version.lines().next().map(str::to_string);
    caps.ffprobe = run(ffprobe, &["-hide_banner", "-version"], Duration::from_secs(10)).await.is_ok();
    let listed =
        run(ffmpeg, &["-hide_banner", "-encoders"], Duration::from_secs(10)).await.map(|o| o.0).unwrap_or_default();
    let filters =
        run(ffmpeg, &["-hide_banner", "-filters"], Duration::from_secs(10)).await.map(|o| o.0).unwrap_or_default();
    let names: Vec<&str> = filters.lines().filter_map(|l| l.split_whitespace().nth(1)).collect();
    caps.filters = FILTERS.iter().map(|f| (f.to_string(), names.contains(f))).collect();
    for (encoder, hardware, before, after) in candidates() {
        if !listed.lines().any(|l| l.split_whitespace().nth(1) == Some(encoder)) {
            continue;
        }
        if wanted == "none" && hardware.is_some() {
            continue;
        }
        let frames = 60;
        let mut args: Vec<&str> = vec!["-hide_banner", "-loglevel", "error", "-nostdin"];
        args.extend(before.iter().map(String::as_str));
        let size = format!("testsrc2=size=1280x720:rate=30:duration={}", frames / 30);
        args.extend(["-f", "lavfi", "-i", &size]);
        args.extend(&after);
        args.extend(["-c:v", encoder, "-b:v", "4M", "-f", "null", "-"]);
        let started = Instant::now();
        let result = run(ffmpeg, &args, Duration::from_secs(30)).await;
        let took = started.elapsed().as_secs_f64();
        caps.encoders.push(EncoderTest {
            encoder: encoder.to_string(),
            hardware: hardware.map(str::to_string),
            works: result.is_ok(),
            fps: result.is_ok().then(|| frames as f64 / took.max(0.001)),
            error: result.err(),
        });
    }
    caps.hardware = caps
        .encoders
        .iter()
        .filter(|e| e.works && e.encoder.starts_with("h264_"))
        .filter_map(|e| e.hardware.clone())
        .find(|h| wanted == "auto" || wanted == h);
    caps.tone_maps = tone_maps(ffmpeg, &caps, work).await;
    caps.fps_1080 = throughput(ffmpeg, caps.hardware.as_deref()).await;
    caps
}

/// Three half-second films, HDR10 with and without light data and HLG: the left half grey, the right
/// half red. And three seconds of one colour in 4K, for the speed.
const HDR10_CLIP: &[u8] = include_bytes!("../assets/hdr10.mp4");
const PLAIN_CLIP: &[u8] = include_bytes!("../assets/hdr10-plain.mp4");
const HLG_CLIP: &[u8] = include_bytes!("../assets/hlg.mp4");
/// Sixteen grey steps, evenly spread over HDR10 from black to 950 nits.
const STEPS_CLIP: &[u8] = include_bytes!("../assets/hdr10-steps.mp4");
/// The same film without light data.
const STEPS_PLAIN_CLIP: &[u8] = include_bytes!("../assets/hdr10-steps-plain.mp4");
/// How bright each step is, in 8-bit video values.
type Steps = [f64; 16];
/// The same steps in SDR as BT.2390 makes them for a screen of 100 nits (what `tonemapx` gives for the
/// clip), in 8-bit video values.
const STEPS_RIGHT: Steps =
    [16.0, 23.0, 31.0, 40.0, 51.0, 63.0, 78.0, 96.0, 118.0, 142.0, 166.0, 188.0, 207.0, 222.0, 232.0, 235.0];
/// Closer than this on average, a picture needs no lift.
const CLOSE_ENOUGH: f64 = 4.0;
/// So many lifts are tried.
const LIFTS: usize = 14;
/// HLG: sixteen grey steps above, grey and seven colours below.
const COLOURS_CLIP: &[u8] = include_bytes!("../assets/hlg-colours.mp4");
/// What `tonemapx` makes of that film, in 8-bit video values: right on an ordinary screen.
const COLOURS_RIGHT: Colours = Colours {
    grey: [17.0, 28.0, 39.0, 56.0, 68.0, 79.0, 84.0, 96.0, 107.0, 118.0, 135.0, 152.0, 169.0, 186.0, 197.0, 214.0],
    u: [128.0, 120.0, 120.0, 102.0, 118.0, 147.0, 176.0, 152.0],
    v: [128.0, 144.0, 188.0, 158.0, 78.0, 77.0, 107.0, 157.0],
};
/// Near enough to be used: the grey steps within 12, and each of the two colour values within 10, on
/// average. Passed on unchanged, HLG is 13 to 17 off in both; the chip of the reference NAS comes to 5
/// and 7.5.
const NEAR: (f64, f64) = (12.0, 10.0);
/// So many strengths are tried.
const STRENGTHS: usize = 8;
const SPEED_CLIP: &[u8] = include_bytes!("../assets/hdr10-4k.mp4");
/// How long the 4K film plays.
const SPEED_SECONDS: f64 = 3.0;
/// The least speed of a way that is used: a real film is harder to decode than one colour.
const FAST_ENOUGH: f64 = 1.5;
const CLIP_SIZE: (usize, usize) = (640, 360);
/// The test makes it smaller too, as a real conversion does.
const MADE_SIZE: (usize, usize) = (320, 180);

/// Try each way to turn HDR into SDR on the chosen hardware with a real conversion, and look at
/// the picture. A filter that says nothing may still have passed the picture on unchanged: Quick
/// Sync does that on older chips.
async fn tone_maps(ffmpeg: &Path, caps: &Capabilities, work: &Path) -> Vec<ToneMapTest> {
    let Some(chosen) = caps.hardware.as_deref().map(Hardware::from_name) else { return Vec::new() };
    let soft = caps.software_tone_map();
    let mut ways = vec![(chosen, ToneMap::Hardware)];
    if chosen == Hardware::Qsv && caps.encoder_works("h264_vaapi") {
        // The same chip by its other door.
        ways.push((Hardware::Vaapi, ToneMap::Hardware));
        ways.push((Hardware::Vaapi, soft));
    }
    ways.push((chosen, soft));
    let mut out = Vec::new();
    let dir = work.join("tone-map-test");
    if let Err(e) = tokio::fs::create_dir_all(&dir).await {
        tracing::warn!(error = %e, folder = %dir.display(), "streaming: the HDR test could not write its movies");
        return out;
    }
    let mut speeds: Vec<((Hardware, ToneMap), Option<f64>)> = Vec::new();
    for (source, clip) in [("hdr10", HDR10_CLIP), ("hdr10-plain", PLAIN_CLIP), ("hlg", HLG_CLIP)] {
        let file = dir.join(format!("{source}.mp4"));
        if tokio::fs::write(&file, clip).await.is_err() {
            break;
        }
        for (hardware, method) in &ways {
            let mut result = try_tone_map(ffmpeg, &file, source, *hardware, *method).await;
            let mut speed = None;
            if result.is_ok() {
                let way = (*hardware, *method);
                speed = match speeds.iter().find(|(w, _)| *w == way) {
                    Some((_, known)) => *known,
                    None => {
                        let measured = tone_map_speed(ffmpeg, &dir, *hardware, *method).await;
                        speeds.push((way, measured));
                        measured
                    }
                };
                if speed.is_none_or(|s| s < FAST_ENOUGH) {
                    result = Err(match speed {
                        Some(s) => format!("too slow: 4K at {s:.1} times its own speed, {FAST_ENOUGH} needed"),
                        None => "too slow: the speed test did not end in time".into(),
                    });
                }
            }
            out.push(ToneMapTest {
                source: source.into(),
                hardware: hardware.name().into(),
                method: *method,
                speed,
                lift: None,
                brightness_off: None,
                works: result.is_ok(),
                error: result.err(),
            });
        }
    }
    // How bright each chip's way is. Intel's is dark: there, what makes it right is chosen. A film without
    // light data is measured by itself, as the chip has to guess then how bright it is.
    let mut chosen: Vec<(Hardware, Option<Lift>, f64)> = Vec::new();
    for (source, clip) in [("hdr10", STEPS_CLIP), ("hdr10-plain", STEPS_PLAIN_CLIP)] {
        let steps = dir.join(format!("steps-{source}.mp4"));
        if tokio::fs::write(&steps, clip).await.is_err() {
            break;
        }
        for test in out.iter_mut().filter(|t| t.works && t.source == source && t.method == ToneMap::Hardware) {
            let hardware = Hardware::from_name(&test.hardware);
            let steps = &steps;
            let measure = |lift| async move { grey_steps(ffmpeg, steps, hardware, lift).await };
            let known = chosen.iter().find(|c| c.0 == hardware).copied();
            let Some((mut lift, mut off)) =
                right_brightness(measure, hardware == Hardware::Vaapi, known.map(|k| (k.1, k.2))).await
            else {
                continue;
            };
            let mut speed = test.speed;
            if lift.is_some() && !known.is_some_and(|k| k.1.is_some()) {
                // It is one more pass for the chip.
                let lifted = tone_map_speed_with(ffmpeg, &dir, hardware, ToneMap::Hardware, lift).await;
                if lifted.is_some_and(|s| s >= FAST_ENOUGH) {
                    speed = lifted;
                } else {
                    (lift, off) = (None, (off.0, off.0));
                }
            }
            chosen.push((hardware, lift, off.1));
            (test.lift, test.brightness_off, test.speed) = (lift, Some(off), speed);
        }
    }
    // HLG where nothing else works: its colours made stronger on the chip.
    let through_va = chosen_or_beside(caps);
    if through_va && !out.iter().any(|t| t.works && t.source == "hlg") {
        out.push(stronger_colours(ffmpeg, &dir).await);
    }
    let _ = tokio::fs::remove_dir_all(&dir).await;
    out
}

/// Whether this machine converts through VA-API, or could.
fn chosen_or_beside(caps: &Capabilities) -> bool {
    matches!(caps.hardware.as_deref(), Some("vaapi" | "qsv")) && caps.encoder_works("h264_vaapi")
}

/// HLG with stronger colours through VA-API: how strong is right on this chip, whether that is near
/// enough, and whether it is fast enough.
async fn stronger_colours(ffmpeg: &Path, dir: &Path) -> ToneMapTest {
    let film = dir.join("hlg-colours.mp4");
    let mut test = ToneMapTest {
        source: "hlg".into(),
        hardware: Hardware::Vaapi.name().into(),
        method: ToneMap::Colours,
        speed: None,
        lift: None,
        brightness_off: None,
        works: false,
        error: None,
    };
    if let Err(e) = tokio::fs::write(&film, COLOURS_CLIP).await {
        test.error = Some(e.to_string());
        return test;
    }
    let film = &film;
    let measure = |lift| async move {
        let limit = Duration::from_secs(15);
        let made = convert(ffmpeg, film, CLIP_SIZE, "hlg", Hardware::Vaapi, ToneMap::Colours, Some(lift), limit);
        colours_of(&first_picture(ffmpeg, &made.await?).await?).ok_or_else(|| "no picture came out".to_string())
    };
    let (lift, before, after) = match right_colours(measure).await {
        Ok(found) => found,
        Err(e) => {
            test.error = Some(e);
            return test;
        }
    };
    test.lift = Some(lift);
    test.brightness_off = Some((before.0, after.0));
    if after.0 > NEAR.0 || after.1 > NEAR.1 {
        test.error =
            Some(format!("the picture is too far from the right one (grey {:.0}, colours {:.0})", after.0, after.1));
        return test;
    }
    let speed = |lift| tone_map_speed_with(ffmpeg, dir, Hardware::Vaapi, ToneMap::Colours, Some(lift));
    test.speed = speed(lift).await;
    match test.speed {
        Some(s) if s >= FAST_ENOUGH => test.works = true,
        Some(s) => test.error = Some(format!("too slow: 4K at {s:.1} times its own speed, {FAST_ENOUGH} needed")),
        None => test.error = Some("too slow: the speed test did not end in time".into()),
    }
    // Colours made stronger in 8 bits go up by two where they went up by one. In 10 bits they do not,
    // which takes a small chip nearly twice as long.
    if test.speed.is_some_and(|s| s >= FAST_ENOUGH) {
        let finer = Lift { ten_bit: true, ..lift };
        if let Some(s) = speed(finer).await.filter(|s| *s >= FAST_ENOUGH) {
            (test.lift, test.speed) = (Some(finer), Some(s));
        }
    }
    test
}

/// What the film with the colours became.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Colours {
    grey: Steps,
    u: [f64; 8],
    v: [f64; 8],
}

/// How far a picture is from the right one: the grey steps, and the worse of the two colour values.
fn off_the_colours(made: &Colours) -> (f64, f64) {
    let far = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| (a - b).abs()).sum::<f64>() / a.len() as f64;
    let grey = far(&made.grey, &COLOURS_RIGHT.grey) + (made.grey[0] - 18.0).max(0.0) * 2.0;
    (grey, far(&made.u, &COLOURS_RIGHT.u).max(far(&made.v, &COLOURS_RIGHT.v)))
}

/// How far off a picture was: the grey steps, the colours.
type Off = (f64, f64);

/// The strength that brings the picture nearest to the right one, and how far off it is without and with
/// it. What each strength would make is reckoned from the chip's own picture, corrected by what the
/// reckoning missed so far, and the most promising one is tried.
async fn right_colours<F, R>(measure: F) -> Result<(Lift, Off, Off), String>
where
    F: Fn(Lift) -> R,
    R: Future<Output = Result<Colours, String>>,
{
    let score = |off: Off| off.0 / NEAR.0 + off.1 / NEAR.1;
    let own = measure(Lift::NONE).await?;
    let before = off_the_colours(&own);
    let mut best = (Lift::NONE, before);
    let reckon = |lift: &Lift| {
        let (contrast, strength) = (f64::from(lift.contrast) / 100.0, f64::from(lift.saturation) / 100.0);
        let grey = |v: f64| ((v - 16.0) * contrast + 16.0 + f64::from(lift.brightness)).clamp(16.0, 235.0);
        let colour = |v: f64| ((v - 128.0) * contrast * strength + 128.0).clamp(16.0, 240.0);
        Colours { grey: own.grey.map(grey), u: own.u.map(colour), v: own.v.map(colour) }
    };
    let mut left: Vec<Lift> = Vec::new();
    for brightness in (-10..=10).step_by(2) {
        for contrast in (75..=120).step_by(5) {
            let of = |saturation| Lift { brightness, contrast, saturation, ten_bit: false };
            left.extend((100..=200).step_by(10).map(of).filter(|l| *l != Lift::NONE));
        }
    }
    let mut missed = Colours { grey: [0.0; 16], u: [0.0; 8], v: [0.0; 8] };
    for tried in 1..=STRENGTHS {
        let promise = |lift: &Lift| {
            let mut made = reckon(lift);
            made.grey.iter_mut().zip(missed.grey).for_each(|(m, by)| *m += by);
            made.u.iter_mut().zip(missed.u).for_each(|(m, by)| *m += by);
            made.v.iter_mut().zip(missed.v).for_each(|(m, by)| *m += by);
            score(off_the_colours(&made))
        };
        let Some(next) = (0..left.len()).min_by(|a, b| promise(&left[*a]).total_cmp(&promise(&left[*b]))) else {
            break;
        };
        let lift = left.swap_remove(next);
        let Ok(made) = measure(lift).await else { continue };
        let off = off_the_colours(&made);
        if score(off) < score(best.1) {
            best = (lift, off);
        }
        // The mean of what was missed in all tries.
        let (reckoned, n) = (reckon(&lift), tried as f64);
        let mean = |by: &mut f64, made: f64, reckoned: f64| *by += (made - reckoned - *by) / n;
        (0..16).for_each(|i| mean(&mut missed.grey[i], made.grey[i], reckoned.grey[i]));
        (0..8).for_each(|i| mean(&mut missed.u[i], made.u[i], reckoned.u[i]));
        (0..8).for_each(|i| mean(&mut missed.v[i], made.v[i], reckoned.v[i]));
    }
    Ok((best.0, before, best.1))
}

/// The grey steps in the upper half of a picture and the colours in its lower half.
fn colours_of(picture: &[u8]) -> Option<Colours> {
    let (w, h) = MADE_SIZE;
    if picture.len() < w * h * 3 / 2 {
        return None;
    }
    // The mean of the middle of a field.
    let mean = |start: usize, line: usize, (x, wide): (usize, usize), (y, high): (usize, usize)| {
        let row = |y: usize| &picture[start + y * line + x + wide / 4..][..wide / 2];
        let sum: usize = (y + high / 4..y + high * 3 / 4).flat_map(row).map(|v| *v as usize).sum();
        sum as f64 / ((high * 3 / 4 - high / 4) * (wide / 2)) as f64
    };
    let plane = |start: usize| std::array::from_fn(|n| mean(start, w / 2, (n * w / 16, w / 16), (h / 4, h / 4)));
    Some(Colours {
        grey: std::array::from_fn(|n| mean(0, w, (n * w / 16, w / 16), (0, h / 2))),
        u: plane(w * h),
        v: plane(w * h * 5 / 4),
    })
}

/// The lift that brings the grey steps closest to the right curve, and how far they are off without
/// and with it. None when the first measurement fails. `can_lift`: whether the hardware has a way.
/// `known`: the lift found for other films on that hardware and how far off it was, which is taken when it
/// does as well here.
async fn right_brightness<F, R>(
    measure: F,
    can_lift: bool,
    known: Option<(Option<Lift>, f64)>,
) -> Option<(Option<Lift>, (f64, f64))>
where
    F: Fn(Option<Lift>) -> R,
    R: Future<Output = Option<Steps>>,
{
    let own = measure(None).await?;
    let before = off_the_curve(&own);
    if !can_lift || before <= CLOSE_ENOUGH {
        return Some((None, (before, before)));
    }
    let mut best = (None, before);
    if let Some((Some(lift), there)) = known
        && let Some(made) = measure(Some(lift)).await
    {
        let off = off_the_curve(&made);
        if off <= there.max(CLOSE_ENOUGH) + 1.0 {
            return Some((Some(lift), (before, off)));
        }
        if off < before {
            best = (Some(lift), off);
        }
    }
    // What every lift would make is reckoned from the chip's own curve, along which a lift moves the
    // picture. That is right to a few values only, and a chip is not smooth: a search that goes on only
    // where it gets better stops at the first bump. So the most promising lift is tried, what the
    // reckoning missed there corrects it for the lifts around, and so on. Every try is a conversion of
    // its own, so their number is limited.
    let mut left: Vec<Lift> = (0..=30)
        .step_by(2)
        .flat_map(|brightness| (80..=130).step_by(5).map(move |contrast| Lift { brightness, contrast, ..Lift::NONE }))
        .filter(|l| (l.brightness, l.contrast) != (0, 100))
        .collect();
    let mut missed: Vec<(Lift, Steps)> = Vec::new();
    for _ in 0..LIFTS {
        let promise = |lift: &Lift| {
            let (mut steps, mut weights, mut nearest) = (moved_along(&own, *lift), 0.3, 0.0_f64);
            let mut correction = [0.0; 16];
            for (at, by) in &missed {
                let brighter = f64::from(at.brightness - lift.brightness) / 4.0;
                let steeper = (f64::from(at.contrast) - f64::from(lift.contrast)) / 6.0;
                let near = (-(brighter * brighter + steeper * steeper)).exp();
                weights += near;
                nearest = nearest.max(near);
                correction.iter_mut().zip(by).for_each(|(c, by)| *c += near * by);
            }
            steps.iter_mut().zip(correction).for_each(|(s, c)| *s += c / weights);
            // Far from every try it may be better than reckoned.
            off_the_curve(&steps) - (1.0 - nearest)
        };
        let Some(next) = (0..left.len()).min_by(|a, b| promise(&left[*a]).total_cmp(&promise(&left[*b]))) else {
            break;
        };
        let lift = left.swap_remove(next);
        let Some(made) = measure(Some(lift)).await else { continue };
        let off = off_the_curve(&made);
        if off < best.1 {
            best = (Some(lift), off);
        }
        let reckoned = moved_along(&own, lift);
        missed.push((lift, std::array::from_fn(|n| made[n] - reckoned[n])));
    }
    Some((best.0, (before, best.1)))
}

/// What a lift makes of the steps, reckoned from what the chip makes of them without one: contrast and
/// brightness change a step into one further up, 9.5 of brightness being one step.
fn moved_along(own: &Steps, lift: Lift) -> Steps {
    std::array::from_fn(|n| {
        let at = (n as f64 * f64::from(lift.contrast) / 100.0 + f64::from(lift.brightness) / 9.5).min(15.0);
        let (low, part) = (at as usize, at.fract());
        own[low] * (1.0 - part) + own[(low + 1).min(15)] * part
    })
}

async fn grey_steps(ffmpeg: &Path, steps: &Path, hardware: Hardware, lift: Option<Lift>) -> Option<Steps> {
    let limit = Duration::from_secs(15);
    let made = convert(ffmpeg, steps, CLIP_SIZE, "hdr10", hardware, ToneMap::Hardware, lift, limit).await.ok()?;
    steps_of(&first_picture(ffmpeg, &made).await.ok()?)
}

/// How bright each of the grey steps of a picture is.
fn steps_of(picture: &[u8]) -> Option<Steps> {
    let (w, h) = MADE_SIZE;
    if picture.len() < w * h {
        return None;
    }
    let wide = w / STEPS_RIGHT.len();
    Some(std::array::from_fn(|n| {
        let row = |y: usize| &picture[y * w + n * wide + wide / 4..][..wide / 2];
        let sum: usize = (h / 2 - 8..h / 2 + 8).flat_map(row).map(|v| *v as usize).sum();
        sum as f64 / (16 * (wide / 2)) as f64
    }))
}

/// How far grey steps are from the right ones, on average. A black that is not black counts more: it
/// shows as grey bars above and below every wide film.
fn off_the_curve(steps: &Steps) -> f64 {
    let off: f64 = steps.iter().zip(STEPS_RIGHT).map(|(got, right)| (got - right).abs()).sum();
    off / STEPS_RIGHT.len() as f64 + (steps[0] - STEPS_RIGHT[0]).max(0.0) * 2.0
}

/// How fast a way makes 1080p from 4K, its start left out. None when it takes longer than would be
/// of any use.
async fn tone_map_speed(ffmpeg: &Path, dir: &Path, hardware: Hardware, method: ToneMap) -> Option<f64> {
    tone_map_speed_with(ffmpeg, dir, hardware, method, None).await
}

async fn tone_map_speed_with(
    ffmpeg: &Path,
    dir: &Path,
    hardware: Hardware,
    method: ToneMap,
    lift: Option<Lift>,
) -> Option<f64> {
    let (small, large) = (dir.join("speed-start.mp4"), dir.join("speed.mp4"));
    tokio::fs::write(&small, HDR10_CLIP).await.ok()?;
    tokio::fs::write(&large, SPEED_CLIP).await.ok()?;
    let started = Instant::now();
    convert(ffmpeg, &small, CLIP_SIZE, "hdr10", hardware, method, lift, Duration::from_secs(30)).await.ok()?;
    let start_up = started.elapsed().as_secs_f64();
    let started = Instant::now();
    convert(ffmpeg, &large, (3840, 2160), "hdr10", hardware, method, lift, Duration::from_secs(12)).await.ok()?;
    Some(SPEED_SECONDS / (started.elapsed().as_secs_f64() - start_up).max(0.05))
}

async fn try_tone_map(
    ffmpeg: &Path,
    file: &Path,
    source: &str,
    hardware: Hardware,
    method: ToneMap,
) -> Result<(), String> {
    let made = convert(ffmpeg, file, CLIP_SIZE, source, hardware, method, None, Duration::from_secs(30)).await?;
    is_sdr(source, &first_picture(ffmpeg, &made).await?)
}

/// The first picture of a film as plain values.
async fn first_picture(ffmpeg: &Path, film: &Path) -> Result<Vec<u8>, String> {
    let read = tokio::process::Command::new(ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-i"])
        .arg(film)
        .args(["-frames:v", "1", "-pix_fmt", "yuv420p", "-f", "rawvideo", "-"])
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let read = tokio::time::timeout(Duration::from_secs(15), read).await.map_err(|_| "took too long".to_string())?;
    Ok(read.map_err(|e| e.to_string())?.stdout)
}

/// Convert a test film as a stream would be: decoded, made smaller, tone mapped and encoded.
#[allow(clippy::too_many_arguments)]
async fn convert(
    ffmpeg: &Path,
    file: &Path,
    size: (usize, usize),
    source: &str,
    hardware: Hardware,
    method: ToneMap,
    lift: Option<Lift>,
    limit: Duration,
) -> Result<std::path::PathBuf, String> {
    let stream = crate::facts::Stream {
        kind: "video".into(),
        codec: "hevc".into(),
        width: Some(size.0 as u32),
        height: Some(size.1 as u32),
        bit_depth: Some(10),
        hdr: Some(source.trim_end_matches("-plain").into()),
        ..Default::default()
    };
    let encode = VideoEncode {
        codec: VideoCodec::H264,
        hardware,
        max_height: Some(size.1 as u32 / 2),
        bitrate: Some(2_000_000),
        quality: None,
        tone_map: Some(method),
        lift,
        ten_bit: false,
        keyframes_at: Vec::new(),
        burn: None,
        slow: false,
        inline_headers: false,
        ..Default::default()
    };
    let made = file.with_extension(format!("{}.sdr.mp4", hardware.name()));
    let job = Job {
        input: file.to_path_buf(),
        start: None,
        length: None,
        maps: vec![Map::Video { index: 0, op: VideoOp::Encode(Box::new(encode)), source: Box::new(stream) }],
        output: Output::File { path: made.clone(), container: crate::command::Container::Mp4 },
    };
    let args = crate::command::args(&job);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    run(ffmpeg, &args, limit).await?;
    Ok(made)
}

/// Whether the test picture was turned into SDR. The red half says it: its red difference is 160
/// in both files as they are, and BT.709's smaller colour space and the tone curve push it to
/// about 237 from HDR10 and 171 to 184 from HLG. The grey half must stay grey.
fn is_sdr(source: &str, picture: &[u8]) -> Result<(), String> {
    let (w, h) = MADE_SIZE;
    if picture.len() < w * h * 3 / 2 {
        return Err("no picture came out".into());
    }
    let chroma = |plane: usize, x: usize| {
        let start = w * h + plane * (w / 2) * (h / 2);
        let mut sum = 0usize;
        for y in h / 4 - 8..h / 4 + 8 {
            sum += picture[start + y * (w / 2) + x - 8..][..16].iter().map(|v| *v as usize).sum::<usize>();
        }
        sum / 256
    };
    let grey = [chroma(0, w / 8), chroma(1, w / 8)];
    let red = chroma(1, w * 3 / 8);
    let wanted = if source == "hlg" { 166 } else { 200 };
    if grey.iter().any(|v| !(122..=134).contains(v)) {
        return Err(format!("grey did not stay grey ({}, {})", grey[0], grey[1]));
    }
    if red < wanted {
        return Err(format!("the colours were not changed (red {red}, {wanted} or more expected)"));
    }
    Ok(())
}

/// Frames per second of 1080p from the chosen path (hardware, else libx264 veryfast): one short
/// run for the start-up time, one of 180 frames; the difference is the work.
async fn throughput(ffmpeg: &Path, hardware: Option<&str>) -> Option<f64> {
    let encoder = match hardware {
        Some(hw) => format!("h264_{hw}"),
        None => "libx264".into(),
    };
    let (_, _, before, after) = candidates().into_iter().find(|(e, ..)| *e == encoder)?;
    let timed = |frames: u32| {
        let mut args: Vec<String> = ["-hide_banner", "-loglevel", "error", "-nostdin"].map(String::from).to_vec();
        args.extend(before.iter().cloned());
        // For a hardware encoder six frames are drawn once and looped from memory: drawing every
        // frame on a small processor (a Celeron) was slower than its encoder, and a real conversion
        // on that path decodes and scales on the GPU too. The processor test keeps the drawn
        // source its budget was measured with.
        let source = if hardware.is_some() {
            "testsrc2=size=1920x1080:rate=30:duration=0.2,format=nv12,loop=loop=-1:size=6:start=0"
        } else {
            "testsrc2=size=1920x1080:rate=30"
        };
        args.extend(["-f".into(), "lavfi".into(), "-i".into(), source.into()]);
        args.extend(["-frames:v".into(), frames.to_string()]);
        args.extend(after.iter().map(|s| s.to_string()));
        args.extend([
            "-c:v".into(),
            encoder.clone(),
            "-b:v".into(),
            "8M".into(),
            "-f".into(),
            "null".into(),
            "-".into(),
        ]);
        async move {
            let started = Instant::now();
            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
            run(ffmpeg, &refs, Duration::from_secs(60)).await.ok()?;
            Some(started.elapsed().as_secs_f64())
        }
    };
    // A hardware encoder: 600 frames, twice, the faster kept. 180 frames took 1.4 s on a Celeron
    // with Quick Sync, so the start-up subtracted and anything else running moved the result by a
    // quarter (budget 2 or 3 from one start to the next). The processor test keeps its 180 frames,
    // which the software budget was measured with.
    let (frames, runs) = if hardware.is_some() { (600, 2) } else { (180, 1) };
    let start_up = timed(1).await?;
    let mut best: Option<f64> = None;
    for _ in 0..runs {
        let Some(full) = timed(frames + 1).await else { continue };
        let fps = f64::from(frames) / (full - start_up).max(0.01);
        best = Some(best.map_or(fps, |b| b.max(fps)));
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(red: u8) -> Vec<u8> {
        let (w, h) = MADE_SIZE;
        let mut p = vec![128u8; w * h * 3 / 2];
        let v = w * h * 5 / 4;
        for y in 0..h / 2 {
            p[v + y * w / 2 + w / 4..v + (y + 1) * w / 2].fill(red);
        }
        p
    }

    /// A chip as dark as the reference NAS's: it makes the right curve from a picture whose values are
    /// a tenth of the range too low.
    fn dark_chip(lift: Option<Lift>) -> Vec<u8> {
        let (w, h) = MADE_SIZE;
        let lift = lift.unwrap_or(Lift::NONE);
        let step = |n: usize| {
            let value = n as f64 * 0.05 * f64::from(lift.contrast) / 100.0 + f64::from(lift.brightness) / 219.0;
            // Dark parts lose more, as measured; black stays black.
            let at = (value - 0.08 * (value * 6.0).min(1.0)).max(0.0) / 0.05;
            let (low, part) = ((at as usize).min(15), at.fract());
            (STEPS_RIGHT[low] * (1.0 - part) + STEPS_RIGHT[(low + 1).min(15)] * part) as u8
        };
        (0..w * h).map(|i| step(i % w / (w / 16))).collect()
    }

    #[tokio::test]
    async fn a_dark_chip_gets_the_lift_that_makes_it_right_and_black_stays_black() {
        let measured = |lift| async move { steps_of(&dark_chip(lift)) };
        let (lift, (before, after)) = right_brightness(measured, true, None).await.unwrap();
        assert!(before > 12.0 && after < before / 2.0, "{before:.1} became {after:.1} with {lift:?}");
        assert!(dark_chip(lift)[0] <= 18, "black became {}", dark_chip(lift)[0]);
        // One that is right already gets none.
        let right: Vec<u8> = (0..320 * 180).map(|i| STEPS_RIGHT[i % 320 / 20] as u8).collect();
        let measured = |_| std::future::ready(steps_of(&right));
        assert_eq!(right_brightness(measured, true, None).await, Some((None, (0.0, 0.0))));
        assert_eq!(steps_of(&[]), None);
    }

    /// What the reference NAS's chip (a Celeron J4125) made of the steps with these lifts, measured on
    /// 2026-12-28; the same for films of 1000 and 4000 nits.
    #[rustfmt::skip]
    const MEASURED: [(i32, u32, [u8; 16]); 35] = [
        (18, 85, [16, 18, 22, 30, 39, 49, 61, 74, 90, 108, 128, 152, 179, 208, 214, 221]),
        (20, 85, [16, 19, 25, 32, 41, 52, 63, 77, 93, 112, 133, 157, 185, 208, 214, 225]),
        (22, 85, [16, 19, 26, 34, 43, 54, 66, 80, 97, 116, 138, 163, 192, 209, 216, 226]),
        (24, 85, [16, 20, 27, 36, 46, 57, 69, 84, 101, 121, 143, 168, 200, 210, 219, 229]),
        (26, 85, [18, 21, 29, 38, 48, 59, 72, 87, 105, 125, 149, 174, 207, 213, 220, 231]),
        (18, 90, [16, 18, 24, 32, 41, 52, 65, 80, 97, 117, 141, 168, 201, 211, 220, 231]),
        (20, 90, [16, 19, 26, 34, 44, 55, 68, 83, 101, 122, 146, 173, 207, 213, 221, 232]),
        (22, 90, [16, 19, 26, 36, 46, 57, 71, 87, 105, 126, 152, 180, 208, 215, 225, 233]),
        (24, 90, [16, 20, 28, 38, 48, 60, 74, 90, 109, 131, 157, 186, 208, 216, 226, 234]),
        (26, 90, [18, 22, 30, 40, 50, 63, 77, 94, 113, 136, 163, 194, 210, 217, 228, 234]),
        (18, 95, [16, 19, 25, 34, 44, 56, 70, 87, 107, 130, 157, 189, 209, 217, 229, 234]),
        (20, 95, [16, 19, 27, 35, 46, 59, 73, 90, 111, 135, 163, 196, 210, 220, 231, 234]),
        (22, 95, [16, 20, 27, 37, 48, 61, 76, 94, 115, 140, 168, 202, 213, 221, 232, 234]),
        (24, 95, [16, 21, 29, 39, 51, 64, 79, 98, 119, 145, 174, 207, 214, 223, 233, 234]),
        (26, 95, [18, 22, 31, 41, 53, 67, 83, 102, 124, 150, 182, 208, 215, 226, 234, 234]),
        (0, 100, [16, 16, 16, 20, 28, 39, 50, 64, 81, 101, 124, 152, 184, 209, 217, 229]),
        (6, 100, [16, 16, 18, 25, 34, 45, 58, 73, 91, 113, 139, 169, 204, 214, 223, 233]),
        (12, 100, [16, 16, 20, 29, 40, 52, 66, 83, 103, 126, 155, 188, 209, 219, 231, 234]),
        (18, 100, [16, 19, 26, 35, 46, 59, 75, 93, 115, 141, 172, 207, 214, 225, 234, 234]),
        (24, 100, [16, 21, 30, 41, 53, 68, 84, 105, 129, 158, 191, 210, 220, 231, 234, 235]),
        (0, 110, [16, 16, 16, 22, 33, 45, 59, 76, 97, 122, 153, 189, 210, 220, 232, 234]),
        (6, 110, [16, 16, 19, 26, 38, 51, 67, 86, 109, 136, 170, 207, 215, 227, 234, 235]),
        (12, 110, [16, 16, 22, 32, 44, 59, 76, 97, 122, 152, 189, 210, 220, 232, 234, 235]),
        (18, 110, [16, 19, 26, 38, 51, 67, 85, 108, 136, 170, 207, 214, 227, 234, 235, 235]),
        (24, 110, [16, 22, 32, 44, 59, 76, 96, 121, 152, 189, 210, 220, 232, 234, 235, 235]),
        (0, 120, [16, 16, 18, 25, 37, 51, 68, 89, 115, 147, 185, 210, 222, 234, 235, 235]),
        (6, 120, [16, 16, 19, 30, 43, 58, 77, 100, 128, 164, 207, 215, 229, 234, 235, 235]),
        (12, 120, [16, 16, 24, 36, 49, 66, 87, 112, 143, 182, 209, 220, 233, 234, 235, 235]),
        (18, 120, [16, 19, 29, 42, 57, 75, 98, 126, 160, 202, 215, 227, 234, 235, 235, 235]),
        (24, 120, [16, 22, 35, 48, 65, 85, 110, 140, 178, 209, 220, 232, 234, 235, 235, 235]),
        (0, 130, [16, 16, 19, 27, 41, 57, 77, 102, 134, 172, 208, 220, 233, 235, 235, 235]),
        (6, 130, [16, 16, 21, 33, 47, 65, 87, 115, 149, 192, 213, 226, 234, 235, 235, 235]),
        (12, 130, [16, 18, 26, 39, 54, 74, 98, 128, 167, 208, 219, 232, 234, 235, 235, 235]),
        (18, 130, [16, 19, 31, 45, 62, 84, 110, 143, 184, 211, 225, 234, 235, 235, 235, 235]),
        (24, 130, [16, 24, 36, 52, 71, 94, 123, 160, 205, 215, 231, 234, 235, 235, 235, 235]),
    ];

    /// What that chip makes with a lift: as measured, or, where nobody measured, reckoned from its own curve
    /// and corrected by the measured ones around.
    fn nas_chip(lift: Option<Lift>) -> Steps {
        let lift = lift.unwrap_or(Lift::NONE);
        if let Some((.., steps)) = MEASURED.iter().find(|m| (m.0, m.1) == (lift.brightness, lift.contrast)) {
            return steps.map(f64::from);
        }
        let own = MEASURED[15].2.map(f64::from);
        let mut steps = moved_along(&own, lift);
        let (mut by, mut weights) = ([0.0; 16], 0.0);
        for (brightness, contrast, made) in MEASURED {
            let far = (f64::from(brightness - lift.brightness) / 4.0).powi(2)
                + ((f64::from(contrast) - f64::from(lift.contrast)) / 5.0).powi(2);
            let reckoned = moved_along(&own, Lift { brightness, contrast, ..Lift::NONE });
            weights += (-far).exp();
            (0..16).for_each(|n| by[n] += (-far).exp() * (f64::from(made[n]) - reckoned[n]));
        }
        (0..16).for_each(|n| steps[n] = (steps[n] + by[n] / weights).round().clamp(16.0, 235.0));
        steps
    }

    #[tokio::test]
    async fn the_chip_of_the_reference_nas_gets_the_lift_that_was_nearest_there() {
        let nearest = Some(Lift { brightness: 22, contrast: 95, ..Lift::NONE });
        assert_eq!(MEASURED[15].0, 0, "the chip as it is");
        let tries = std::cell::Cell::new(0);
        let measured = |lift| {
            tries.set(tries.get() + 1);
            std::future::ready(Some(nas_chip(lift)))
        };
        let (lift, (before, after)) = right_brightness(measured, true, None).await.unwrap();
        // Nearer than any other one measured, and black stays 16; with 26 and 0.9 it would be 18.
        assert_eq!(lift, nearest);
        assert!((22.0..25.0).contains(&before) && (2.9..3.1).contains(&after), "{before:.1} became {after:.1}");
        assert!(tries.get() <= 15, "the start would take longer: {} tries", tries.get());

        // What happened on the NAS itself: every lift around 16 and 1.0 was worse than that one, which was
        // 5.0 off, so the search before this one stopped there.
        let bumpy = |lift: Option<Lift>| {
            let mut steps = nas_chip(lift);
            let wide = |l: Lift| ((l.brightness - 16).abs(), (l.contrast as i32 - 100).abs());
            if lift.is_some_and(|l| wide(l) != (0, 0) && wide(l).0 <= 4 && wide(l).1 <= 5) {
                (4..12).for_each(|n| steps[n] += 6.0_f64.copysign(steps[n] - STEPS_RIGHT[n]));
            }
            std::future::ready(Some(steps))
        };
        let off =
            async |b, c| off_the_curve(&bumpy(Some(Lift { brightness: b, contrast: c, ..Lift::NONE })).await.unwrap());
        let middle = off(16, 100).await;
        for (b, c) in [(18, 95), (16, 105), (14, 100), (18, 100), (16, 95), (14, 105)] {
            assert!(off(b, c).await > middle, "{b}/{c} is no trap");
        }
        let (lift, (_, after)) = right_brightness(bumpy, true, None).await.unwrap();
        assert!(after <= 3.2, "it stopped at {lift:?}, {after:.1} off");
    }

    #[tokio::test]
    async fn films_without_light_data_get_the_same_lift_or_one_of_their_own() {
        let best = Some(Lift { brightness: 22, contrast: 95, ..Lift::NONE });
        let known = Some((best, 3.0));
        // The chip treats them alike: one look at it is enough.
        let tries = std::cell::Cell::new(0);
        let alike = |lift| {
            tries.set(tries.get() + 1);
            std::future::ready(Some(nas_chip(lift)))
        };
        let found = right_brightness(alike, true, known).await.unwrap();
        assert_eq!((found.0, tries.get()), (best, 2));
        // It takes them for brighter films, and makes them darker still.
        let darker = |lift: Option<Lift>| {
            let lift = lift.unwrap_or(Lift::NONE);
            let steps = nas_chip(Some(Lift { brightness: lift.brightness - 8, ..lift }));
            std::future::ready(Some(steps))
        };
        let there = off_the_curve(&darker(best).await.unwrap());
        let (lift, (before, after)) = right_brightness(darker, true, known).await.unwrap();
        assert!(after < there - 1.0 && lift != best, "{before:.1}, {there:.1}, {after:.1} {lift:?}");
        // Bright enough as it is: none.
        let right = |_| std::future::ready(Some(STEPS_RIGHT));
        assert_eq!(right_brightness(right, true, known).await.unwrap().0, None);
    }

    /// What the reference NAS's chip made of the HLG film, measured on 2026-12-28: brightness, contrast,
    /// colours in hundredths; grey, U, V.
    type MeasuredColours = (i32, u32, u32, [u8; 16], [u8; 8], [u8; 8]);
    #[rustfmt::skip]
    const MEASURED_COLOURS: [MeasuredColours; 7] = [
        (0, 100, 100, [17, 28, 39, 62, 73, 84, 107, 118, 129, 146, 163, 174, 191, 203, 219, 231],
         [128, 118, 113, 98, 110, 143, 168, 151], [128, 140, 168, 150, 106, 105, 118, 150]),
        (0, 100, 130, [17, 28, 39, 62, 73, 84, 107, 118, 129, 146, 163, 174, 191, 203, 219, 231],
         [128, 114, 106, 88, 107, 149, 181, 155], [128, 144, 180, 156, 99, 99, 116, 157]),
        (0, 100, 140, [17, 28, 39, 62, 73, 84, 107, 118, 129, 146, 163, 174, 191, 203, 219, 231],
         [128, 113, 104, 84, 105, 150, 184, 157], [128, 146, 184, 159, 96, 97, 114, 159]),
        (0, 100, 150, [17, 28, 39, 62, 73, 84, 107, 118, 129, 146, 163, 174, 191, 203, 219, 231],
         [128, 112, 103, 81, 104, 152, 188, 160], [128, 147, 188, 162, 93, 94, 114, 163]),
        (-6, 100, 140, [17, 28, 39, 51, 68, 84, 96, 107, 124, 141, 152, 169, 186, 197, 214, 225],
         [128, 113, 104, 84, 105, 150, 184, 157], [128, 146, 184, 159, 96, 97, 114, 159]),
        (0, 95, 140, [17, 28, 39, 56, 73, 84, 96, 107, 124, 141, 152, 169, 180, 197, 208, 225],
         [128, 114, 105, 87, 107, 149, 181, 156], [128, 145, 181, 158, 98, 98, 116, 159]),
        (0, 90, 150, [17, 28, 39, 51, 68, 84, 96, 107, 118, 129, 146, 158, 174, 186, 197, 208],
         [128, 114, 105, 86, 105, 149, 182, 156], [128, 145, 182, 158, 98, 98, 116, 159]),
    ];

    /// The picture that chip makes: as measured, or reckoned from the nearest one measured.
    fn nas_colours(lift: Lift) -> Colours {
        let far = |m: &&MeasuredColours| {
            (m.0 - lift.brightness).abs() * 2
                + (m.1 as i32 - lift.contrast as i32).abs()
                + (m.2 as i32 - lift.saturation as i32).abs()
        };
        let near = MEASURED_COLOURS.iter().min_by_key(far).unwrap();
        let contrast = f64::from(lift.contrast) / f64::from(near.1);
        let strength = contrast * f64::from(lift.saturation) / f64::from(near.2);
        let grey = |v: u8| (f64::from(v) - 16.0) * contrast + 16.0 + f64::from(lift.brightness - near.0);
        let colour = |v: u8| (f64::from(v) - 128.0) * strength + 128.0;
        Colours { grey: near.3.map(|v| grey(v).clamp(16.0, 235.0)), u: near.4.map(colour), v: near.5.map(colour) }
    }

    #[tokio::test]
    async fn hlg_gets_the_strength_that_is_nearest_on_the_chip_of_the_reference_nas() {
        let tries = std::cell::Cell::new(0);
        let measured = |lift| {
            tries.set(tries.get() + 1);
            std::future::ready(Ok(nas_colours(lift)))
        };
        let (lift, before, after) = right_colours(measured).await.unwrap();
        assert!(before.0 > NEAR.0 && before.1 > NEAR.1, "as it is it is not near: {before:?}");
        assert!(after.0 < 6.0 && after.1 < 8.0, "{lift:?}: {after:?}");
        assert!((120..=170).contains(&lift.saturation) && lift.contrast <= 95, "{lift:?}");
        assert!(tries.get() <= STRENGTHS + 1, "{} tries", tries.get());

        // Another chip makes everything a little darker and its colours weaker: it gets other values.
        let weaker = |lift: Lift| {
            let mut made = nas_colours(lift);
            made.grey.iter_mut().for_each(|v| *v = (*v - 12.0).max(16.0));
            made.u.iter_mut().chain(&mut made.v).for_each(|v| *v = (*v - 128.0) * 0.85 + 128.0);
            std::future::ready(Ok(made))
        };
        let (other, _, after) = right_colours(weaker).await.unwrap();
        assert!(other.saturation * other.contrast > lift.saturation * lift.contrast, "{other:?} after {lift:?}");
        assert!(after.0 < NEAR.0 && after.1 < NEAR.1, "{after:?}");

        // One that changes nothing is not near, and one that fails says why.
        let same = |_| std::future::ready(Ok(nas_colours(Lift::NONE)));
        let (_, _, after) = right_colours(same).await.unwrap();
        assert!(after.0 > NEAR.0 && after.1 > NEAR.1);
        let broken = |_| std::future::ready(Err("no such filter".to_string()));
        assert_eq!(right_colours(broken).await.unwrap_err(), "no such filter");
    }

    /// The film in `assets` read as the test reads what a chip made: sixteen even steps and the colours.
    #[test]
    fn the_fields_of_the_hlg_film_are_read_where_they_are() {
        let (w, h) = MADE_SIZE;
        let mut picture = vec![0u8; w * h * 3 / 2];
        for y in 0..h {
            for x in 0..w {
                picture[y * w + x] = if y < h / 2 { 16 + 14 * (x / (w / 16)) as u8 } else { 126 };
            }
        }
        for y in 0..h / 2 {
            for x in 0..w / 2 {
                let field = if y < h / 4 { 0 } else { (x / (w / 16)) as u8 };
                picture[w * h + y * w / 2 + x] = 128 + 5 * field;
                picture[w * h * 5 / 4 + y * w / 2 + x] = 128 - 7 * field;
            }
        }
        let made = colours_of(&picture).unwrap();
        assert_eq!(made.grey, std::array::from_fn(|n| 16.0 + 14.0 * n as f64));
        assert_eq!(made.u, std::array::from_fn(|n| 128.0 + 5.0 * n as f64));
        assert_eq!(made.v, std::array::from_fn(|n| 128.0 - 7.0 * n as f64));
        assert_eq!(colours_of(&[]), None);
    }

    #[test]
    fn a_picture_passed_on_unchanged_is_not_sdr() {
        assert!(is_sdr("hdr10", &picture(160)).is_err());
        assert!(is_sdr("hlg", &picture(160)).is_err());
        assert!(is_sdr("hdr10", &picture(237)).is_ok());
        assert!(is_sdr("hlg", &picture(173)).is_ok());
        assert!(is_sdr("hdr10", &[]).is_err());
    }
}
