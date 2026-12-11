//! Playback sessions and their renditions. A rendition (the video, or one audio track) is made by
//! at most one ffmpeg run at a time. The run's output is split into fragments and grouped into
//! our segments on the grid, written to the session's folder, and each waiting request is woken
//! the moment its segment is complete.
//!
//! - A request for a segment that is made: answered from disk.
//! - A request a little ahead of the running ffmpeg: waits for it.
//! - Anything else is a seek: a new ffmpeg starts at that segment's keyframe; the old one stops.
//! - Throttling: the run stops reading ffmpeg's output once it is `ahead` segments past the last
//!   request, so ffmpeg blocks on its full pipe and uses nothing until the viewer catches up.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::io::AsyncReadExt;
use tokio::sync::Notify;

use crate::fmp4::{Piece, Splitter};
use crate::plan::{Decision, Grid};
use crate::{Error, Result};

/// Every stream's timestamps are moved this far forward. With B-frames the first decode time is
/// below zero, which browsers read as a huge number; the same shift in every run keeps the runs
/// on one timeline. Players place segments by the playlist, so the shift is not seen.
pub const TIMELINE_OFFSET: f64 = 10.0;

/// How long a segment request waits before it gives up.
const WAIT: Duration = Duration::from_secs(20);
/// A request this many segments past the running ffmpeg waits for it instead of starting anew.
const NEAR: usize = 3;

#[derive(Debug, Clone, PartialEq)]
pub enum RenditionKind {
    Video { index: u32 },
    Audio { index: u32, convert: Option<u32> },
}

pub struct Rendition {
    pub kind: RenditionKind,
    pub dir: PathBuf,
    state: Mutex<RenditionState>,
    changed: Notify,
}

#[derive(Default)]
struct RenditionState {
    done: BTreeSet<usize>,
    init: bool,
    /// Bumped at each new ffmpeg run; an older run stops when it sees a newer number.
    generation: u64,
    /// The running ffmpeg: its generation and the next segment it will finish.
    running: Option<(u64, usize)>,
    /// The last segment asked for: the viewer is about here.
    wanted: usize,
    error: Option<String>,
    /// Counters, for the session report and the measurements.
    runs: u32,
}

/// Measured per session, for the "Now playing" view and the harness.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Counters {
    pub ffmpeg_runs: u32,
    pub segments_made: usize,
}

pub struct Session {
    pub id: String,
    pub token: String,
    pub user_id: i64,
    pub item_id: i64,
    pub media_file_id: i64,
    pub path: PathBuf,
    pub ffmpeg: PathBuf,
    pub decision: Decision,
    pub grid: Grid,
    pub start: f64,
    pub duration: f64,
    pub dir: PathBuf,
    pub video: Option<Arc<Rendition>>,
    pub audio: Vec<Arc<Rendition>>,
    /// Segments to make ahead of the viewer before waiting.
    pub ahead: usize,
    pub created: Instant,
    pub last_seen: Mutex<Instant>,
    pub position: Mutex<f64>,
    pub watched_marked: Mutex<bool>,
    pub ended: std::sync::atomic::AtomicBool,
}

impl Rendition {
    pub fn new(kind: RenditionKind, dir: PathBuf) -> Self {
        Self { kind, dir, state: Mutex::new(RenditionState::default()), changed: Notify::new() }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, RenditionState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn segment_path(&self, n: usize) -> PathBuf {
        self.dir.join(format!("{n}.m4s"))
    }

    pub fn init_path(&self) -> PathBuf {
        self.dir.join("init.mp4")
    }

    fn counters(&self) -> (u32, usize) {
        let state = self.lock();
        (state.runs, state.done.len())
    }
}

impl Session {
    pub fn touch(&self) {
        *self.last_seen.lock().unwrap_or_else(|p| p.into_inner()) = Instant::now();
    }

    pub fn idle_for(&self) -> Duration {
        self.last_seen.lock().unwrap_or_else(|p| p.into_inner()).elapsed()
    }

    pub fn counters(&self) -> Counters {
        let mut c = Counters::default();
        for r in self.video.iter().chain(self.audio.iter()) {
            let (runs, made) = r.counters();
            c.ffmpeg_runs += runs;
            c.segments_made += made;
        }
        c
    }

    pub fn rendition_for(&self, video: bool, index: u32) -> Option<Arc<Rendition>> {
        if video {
            return self.video.clone();
        }
        self.audio.iter().find(|r| matches!(r.kind, RenditionKind::Audio { index: i, .. } if i == index)).cloned()
    }

    /// Stop every ffmpeg run of the session and remove its folder.
    pub fn end(&self) {
        self.ended.store(true, std::sync::atomic::Ordering::SeqCst);
        for r in self.video.iter().chain(self.audio.iter()) {
            r.lock().generation += 1;
            r.changed.notify_waiters();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }

    fn is_ended(&self) -> bool {
        self.ended.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The init segment of a rendition, starting ffmpeg at the session's start when nothing runs.
    pub async fn init(self: &Arc<Self>, r: &Arc<Rendition>) -> Result<PathBuf> {
        let first = self.grid.segment_at(self.start);
        self.wait_for(r, first, true).await?;
        Ok(r.init_path())
    }

    /// Segment `n` of a rendition, made if need be.
    pub async fn segment(self: &Arc<Self>, r: &Arc<Rendition>, n: usize) -> Result<PathBuf> {
        if n >= self.grid.len() {
            return Err(Error::NotFound);
        }
        self.wait_for(r, n, false).await?;
        Ok(r.segment_path(n))
    }

    async fn wait_for(self: &Arc<Self>, r: &Arc<Rendition>, n: usize, init_only: bool) -> Result<()> {
        let deadline = Instant::now() + WAIT;
        let ready = |state: &RenditionState| if init_only { state.init } else { state.done.contains(&n) };
        loop {
            if self.is_ended() {
                return Err(Error::NotFound);
            }
            let moved = {
                let mut state = r.lock();
                if let Some(error) = state.error.take() {
                    return Err(Error::Ffmpeg(error));
                }
                // The viewer is here now: the running ffmpeg may go on (or must wait).
                let moved = !init_only && state.wanted != n;
                if !init_only {
                    state.wanted = n;
                }
                if !ready(&state) {
                    let near = match state.running {
                        Some((_, next)) => init_only || (n >= next && n <= next + NEAR),
                        None => false,
                    };
                    if !near {
                        self.spawn_run(r, &mut state, n);
                    }
                }
                moved
            };
            if moved {
                r.changed.notify_waiters();
            }
            // Listen first, then look, so a segment finished in between is not missed.
            let notified = r.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if ready(&r.lock()) {
                return Ok(());
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || tokio::time::timeout(left, notified).await.is_err() {
                return Err(Error::Timeout);
            }
        }
    }

    /// Start a new ffmpeg run of `r` at segment `n`; an older run stops by itself.
    fn spawn_run(self: &Arc<Self>, r: &Arc<Rendition>, state: &mut RenditionState, n: usize) {
        state.generation += 1;
        state.runs += 1;
        state.running = Some((state.generation, n));
        let generation = state.generation;
        let session = self.clone();
        let rendition = r.clone();
        tokio::spawn(async move {
            let result = session.produce(&rendition, generation, n).await;
            let mut state = rendition.lock();
            if state.running.is_some_and(|(g, _)| g == generation) {
                state.running = None;
                if let Err(e) = result {
                    tracing::warn!(session = %session.id, error = %e, "a stream run failed");
                    state.error = Some(e.to_string());
                }
            }
            drop(state);
            rendition.changed.notify_waiters();
        });
    }

    fn ffmpeg_args(&self, r: &Rendition, start: usize) -> Vec<String> {
        let mut args: Vec<String> =
            ["-hide_banner", "-loglevel", "error", "-nostdin", "-copyts"].map(String::from).to_vec();
        if start > 0 {
            // The demuxer lands on the keyframe at or before this; fragments before the
            // segment are skipped.
            args.extend(["-ss".into(), format!("{:.6}", self.grid.starts[start])]);
        }
        args.extend(["-i".into(), self.path.to_string_lossy().into_owned()]);
        match &r.kind {
            RenditionKind::Video { index } => {
                args.extend(["-map".into(), format!("0:{index}"), "-c".into(), "copy".into()]);
                args.extend([
                    "-movflags".into(),
                    "+frag_keyframe+empty_moov+default_base_moof+frag_discont+dash+delay_moov+skip_sidx".into(),
                ]);
            }
            RenditionKind::Audio { index, convert } => {
                args.extend(["-map".into(), format!("0:{index}")]);
                match convert {
                    None => args.extend(["-c".into(), "copy".into()]),
                    Some(channels) => args.extend([
                        "-c:a".into(),
                        "aac".into(),
                        "-ac".into(),
                        channels.to_string(),
                        "-b:a".into(),
                        if *channels > 2 { "384k".into() } else { "192k".into() },
                    ]),
                }
                args.extend([
                    "-movflags".into(),
                    "+empty_moov+default_base_moof+frag_discont+dash+delay_moov+skip_sidx".into(),
                ]);
                args.extend(["-frag_duration".into(), "250000".into()]);
            }
        }
        args.extend(["-output_ts_offset".into(), format!("{TIMELINE_OFFSET}")]);
        // Video keeps an edit list: it tells the player that the first frame shows after its decode
        // time (B-frames), so the first fraction of a second is not a hole.
        if !matches!(r.kind, RenditionKind::Video { .. }) {
            args.extend(["-use_editlist".into(), "0".into()]);
        }
        args.extend(["-avoid_negative_ts", "disabled", "-f", "mp4", "pipe:1"].map(String::from));
        args
    }

    /// One ffmpeg run of a rendition from segment `start` on.
    async fn produce(self: &Arc<Self>, r: &Arc<Rendition>, generation: u64, start: usize) -> Result<()> {
        std::fs::create_dir_all(&r.dir).map_err(|e| Error::Io(e.to_string()))?;
        let mut child = tokio::process::Command::new(&self.ffmpeg)
            .args(self.ffmpeg_args(r, start))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| Error::Tool(format!("ffmpeg could not be started: {e}")))?;
        let stdout = child.stdout.take().ok_or_else(|| Error::Tool("no output from ffmpeg".into()))?;
        let mut stderr = child.stderr.take();
        let errors = tokio::spawn(async move {
            let mut text = String::new();
            if let Some(stderr) = stderr.as_mut() {
                let _ = stderr.read_to_string(&mut text).await;
            }
            text
        });
        let video = matches!(r.kind, RenditionKind::Video { .. });
        let mut split = Splitter::new(stdout);
        let mut current: Option<usize> = None;
        let mut buffer: Vec<u8> = Vec::new();
        let stale = |r: &Rendition| r.lock().generation != generation || self.is_ended();
        loop {
            if stale(r) {
                return Ok(());
            }
            let piece = split.next().await.map_err(|e| Error::Ffmpeg(e.to_string()))?;
            match piece {
                Some(Piece::Init(bytes)) => {
                    let first = !r.lock().init;
                    if first {
                        write_atomic(&r.init_path(), &bytes)?;
                        r.lock().init = true;
                        r.changed.notify_waiters();
                    }
                }
                Some(Piece::Fragment { time, bytes }) => {
                    let time = time - TIMELINE_OFFSET;
                    let n = if video { self.grid.segment_of_video(time) } else { self.grid.segment_at(time) }
                        .min(self.grid.len() - 1);
                    if n < start {
                        continue;
                    }
                    if current.is_some_and(|c| c != n) {
                        let finished = current.take().expect("checked");
                        self.finish(r, generation, finished, &mut buffer).await?;
                        if stale(r) {
                            return Ok(());
                        }
                    }
                    current = Some(n);
                    buffer.extend_from_slice(&bytes);
                }
                None => {
                    if let Some(finished) = current.take() {
                        self.finish(r, generation, finished, &mut buffer).await?;
                    }
                    break;
                }
            }
        }
        let status = child.wait().await.map_err(|e| Error::Ffmpeg(e.to_string()))?;
        let errors = errors.await.unwrap_or_default();
        if !status.success() && !stale(r) {
            let why =
                errors.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("ffmpeg stopped").trim().to_string();
            return Err(Error::Ffmpeg(why));
        }
        // Segments the grid has but the file never reached (a short last piece): mark them empty
        // so a request does not wait forever.
        if !stale(r) {
            let last = self.grid.len() - 1;
            let mut state = r.lock();
            for n in start..=last {
                if !state.done.contains(&n) && !r.segment_path(n).exists() {
                    let _ = std::fs::write(r.segment_path(n), []);
                    state.done.insert(n);
                }
            }
        }
        Ok(())
    }

    /// Write a finished segment, wake whoever waits for it, and wait while far enough ahead.
    async fn finish(&self, r: &Arc<Rendition>, generation: u64, n: usize, buffer: &mut Vec<u8>) -> Result<()> {
        let already = r.lock().done.contains(&n);
        if !already {
            write_atomic(&r.segment_path(n), buffer)?;
        }
        buffer.clear();
        {
            let mut state = r.lock();
            state.done.insert(n);
            if state.generation == generation {
                state.running = Some((generation, n + 1));
            }
        }
        r.changed.notify_waiters();
        // Throttle: wait until the viewer comes within `ahead` segments.
        loop {
            let notified = r.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let state = r.lock();
                if state.generation != generation || self.is_ended() || n < state.wanted + self.ahead {
                    return Ok(());
                }
            }
            let _ = tokio::time::timeout(Duration::from_secs(5), notified).await;
        }
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("part");
    std::fs::write(&tmp, bytes).map_err(|e| Error::Io(e.to_string()))?;
    std::fs::rename(&tmp, path).map_err(|e| Error::Io(e.to_string()))?;
    Ok(())
}
