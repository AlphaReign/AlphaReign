//! With the real ffmpeg: the keyframe indexes read from MKV and MP4 files match the packets, and
//! a stream started in the middle (a seek) gives the same segments as one started at the
//! beginning, each starting exactly on its keyframe.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use ar_stream::facts;
use ar_stream::keyframes;
use ar_stream::plan::{Decision, Grid, Method};
use ar_stream::session::{Rendition, RenditionKind, Session};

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
    let index = keyframes::read_index(&mkv).unwrap();
    let grid = Grid::from_keyframes(&index.times, probed.duration, 3.0);
    assert!(grid.len() >= 6, "{grid:?}");
    let session = |name: &str, start: f64| {
        let sdir = dir.join(name);
        Arc::new(Session {
            id: name.into(),
            token: name.into(),
            user_id: 1,
            item_id: 1,
            media_file_id: 1,
            path: mkv.clone(),
            ffmpeg: PathBuf::from("ffmpeg"),
            decision: Decision { method: Method::Remux, reasons: vec![], video: None, audio: None },
            grid: grid.clone(),
            start,
            duration: probed.duration,
            dir: sdir.clone(),
            video: Some(Arc::new(Rendition::new(RenditionKind::Video { index: 0 }, sdir.join("v")))),
            audio: vec![Arc::new(Rendition::new(RenditionKind::Audio { index: 1, convert: None }, sdir.join("a")))],
            ahead: 100,
            created: Instant::now(),
            last_seen: Mutex::new(Instant::now()),
            position: Mutex::new(0.0),
            watched_marked: Mutex::new(false),
            ended: Default::default(),
        })
    };
    let whole = session("whole", 0.0);
    let seek = session("seek", grid.starts[3]);
    let last = grid.len() - 1;
    let v_whole = whole.video.clone().unwrap();
    let v_seek = seek.video.clone().unwrap();
    whole.segment(&v_whole, last).await.unwrap();
    for n in 0..=last {
        whole.segment(&v_whole, n).await.unwrap();
    }
    // A player asks for the init segment first.
    tokio::time::timeout(std::time::Duration::from_secs(5), seek.init(&v_seek)).await.expect("init in time").unwrap();
    for n in 3..=last {
        seek.segment(&v_seek, n).await.unwrap();
    }
    assert!(!v_seek.segment_path(2).exists(), "a seek does not make what lies before it");
    let pts_of = |r: &Rendition, n: usize| -> Vec<f64> {
        let joined = dir.join(format!("joined-{n}.mp4"));
        let mut bytes = std::fs::read(r.init_path()).unwrap();
        bytes.extend(std::fs::read(r.segment_path(n)).unwrap());
        std::fs::write(&joined, bytes).unwrap();
        packets(&joined).into_iter().map(|p| p.0).collect()
    };
    for n in 3..=last {
        let a = pts_of(&v_whole, n);
        let b = pts_of(&v_seek, n);
        assert_eq!(a, b, "segment {n} differs after a seek");
        assert!(
            (a[0] - grid.starts[n] - ar_stream::session::TIMELINE_OFFSET).abs() < 0.002,
            "segment {n} starts at {} not {}",
            a[0],
            grid.starts[n]
        );
    }
    // Sound is cut on the same grid.
    let a_seek = seek.audio[0].clone();
    seek.segment(&a_seek, 4).await.unwrap();
    assert!(std::fs::metadata(a_seek.segment_path(4)).unwrap().len() > 0);
    whole.end();
    seek.end();
    let _ = std::fs::remove_dir_all(&dir);
}
