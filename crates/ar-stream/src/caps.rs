//! What the installed ffmpeg can do on this machine, found at start by asking it and by a short
//! real encode with each encoder: a hardware encoder that is listed may still fail (no driver,
//! no device in the container), and only a test shows it.

use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde::Serialize;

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
    /// When the test ran, seconds since 1970.
    pub tested_at: i64,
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
            out.push(("info", "This ffmpeg cannot turn HDR into SDR well (no zscale), so HDR films look pale on SDR screens when converted.".into(), "Use an ffmpeg built with zimg, such as jellyfin-ffmpeg."));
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
/// auto, none, or a hardware name.
pub async fn detect(ffmpeg: &Path, ffprobe: &Path, wanted: &str) -> Capabilities {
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
    caps.fps_1080 = throughput(ffmpeg, caps.hardware.as_deref()).await;
    caps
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
