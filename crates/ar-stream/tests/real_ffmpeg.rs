//! With the real ffmpeg: the keyframe indexes read from MKV and MP4 files match the packets, and
//! a stream started in the middle (a seek) gives the same segments as one started at the
//! beginning, each starting exactly on its keyframe.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use ar_stream::command::{AudioOp, Hardware, Map, VideoCodec, VideoEncode, VideoOp};
use ar_stream::facts;
use ar_stream::keyframes;
use ar_stream::plan::Grid;
use ar_stream::session::{Rendition, Spec};

fn have(tool: &str) -> bool {
    Command::new(tool).arg("-version").output().is_ok_and(|o| o.status.success())
}

fn dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ar-stream-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// 30 seconds of H.264 with B-frames and keyframes at irregular places, and AAC sound.
fn make(dir: &Path, name: &str, extra: &[&str]) -> PathBuf {
    let out = dir.join(name);
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i"])
        .arg("testsrc2=size=640x360:rate=24000/1001:duration=30,noise=alls=8:allf=t")
        .args(["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=30"])
        .args([
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-bf",
            "3",
            "-x264-params",
            "keyint=96:min-keyint=12:scenecut=40",
        ])
        .args(["-force_key_frames", "2.5,7.1,11.9,13.0,20.3"])
        .args(["-c:a", "aac", "-b:a", "96k"])
        .args(extra)
        .arg(&out)
        .status()
        .unwrap();
    assert!(status.success());
    out
}

fn packets(file: &Path) -> Vec<(f64, bool)> {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries", "packet=pts_time,flags", "-of", "csv=p=0"])
        .arg(file)
        .output()
        .unwrap();
    let mut list: Vec<(f64, bool)> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let (t, f) = l.split_once(',')?;
            Some((t.parse().ok()?, f.starts_with('K')))
        })
        .collect();
    list.sort_by(|a, b| a.0.total_cmp(&b.0));
    list
}

#[tokio::test(flavor = "multi_thread")]
async fn indexes_match_packets_and_a_seek_gives_the_same_segments() {
    if !have("ffmpeg") || !have("ffprobe") {
        eprintln!("ffmpeg is not installed; skipped");
        return;
    }
    let dir = dir("real");
    let mkv = make(&dir, "a.mkv", &[]);
    let mp4 = make(&dir, "b.mp4", &["-movflags", "+faststart"]);
    let mp4_end = make(&dir, "c.mp4", &[]);

    for file in [&mkv, &mp4, &mp4_end] {
        let index = keyframes::read_index(file).expect("an index");
        let from_packets: Vec<f64> = packets(file).into_iter().filter(|p| p.1).map(|p| p.0).collect();
        assert_eq!(
            index.times.len(),
            from_packets.len(),
            "{}: {:?} vs {:?}",
            file.display(),
            index.times,
            from_packets
        );
        for (a, b) in index.times.iter().zip(&from_packets) {
            assert!((a - b).abs() < 0.002, "{}: {a} vs {b}", file.display());
        }
    }

    // Remux the MKV from the start, then again from segment 3 as a seek would.
    let ffprobe = PathBuf::from("ffprobe");
    let probed = facts::probe(&ffprobe, &mkv).await.unwrap();
    let source = probed.video().cloned().unwrap();
    let index = keyframes::read_index(&mkv).unwrap();
    let grid = Arc::new(Grid::from_keyframes(&index.times, probed.duration, 3.0));
    assert!(grid.len() >= 6, "{grid:?}");
    let rendition_runs = |name: &str, grid: &Arc<Grid>, map: Map, max_runs: usize| {
        let r = Arc::new(Rendition::new(
            name.into(),
            dir.join(name),
            Spec {
                input: mkv.clone(),
                ffmpeg: PathBuf::from("ffmpeg"),
                grid: grid.clone(),
                map,
                fallback: None,
                ahead: 100,
                ahead_idle: 100,
                max_runs,
                load: ar_stream::session::Load::new(4),
                cost: 100,
            },
        ));
        r.attach();
        r
    };
    let rendition = |name: &str, grid: &Arc<Grid>, map: Map| rendition_runs(name, grid, map, 1);
    let copy = || Map::Video { index: 0, op: VideoOp::Copy, source: Box::new(source.clone()) };
    let whole = rendition("whole", &grid, copy());
    let seek = rendition("seek", &grid, copy());
    let last = grid.len() - 1;
    whole.segment(last).await.unwrap();
    for n in 0..=last {
        whole.segment(n).await.unwrap();
    }
    // A player asks for the init segment first.
    tokio::time::timeout(std::time::Duration::from_secs(5), seek.init(3)).await.expect("init in time").unwrap();
    for n in 3..=last {
        seek.segment(n).await.unwrap();
    }
    assert!(!seek.segment_path(2).exists(), "a seek does not make what lies before it");
    let pts_of = |r: &Rendition, n: usize| -> Vec<f64> {
        let joined = dir.join(format!("joined-{}-{n}.mp4", r.key));
        let mut bytes = std::fs::read(r.init_path()).unwrap();
        bytes.extend(std::fs::read(r.segment_path(n)).unwrap());
        std::fs::write(&joined, bytes).unwrap();
        packets(&joined).into_iter().map(|p| p.0).collect()
    };
    for (n, &start) in grid.starts.iter().enumerate().skip(3) {
        let a = pts_of(&whole, n);
        let b = pts_of(&seek, n);
        assert_eq!(a, b, "segment {n} differs after a seek");
        assert!(
            (a[0] - start - ar_stream::session::TIMELINE_OFFSET).abs() < 0.002,
            "segment {n} starts at {} not {}",
            a[0],
            start
        );
    }
    // Sound is cut on the same grid.
    let sound = rendition("sound", &grid, Map::Audio { index: 1, op: AudioOp::Copy, default: true });
    sound.segment(4).await.unwrap();
    assert!(std::fs::metadata(sound.segment_path(4)).unwrap().len() > 0);

    // A transcode on a fixed grid: each segment starts with a forced keyframe at its time, and a
    // seek gives the same frame times as a run from the start.
    let fixed = Arc::new(Grid::fixed(0.0, probed.duration, 3.0));
    let encode = || Map::Video {
        index: 0,
        op: VideoOp::Encode(Box::new(VideoEncode {
            codec: VideoCodec::H264,
            hardware: Hardware::None,
            max_height: Some(240),
            bitrate: Some(500_000),
            quality: None,
            tone_map: None,
            ten_bit: false,
            keyframes_at: fixed.starts.clone(),
            burn: None,
            slow: false,
            inline_headers: false,
            ..Default::default()
        })),
        source: Box::new(source.clone()),
    };
    let t_whole = rendition("t-whole", &fixed, encode());
    let t_seek = rendition("t-seek", &fixed, encode());
    for n in 0..fixed.len() {
        t_whole.segment(n).await.unwrap();
    }
    for n in 4..fixed.len() {
        t_seek.segment(n).await.unwrap();
    }
    for (n, &start) in fixed.starts.iter().enumerate().skip(4) {
        let a = pts_of(&t_whole, n);
        let b = pts_of(&t_seek, n);
        assert_eq!(a, b, "transcoded segment {n} has other frame times after a seek");
        assert!((a[0] - start - ar_stream::session::TIMELINE_OFFSET).abs() < 0.05, "segment {n} starts at {}", a[0]);
    }
    // With room for two runs, the first run (near the end) goes on while a second fills in from
    // segment 1, and stops where the first one's segments begin: nothing is made twice.
    let both = rendition_runs("both", &grid, copy(), 2);
    both.segment(last - 1).await.unwrap();
    both.segment(1).await.unwrap();
    for n in 1..=last {
        both.segment(n).await.unwrap();
    }
    assert_eq!(
        both.ffmpeg_runs(),
        2,
        "the second run filled the gap up to what the first made; no third run was needed"
    );
    both.detach();
    for r in [whole, seek, sound, t_whole, t_seek] {
        r.detach();
    }

    // Two viewers sharing one rendition at different timestamps keep both regions during pruning.
    let shared = rendition_runs("shared", &grid, copy(), 2);
    shared.attach();
    shared.segment_for("viewer-a", 0).await.unwrap();
    shared.segment_for("viewer-b", last).await.unwrap();
    shared.prune(1, 1);
    assert!(shared.segment_path(0).exists(), "viewer-a's segment 0 is preserved");
    assert!(shared.segment_path(last).exists(), "viewer-b's last segment is preserved");
    shared.detach_viewer(Some("viewer-a"));
    shared.detach_viewer(Some("viewer-b"));

    // Embedded MKV font attachments are detected by `facts::probe` and extracted cleanly.
    let font_src = dir.join("DemoFont.ttf");
    std::fs::write(&font_src, b"FAKE_TTF_DATA").unwrap();
    let with_font = dir.join("with-font.mkv");
    let attached = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(&mkv)
        .args(["-c", "copy", "-attach"])
        .arg(&font_src)
        .args(["-metadata:s:t:0", "mimetype=application/x-truetype-font", "-metadata:s:t:0", "filename=DemoFont.ttf"])
        .arg(&with_font)
        .status()
        .unwrap();
    assert!(attached.success());
    let font_facts = facts::probe(&ffprobe, &with_font).await.unwrap();
    let fonts = font_facts.font_attachments();
    assert_eq!(fonts.len(), 1, "{fonts:?}");
    assert!(fonts[0].1.ends_with("DemoFont.ttf"), "{fonts:?}");
    let extracted = dir.join("extracted.ttf");
    let dump = Command::new("ffmpeg")
        .args(ar_stream::command::font_args(&with_font, fonts[0].0, &extracted))
        .status()
        .unwrap();
    let _ = dump;
    assert_eq!(std::fs::read(&extracted).unwrap(), b"FAKE_TTF_DATA");

    let _ = std::fs::remove_dir_all(&dir);
}

/// A film of almost two hours: every place gets its keyframe, to the end.
#[test]
fn a_long_film_has_a_keyframe_at_every_place() {
    if !have("ffmpeg") || !have("ffprobe") {
        return;
    }
    let dir = dir("long");
    for start in [0.0, 1201.0] {
        let grid = Grid::fixed(0.0, 6600.0, 3.0);
        let times: Vec<f64> = grid.starts.iter().copied().filter(|t| *t >= start).collect();
        let places = ar_stream::command::key_frame_places(&times);
        let out = dir.join(format!("{start}.mp4"));
        let status = Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i"])
            .arg(format!("color=size=64x36:rate=5:duration={}", 6600.0 - start))
            .args(["-vf", &format!("setpts=PTS+{start}/TB"), "-c:v", "libx264", "-preset", "ultrafast"])
            .args(["-g", "600", "-sc_threshold", "0", "-force_key_frames", &places])
            .args(["-copyts", "-video_track_timescale", "90000"])
            .arg(&out)
            .status()
            .unwrap();
        assert!(status.success());
        let made: Vec<f64> = packets(&out).into_iter().filter(|(_, key)| *key).map(|(t, _)| t).collect();
        assert_eq!(made.len(), times.len());
        assert!(made.iter().zip(&times).all(|(a, b)| (a - b).abs() < 0.21), "from {start}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// Every way to turn HDR into SDR that passed the test gives a picture; the clip that tells them
/// apart is measured in `caps`. Prints what this machine can do (`--nocapture`).
#[tokio::test]
async fn the_hdr_test_runs_on_this_machine() {
    if !have("ffmpeg") {
        return;
    }
    let dir = dir("hdr-test");
    let caps = ar_stream::caps::detect(Path::new("ffmpeg"), Path::new("ffprobe"), "auto", &dir).await;
    for t in &caps.tone_maps {
        println!("{t:?}");
    }
    assert!(!dir.join("tone-map-test").exists(), "the test films are cleaned up");
    if caps.hardware.as_deref() == Some("videotoolbox") {
        let gpu = |s: &str| {
            caps.tone_maps.iter().any(|t| t.source == s && t.works && t.method == ar_stream::command::ToneMap::Hardware)
        };
        assert!(gpu("hdr10") && gpu("hlg"), "{:?}", caps.tone_maps);
        // Apple's chip is as bright as it should be; the same measurement finds Intel's too dark.
        let off = caps.tone_maps.iter().find_map(|t| t.brightness_off);
        assert!(off.is_some_and(|(chip, _)| chip < 10.0), "{off:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The hardware fails in the middle of a stream: the player has the init segment of the first
/// encoder and gets pictures of the second. They must decode without an error. (Two software
/// encoders with other settings stand in for the two.)
#[test]
fn a_stream_goes_on_with_another_encoder_under_the_first_ones_header() {
    if !have("ffmpeg") {
        return;
    }
    let dir = dir("inline-headers");
    let input = make(&dir, "in.mkv", &[]);
    let one = |inline: bool, extra: &[&str]| {
        let mut args = ar_stream::command::args(&ar_stream::command::Job {
            input: input.clone(),
            start: None,
            length: None,
            maps: vec![Map::Video {
                index: 0,
                op: VideoOp::Encode(Box::new(VideoEncode {
                    codec: VideoCodec::H264,
                    hardware: Hardware::None,
                    max_height: None,
                    bitrate: Some(2_000_000),
                    quality: None,
                    tone_map: None,
                    ten_bit: false,
                    keyframes_at: vec![0.0, 3.0, 6.0],
                    burn: None,
                    slow: false,
                    inline_headers: inline,
                    ..Default::default()
                })),
                source: Box::new(ar_stream::facts::Stream { codec: "h264".into(), ..Default::default() }),
            }],
            output: ar_stream::command::Output::Stream { offset: 10.0 },
        });
        let at = args.iter().position(|a| a == "-movflags").unwrap();
        args.splice(at..at, extra.iter().map(|s| s.to_string()));
        let out = Command::new("ffmpeg").args(&args).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let moof = out.stdout.windows(4).position(|w| w == b"moof").unwrap() - 4;
        (out.stdout[..moof].to_vec(), out.stdout[moof..].to_vec())
    };
    // No CABAC and one reference: the header differs in what a decoder must know.
    let (first_init, _) = one(false, &["-coder", "0", "-refs", "1"]);
    let (_, pieces) = one(true, &[]);
    let mixed = dir.join("mixed.mp4");
    std::fs::write(&mixed, [first_init, pieces].concat()).unwrap();
    let read =
        Command::new("ffmpeg").args(["-v", "error", "-i"]).arg(&mixed).args(["-f", "null", "-"]).output().unwrap();
    assert!(read.stderr.is_empty(), "{}", String::from_utf8_lossy(&read.stderr));
    let _ = std::fs::remove_dir_all(&dir);
}

/// How often `needle` stands in `bytes`.
fn count(bytes: &[u8], needle: &[u8]) -> usize {
    bytes.windows(needle.len()).filter(|w| *w == needle).count()
}

/// ffmpeg gives an MP4 a text track for the chapters and a data track for the timecode of its
/// source, unasked. Apple's player refuses a stream whose init piece names more than its one track.
#[tokio::test(flavor = "multi_thread")]
async fn every_piece_has_one_track_from_a_film_with_chapters_and_timecode() {
    if !have("ffmpeg") || !have("ffprobe") {
        return;
    }
    let dir = dir("one-track");
    let chapters = dir.join("chapters.txt");
    std::fs::write(
        &chapters,
        ";FFMETADATA1\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=12000\ntitle=One\n\
         [CHAPTER]\nTIMEBASE=1/1000\nSTART=12000\nEND=30000\ntitle=Two\n",
    )
    .unwrap();
    let plain = make(&dir, "plain.mkv", &[]);
    for name in ["film.mkv", "film.mp4"] {
        let film = dir.join(name);
        let made = Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
            .arg(&plain)
            .arg("-i")
            .arg(&chapters)
            .args(["-map", "0", "-map_chapters", "1", "-c", "copy", "-timecode", "01:00:00:00"])
            .args(["-metadata:s:v:0", "timecode=01:00:00:00"])
            .arg(&film)
            .status()
            .unwrap();
        assert!(made.success());
        let probed = facts::probe(Path::new("ffprobe"), &film).await.unwrap();
        assert_eq!(probed.chapters.len(), 2, "{name} has chapters");
        let source = probed.video().cloned().unwrap();
        let index = keyframes::read_index(&film).unwrap();
        let grid = Arc::new(Grid::from_keyframes(&index.times, probed.duration, 3.0));
        let encode = VideoOp::Encode(Box::new(VideoEncode {
            codec: VideoCodec::H264,
            hardware: Hardware::None,
            max_height: Some(240),
            bitrate: Some(500_000),
            quality: None,
            tone_map: None,
            ten_bit: false,
            keyframes_at: grid.starts.clone(),
            burn: None,
            slow: false,
            inline_headers: false,
            ..Default::default()
        }));
        let aac = AudioOp::Encode { codec: "aac".into(), channels: 2, bitrate: 128 };
        let video = |op| Map::Video { index: 0, op, source: Box::new(source.clone()) };
        for (way, map) in [
            ("copied picture", video(VideoOp::Copy)),
            ("converted picture", video(encode)),
            ("copied sound", Map::Audio { index: 1, op: AudioOp::Copy, default: true }),
            ("converted sound", Map::Audio { index: 1, op: aac, default: true }),
        ] {
            let key = format!("{name}-{way}").replace(' ', "-");
            let r = Arc::new(Rendition::new(
                key.clone(),
                dir.join(key),
                Spec {
                    input: film.clone(),
                    ffmpeg: PathBuf::from("ffmpeg"),
                    grid: grid.clone(),
                    map,
                    fallback: None,
                    ahead: 100,
                    ahead_idle: 100,
                    max_runs: 1,
                    load: ar_stream::session::Load::new(4),
                    cost: 100,
                },
            ));
            r.attach();
            // From the start, and again in the middle as after a jump.
            for n in [0, 3] {
                r.segment(n).await.unwrap();
                let piece = std::fs::read(r.segment_path(n)).unwrap();
                let (moof, traf) = (count(&piece, b"moof"), count(&piece, b"traf"));
                assert!(moof > 0 && moof == traf, "{name}, {way}, piece {n}: {moof} moof, {traf} traf");
            }
            let init = std::fs::read(r.init_path()).unwrap();
            assert_eq!(count(&init, b"trak"), 1, "{name}, {way}: tracks in the init piece");
            assert_eq!(count(&init, b"trex"), 1, "{name}, {way}: tracks promised by the init piece");
            assert_eq!(count(&init, b"tref"), 0, "{name}, {way}: the track points at another one");
            r.detach();
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A file that names a far higher level than its picture needs: the playlist and the headers of what is sent
/// say the lower one, and the pictures are the same, byte for byte.
#[tokio::test(flavor = "multi_thread")]
async fn a_level_named_too_high_is_lowered_in_the_stream_and_the_picture_stays() {
    if !have("ffmpeg") || !have("ffprobe") {
        return;
    }
    let dir = dir("level");
    for (codec, encoder, set, wanted, name) in [
        ("hevc", "libx265", "hevc_metadata=level=6.2", 150, "L150"),
        ("h264", "libx264", "h264_metadata=level=5.2", 51, "avc1.424033"),
    ] {
        let film = dir.join(format!("{codec}.mkv"));
        let quiet = if codec == "hevc" { ["-x265-params", "log-level=error"] } else { ["-profile:v", "high"] };
        let made = Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i"])
            .args(["testsrc2=size=1920x1080:rate=24:duration=8", "-c:v", encoder, "-preset", "ultrafast", "-g", "48"])
            .args(["-pix_fmt", "yuv420p"])
            .args(quiet)
            .args(["-bsf:v", set])
            .arg(&film)
            .status()
            .unwrap();
        assert!(made.success());
        let before = std::fs::read(&film).unwrap();
        let probed = facts::probe(Path::new("ffprobe"), &film).await.unwrap();
        let source = probed.video().cloned().unwrap();
        assert!(source.level > Some(wanted), "{codec}: {:?}", source.level);
        let index = keyframes::read_index(&film).unwrap();
        let grid = Arc::new(Grid::from_keyframes(&index.times, probed.duration, 3.0));
        let key = format!("{codec}-copied");
        let r = Arc::new(Rendition::new(
            key.clone(),
            dir.join(key),
            Spec {
                input: film.clone(),
                ffmpeg: PathBuf::from("ffmpeg"),
                grid: grid.clone(),
                map: Map::Video { index: 0, op: VideoOp::Copy, source: Box::new(source.clone()) },
                fallback: None,
                ahead: 100,
                ahead_idle: 100,
                max_runs: 1,
                load: ar_stream::session::Load::new(4),
                cost: 100,
            },
        ));
        r.attach();
        r.segment(0).await.unwrap();
        let mut sent = std::fs::read(r.init_path()).unwrap();
        for n in 0..grid.len() {
            r.segment(n).await.unwrap();
            sent.extend(std::fs::read(r.segment_path(n)).unwrap());
        }
        let out = dir.join(format!("{codec}.mp4"));
        std::fs::write(&out, sent).unwrap();
        let after = facts::probe(Path::new("ffprobe"), &out).await.unwrap();
        assert_eq!(after.video().unwrap().level, Some(wanted), "{codec}: the headers");
        let (tv, any) = (ar_stream::plan::devices::apple_tv_4k(), ar_stream::plan::Choice::default());
        let plan = ar_stream::plan::decide(&probed, &tv, &any).video.unwrap();
        assert_eq!(plan.action, "copy", "{codec}");
        let named = ar_stream::plan::codecs_name(&ar_stream::plan::video_out(&source, &plan)).unwrap();
        assert!(named.contains(name), "{codec}: the playlist says {named}");
        // The same pictures come out of both, and the film on the disk is as it was.
        let pictures = |file: &Path| {
            let out = Command::new("ffmpeg")
                .args(["-hide_banner", "-loglevel", "error", "-i"])
                .arg(file)
                .args(["-map", "0:v", "-f", "framehash", "-"])
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            let hash = |l: &str| l.rsplit(',').next().unwrap_or_default().trim().to_string();
            text.lines().filter(|l| !l.starts_with('#')).map(hash).collect::<Vec<_>>()
        };
        let (original, copied) = (pictures(&film), pictures(&out));
        assert_eq!(original.len(), 192, "{codec}");
        assert!(original == copied, "{codec}: other pictures ({} and {})", original.len(), copied.len());
        assert!(std::fs::read(&film).unwrap() == before);
        r.detach();
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A film the server converts at half the speed it plays: the stream ends with a sentence when the
/// viewer has caught up, and the next one is smaller.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_conversion_that_cannot_keep_up_ends_instead_of_stuttering() {
    use std::os::unix::fs::PermissionsExt;
    if !have("ffmpeg") || !have("ffprobe") {
        eprintln!("ffmpeg is not installed; skipped");
        return;
    }
    let db = ar_db::Db::open_temp().unwrap();
    let dir = db.path().parent().unwrap().to_path_buf();
    // A codec no client takes, so that it is converted.
    let film = dir.join("film.mkv");
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc=size=1280x720:rate=10:duration=60"])
        .args(["-c:v", "mpeg4", "-g", "10"])
        .arg(&film)
        .status()
        .unwrap();
    assert!(made.success());
    let slow = dir.join("slow-ffmpeg");
    let text = "#!/bin/sh
case \"$*\" in *film.mkv*)
  for a do shift; if [ \"$a\" = -i ]; then set -- \"$@\" -readrate 0.5; fi; set -- \"$@\" \"$a\"; done;;
esac
exec ffmpeg \"$@\"
";
    // The server looks for ffprobe beside it.
    for (path, text) in [(&slow, text), (&dir.join("ffprobe"), "#!/bin/sh\nexec ffprobe \"$@\"\n")] {
        std::fs::write(path, text).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let settings = ar_db::settings::Settings::load(db.clone()).unwrap();
    settings.set("streaming.enabled", serde_json::json!(true)).unwrap();
    settings.set("streaming.hardware", serde_json::json!("none")).unwrap();
    settings.set("streaming.max_conversions", serde_json::json!(4)).unwrap();
    settings.set("streaming.ffmpeg_path", serde_json::json!(slow.to_string_lossy())).unwrap();
    db.write()
        .execute_batch(
            "INSERT INTO user (id, username, password_hash, role, created_at) VALUES (1, 'sam', '', 'user', 0);
             INSERT INTO library (id, name, kind, folder, quality_profile_id, created_at)
               SELECT 1, 'Movies', 'movie', 'movies', id, 0 FROM quality_profile LIMIT 1;
             INSERT INTO title (id, kind, library_id, name, sort_name, added_at) VALUES (1, 'movie', 1, 'Film', 'film', 1);
             INSERT INTO item (id, title_id, kind, state, state_changed_at) VALUES (1, 1, 'movie', 'on_disk', 0);
             INSERT INTO media_file (id, item_id, library_id, path, size_bytes, added_at) VALUES (1, 1, 1, 'film.mkv', 6, 1);",
        )
        .unwrap();
    let streaming = ar_stream::Streaming::new(db, settings, dir, Arc::new(move |_| Some((film.clone(), 1))));
    let request = || {
        let profile = serde_json::json!({
            "containers": ["mp4"], "video": [{"codec": "h264", "bitDepth": [8]}],
            "audio": [{"codec": "aac", "maxChannels": 2}]
        });
        ar_stream::StartRequest { item_id: 1, profile: serde_json::from_value(profile).unwrap(), ..Default::default() }
    };
    let first = streaming.start(1, request(), 0).await.unwrap();
    let session = streaming.by_id(&first.session_id).unwrap();
    let video = session.video.clone().unwrap();
    let mut n = 0;
    let ended = loop {
        // A player asks for one piece after the other, and is where the last one ends.
        match video.segment_for(&session.id, n).await {
            Ok(_) => n += 1,
            Err(e) => break e,
        }
        *session.position.lock().unwrap() = n as f64 * 3.0;
        streaming.housekeeping();
        assert!(n < 20, "it went on to the end at half the speed");
    };
    assert!(matches!(ended, ar_stream::Error::TooSlow), "{ended}");
    assert!(n >= 5, "judged after {n} pieces: too early");
    let next = streaming.start(1, request(), 0).await.unwrap();
    assert_eq!(next.decision.video.as_ref().unwrap().height, Some(480), "720p was too slow");
    assert!(next.decision.reasons.contains(&"server_slow"));
}

/// Asked for pieces behind the last sound, the server says that they are empty: the film goes on to its end.
/// A file that is cut off is not the same.
#[tokio::test(flavor = "multi_thread")]
async fn a_sound_track_that_ends_early_does_not_end_the_film() {
    if !have("ffmpeg") || !have("ffprobe") {
        return;
    }
    let dir = dir("short-sound");
    let film = dir.join("film.mkv");
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=320x180:rate=24:duration=80"])
        .args(["-f", "lavfi", "-i", "sine=frequency=440:duration=30", "-c:v", "libx264", "-preset", "ultrafast"])
        .args(["-g", "48", "-c:a", "aac"])
        .arg(&film)
        .status()
        .unwrap();
    assert!(made.success());
    let index = keyframes::read_index(&film).unwrap();
    let grid = Arc::new(Grid::from_keyframes(&index.times, 80.0, 4.0));
    let whole = std::fs::read(&film).unwrap();
    let cut = dir.join("cut.mkv");
    std::fs::write(&cut, &whole[..whole.len() / 3]).unwrap();
    let sound = |input: &Path, name: &str| {
        let spec = Spec {
            input: input.to_path_buf(),
            ffmpeg: PathBuf::from("ffmpeg"),
            grid: grid.clone(),
            map: Map::Audio { index: 1, op: AudioOp::Copy, default: true },
            fallback: None,
            ahead: 100,
            ahead_idle: 100,
            max_runs: 1,
            load: ar_stream::session::Load::new(4),
            cost: 100,
        };
        Arc::new(Rendition::new(name.into(), dir.join(name), spec))
    };
    let behind = grid.segment_at(50.0);
    // A jump behind the end of the sound, and a play from the beginning to the end.
    for (name, first) in [("jump", behind), ("play", 0)] {
        let r = sound(&film, name);
        r.attach();
        for n in first..grid.len() {
            r.segment(n).await.unwrap_or_else(|e| panic!("{name}, piece {n}: {e}"));
        }
        r.detach();
    }
    let r = sound(&cut, "cut");
    r.attach();
    assert!(r.segment(behind).await.is_err(), "what is missing is not empty");
    r.detach();
    let _ = std::fs::remove_dir_all(&dir);
}
