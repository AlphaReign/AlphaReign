//! Renditions and sessions.
//!
//! A rendition is one stream made for players: the video (copied or encoded a given way) or one
//! audio track, of one file, on one segment grid. It is shared: two sessions that need the same
//! thing use the same rendition, its segments and its ffmpeg. At most one ffmpeg run makes it at a
//! time; the run's fragmented MP4 is split and grouped into our segments, written to the cache,
//! and each waiting request is woken the moment its segment is complete.
//!
//! - A request for a segment that is made: answered from disk.
//! - A request a little ahead of the running ffmpeg: waits for it.
//! - Anything else is a seek: a new ffmpeg starts at that segment; the old one stops.
//! - Throttling: the run stops reading ffmpeg's output once it is `ahead` segments past the last
//!   request, so ffmpeg blocks on its full pipe and uses nothing until the viewer catches up.
//! - A hardware run that fails before it made anything is started again in software.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::io::AsyncReadExt;
use tokio::sync::Notify;

use crate::command::{self, Map, Output};
use crate::fmp4::{Piece, Splitter};
use crate::plan::{Decision, Grid};
use crate::{Error, Result};

/// Every stream's timestamps are moved this far forward. With B-frames the first decode time is
/// below zero, which browsers read as a huge number; the same shift in every run keeps the runs
/// on one timeline. Players place segments by the playlist, so the shift is not seen.
pub const TIMELINE_OFFSET: f64 = 10.0;

/// How long a segment request waits before it gives up. A transcode on a slow machine needs the
/// most; a remux answers in milliseconds.
const WAIT: Duration = Duration::from_secs(30);
/// A request this many segments past the running ffmpeg waits for it instead of starting anew.
const NEAR: usize = 3;
/// While the run serving the viewer is fewer segments than this ahead of them, other runs wait.
const CUSHION: usize = 3;
/// Seconds a stream prepares ahead of its viewer while the machine has no room to spare.
const BUSY_AHEAD: f64 = 30.0;
/// Under load, seconds made behind a segment a viewer waited for before it is sent, and the
/// longest it is held for them.
const HOLD: f64 = 2.0;
const HOLD_MAX: Duration = Duration::from_secs(4);

/// What a rendition is made from and how.
#[derive(Debug, Clone)]
pub struct Spec {
    pub input: PathBuf,
    pub ffmpeg: PathBuf,
    pub grid: Arc<Grid>,
    /// The stream and what is done to it.
    pub map: Map,
    /// The same in software, used when the hardware fails.
    pub fallback: Option<Map>,
    /// Segments to make ahead of the viewer before waiting.
    pub ahead: usize,
    /// Segments to make ahead while the machine has room to spare (transcodes: seeks then find
    /// their place made). The same as `ahead` when it should not reach further.
    pub ahead_idle: usize,
    /// How many ffmpeg runs may make this rendition at once: a seek starts a new run and the
    /// earlier ones go on, filling in what lies around.
    pub max_runs: usize,
    /// Work across the whole server, to know when it has room to spare.
    pub load: Arc<Load>,
    /// What a working run of this rendition costs, in hundredths of a 1080p conversion.
    pub cost: usize,
}

/// How busy the server is with making streams: the cost of the runs that are working (not waiting
/// for a viewer) against the budget this machine keeps up with, both in hundredths of a 1080p
/// conversion.
#[derive(Debug, Default)]
pub struct Load {
    pub working: AtomicUsize,
    pub budget: AtomicUsize,
}

impl Load {
    pub fn new(budget: usize) -> Arc<Load> {
        Arc::new(Load { working: AtomicUsize::new(0), budget: AtomicUsize::new(budget.max(1) * 100) })
    }

    /// The working runs cost less than the machine keeps up with.
    pub fn has_room(&self) -> bool {
        self.working.load(Ordering::SeqCst) < self.budget.load(Ordering::SeqCst)
    }
}

/// Counts a run as working while it lives.
struct Working<'a>(&'a Load, usize);

impl<'a> Working<'a> {
    fn new(load: &'a Load, cost: usize) -> Self {
        load.working.fetch_add(cost, Ordering::SeqCst);
        Working(load, cost)
    }
}

impl Drop for Working<'_> {
    fn drop(&mut self) {
        self.0.working.fetch_sub(self.1, Ordering::SeqCst);
    }
}

/// One ffmpeg run of a rendition: its number, the next segment it will finish, its process.
#[derive(Debug, Clone, Copy)]
struct Run {
    id: u64,
    next: usize,
    pid: Option<u32>,
    /// Waiting for the viewer (it has made all it may for now).
    waiting: bool,
}

pub struct Rendition {
    pub key: String,
    pub dir: PathBuf,
    spec: Mutex<Spec>,
    state: Mutex<RenditionState>,
    changed: Notify,
    users: AtomicUsize,
}

#[derive(Default)]
struct RenditionState {
    done: BTreeSet<usize>,
    init: bool,
    /// The number of the last ffmpeg run started.
    generation: u64,
    /// The ffmpeg runs going now. A run that is no longer listed stops.
    running: Vec<Run>,
    /// The last segment asked for: the viewer is about here.
    wanted: usize,
    error: Option<String>,
    runs: u32,
    /// Seconds of media made and seconds spent making it, for the speed in Now playing.
    made_seconds: f64,
    spent_seconds: f64,
}

/// Measured per session, for Now playing and the harness.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Counters {
    pub ffmpeg_runs: u32,
    pub segments_made: usize,
    /// Media seconds made per second of work, over the session's renditions.
    pub speed: Option<f64>,
    /// Where the viewer is (the last segment asked for), in seconds of the file.
    pub viewer_at: f64,
    /// Seconds ready without a gap after the viewer: what they can play before waiting.
    pub ready_ahead: f64,
    /// All seconds made after the viewer, gaps or not: how far ahead the stream raced.
    pub made_ahead: f64,
    /// ffmpeg runs making the picture now, and how many of them are working (not waiting).
    pub runs: usize,
    pub runs_working: usize,
}

impl Rendition {
    /// A rendition whose folder may already hold segments from an earlier session.
    pub fn new(key: String, dir: PathBuf, spec: Spec) -> Self {
        let mut state = RenditionState::default();
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name == "init.mp4" {
                    state.init = true;
                } else if let Some(n) = name.strip_suffix(".m4s").and_then(|n| n.parse().ok()) {
                    state.done.insert(n);
                }
            }
        }
        Self {
            key,
            dir,
            spec: Mutex::new(spec),
            state: Mutex::new(state),
            changed: Notify::new(),
            users: AtomicUsize::new(0),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, RenditionState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn spec(&self) -> Spec {
        self.spec.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub fn is_video(&self) -> bool {
        matches!(self.spec().map, Map::Video { .. })
    }

    /// The file's stream this rendition is made from.
    pub fn stream_index(&self) -> u32 {
        match self.spec().map {
            Map::Video { index, .. } | Map::Audio { index, .. } | Map::Subtitle { index, .. } => index,
            Map::Attachments => 0,
        }
    }

    pub fn segment_path(&self, n: usize) -> PathBuf {
        self.dir.join(format!("{n}.m4s"))
    }

    pub fn init_path(&self) -> PathBuf {
        self.dir.join("init.mp4")
    }

    pub fn attach(&self) {
        self.users.fetch_add(1, Ordering::SeqCst);
    }

    /// One user fewer. With none left, the running ffmpeg stops; what was made stays on disk.
    /// Returns true when nobody uses it any more.
    pub fn detach(&self) -> bool {
        let left = self.users.fetch_sub(1, Ordering::SeqCst).saturating_sub(1);
        if left == 0 {
            self.lock().running.clear();
            self.changed.notify_waiters();
        }
        left == 0
    }

    pub fn users(&self) -> usize {
        self.users.load(Ordering::SeqCst)
    }

    fn unused(&self) -> bool {
        self.users() == 0
    }

    fn counters(&self) -> (u32, usize, f64, f64) {
        let state = self.lock();
        (state.runs, state.done.len(), state.made_seconds, state.spent_seconds)
    }

    /// Remove segments more than `behind` before the viewer and more than `ahead` past them, to
    /// keep the cache under its cap. Returns the bytes freed.
    pub fn prune(&self, behind: usize, ahead: usize) -> u64 {
        let mut freed = 0;
        let mut state = self.lock();
        let wanted = state.wanted;
        let running: Vec<usize> = state.running.iter().map(|r| r.next).collect();
        let drop: Vec<usize> = state
            .done
            .iter()
            .copied()
            .filter(|n| *n + behind < wanted || *n > wanted + ahead.max(1) && running.iter().all(|r| *n + 2 < *r))
            .collect();
        for n in drop {
            let path = self.segment_path(n);
            freed += std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            if std::fs::remove_file(&path).is_ok() {
                state.done.remove(&n);
            }
        }
        freed
    }

    /// The init segment, starting ffmpeg at segment `first` when nothing runs.
    pub async fn init(self: &Arc<Self>, first: usize) -> Result<PathBuf> {
        self.wait_for(first, true).await?;
        Ok(self.init_path())
    }

    /// Segment `n`, made if need be.
    pub async fn segment(self: &Arc<Self>, n: usize) -> Result<PathBuf> {
        if n >= self.spec().grid.len() {
            return Err(Error::NotFound);
        }
        self.wait_for(n, false).await?;
        Ok(self.segment_path(n))
    }

    async fn wait_for(self: &Arc<Self>, n: usize, init_only: bool) -> Result<()> {
        let deadline = Instant::now() + WAIT;
        // A viewer who must wait while the server has no room gets the segment with a cushion
        // behind it, as a player does after it runs dry: else every next segment comes just late.
        let hold = if init_only || self.lock().done.contains(&n) || self.spec().load.has_room() {
            n
        } else {
            let grid = &self.spec().grid;
            let mut m = n;
            let mut cushion = 0.0;
            while cushion < HOLD && m + 1 < grid.len() {
                m += 1;
                cushion += grid.duration_of(m);
            }
            m
        };
        let mut held_since: Option<Instant> = None;
        let ready = |state: &RenditionState, held_since: &mut Option<Instant>| {
            if init_only {
                return state.init;
            }
            if !state.done.contains(&n) {
                return false;
            }
            if hold == n || (n + 1..=hold).all(|m| state.done.contains(&m)) {
                return true;
            }
            held_since.get_or_insert_with(Instant::now).elapsed() >= HOLD_MAX
        };
        loop {
            if self.unused() {
                return Err(Error::NotFound);
            }
            let moved = {
                let mut state = self.lock();
                if let Some(error) = state.error.take() {
                    return Err(Error::Ffmpeg(error));
                }
                // The viewer is here now: the running ffmpeg may go on (or must wait).
                let moved = !init_only && state.wanted != n;
                if !init_only {
                    state.wanted = n;
                }
                if !ready(&state, &mut held_since) && (init_only || !state.done.contains(&n)) {
                    let near = if init_only {
                        !state.running.is_empty()
                    } else {
                        state.running.iter().any(|r| n >= r.next && n <= r.next + NEAR)
                    };
                    if !near {
                        self.spawn_run(&mut state, n);
                    }
                }
                moved
            };
            if moved {
                self.changed.notify_waiters();
            }
            // Listen first, then look, so a segment finished in between is not missed.
            let notified = self.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if ready(&self.lock(), &mut held_since) {
                return Ok(());
            }
            let mut left = deadline.saturating_duration_since(Instant::now());
            if let Some(since) = held_since {
                // Held: look again when the hold is up even if nothing else is made.
                left = left.min(HOLD_MAX.saturating_sub(since.elapsed()) + Duration::from_millis(5));
            }
            if left.is_zero() || tokio::time::timeout(left, notified).await.is_err() {
                return Err(Error::Timeout);
            }
        }
    }

    /// Start a new ffmpeg run at segment `n`. Earlier runs go on (filling in around), up to
    /// `max_runs`; past that, the one farthest from `n` stops. The new run is the one a viewer
    /// waits for: the others go to the background priority.
    fn spawn_run(self: &Arc<Self>, state: &mut RenditionState, n: usize) {
        let max_runs = self.spec().max_runs.max(1);
        while state.running.len() >= max_runs {
            let farthest = state
                .running
                .iter()
                .enumerate()
                .max_by_key(|(_, r)| r.next.abs_diff(n))
                .map(|(i, _)| i)
                .expect("not empty");
            state.running.remove(farthest);
        }
        for run in &state.running {
            if let Some(pid) = run.pid {
                background(pid);
            }
        }
        state.generation += 1;
        state.runs += 1;
        state.running.push(Run { id: state.generation, next: n, pid: None, waiting: false });
        let generation = state.generation;
        let rendition = self.clone();
        tokio::spawn(async move {
            let made_before = rendition.lock().done.len();
            let result = rendition.produce(generation, n).await;
            let mut state = rendition.lock();
            if let Some(i) = state.running.iter().position(|r| r.id == generation) {
                state.running.remove(i);
                if let Err(e) = result {
                    let made_nothing = state.done.len() == made_before;
                    let mut spec = rendition.spec.lock().unwrap_or_else(|p| p.into_inner());
                    match spec.fallback.take() {
                        // The hardware failed before anything came out: the same in software.
                        Some(software) if made_nothing => {
                            tracing::warn!(rendition = %rendition.key, error = %e, "hardware run failed; trying the processor");
                            spec.map = software;
                        }
                        _ => {
                            tracing::warn!(rendition = %rendition.key, error = %e, "a stream run failed");
                            state.error = Some(e.to_string());
                        }
                    }
                }
            }
            drop(state);
            rendition.changed.notify_waiters();
        });
    }

    /// One ffmpeg run from segment `start` on.
    async fn produce(self: &Arc<Self>, generation: u64, start: usize) -> Result<()> {
        std::fs::create_dir_all(&self.dir).map_err(|e| Error::Io(e.to_string()))?;
        let spec = self.spec();
        let grid = spec.grid.clone();
        let video = matches!(spec.map, Map::Video { .. });
        let job = command::Job {
            input: spec.input.clone(),
            start: (start > 0).then(|| grid.starts[start]),
            maps: vec![spec.map.clone()],
            output: Output::Stream { offset: TIMELINE_OFFSET },
        };
        let args = command::args(&job);
        tracing::debug!(rendition = %self.key, args = %args.join(" "), "starting ffmpeg");
        let started = Instant::now();
        let mut child = tokio::process::Command::new(&spec.ffmpeg)
            .args(&args)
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
        let mut split = Splitter::new(stdout);
        let mut current: Option<usize> = None;
        let mut buffer: Vec<u8> = Vec::new();
        let mut working = Duration::ZERO;
        let mut since = Instant::now();
        let stale = |r: &Rendition| r.unused() || !r.lock().running.iter().any(|run| run.id == generation);
        if let Some(run) = self.lock().running.iter_mut().find(|run| run.id == generation) {
            run.pid = child.id();
        }
        let _working = Working::new(&spec.load, spec.cost);
        loop {
            if stale(self) {
                return Ok(());
            }
            let piece = split.next().await.map_err(|e| Error::Ffmpeg(e.to_string()))?;
            match piece {
                Some(Piece::Init(bytes)) => {
                    let first = !self.lock().init;
                    if first {
                        write_atomic(&self.init_path(), &bytes)?;
                        self.lock().init = true;
                        self.changed.notify_waiters();
                    }
                }
                Some(Piece::Fragment { time, duration, bytes }) => {
                    let time = time - TIMELINE_OFFSET;
                    let segment_of =
                        |t: f64| if video { grid.segment_of_video(t) } else { grid.segment_at(t) }.min(grid.len() - 1);
                    let n = segment_of(time);
                    if n < start {
                        continue;
                    }
                    // Reached what another run made already: this run has filled its gap.
                    if current.is_none() && n > start && self.lock().done.contains(&n) {
                        return Ok(());
                    }
                    if current.is_some_and(|c| c != n) {
                        let finished = current.take().expect("checked");
                        working += since.elapsed();
                        self.record_speed(&grid, finished, working);
                        working = Duration::ZERO;
                        self.finish(generation, finished, &mut buffer).await?;
                        since = Instant::now();
                        if stale(self) {
                            return Ok(());
                        }
                    }
                    current = Some(n);
                    buffer.extend_from_slice(&bytes);
                    // This fragment ends where the next segment begins: the segment is whole now, not
                    // when the next fragment (a whole segment later) is written.
                    if duration > 0.0 && segment_of(time + duration) > n {
                        current = None;
                        working += since.elapsed();
                        self.record_speed(&grid, n, working);
                        working = Duration::ZERO;
                        self.finish(generation, n, &mut buffer).await?;
                        since = Instant::now();
                        if stale(self) {
                            return Ok(());
                        }
                    }
                }
                None => {
                    if let Some(finished) = current.take() {
                        self.finish(generation, finished, &mut buffer).await?;
                    }
                    break;
                }
            }
        }
        let status = child.wait().await.map_err(|e| Error::Ffmpeg(e.to_string()))?;
        let errors = errors.await.unwrap_or_default();
        if !status.success() && !stale(self) {
            let why =
                errors.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("ffmpeg stopped").trim().to_string();
            return Err(Error::Ffmpeg(why));
        }
        tracing::debug!(rendition = %self.key, seconds = started.elapsed().as_secs_f64(), "ffmpeg run ended");
        // Segments the grid has but the file never reached (a short last piece): mark them empty
        // so a request does not wait forever.
        if !stale(self) {
            let last = grid.len() - 1;
            let mut state = self.lock();
            for n in start..=last {
                if !state.done.contains(&n) && !self.segment_path(n).exists() {
                    let _ = std::fs::write(self.segment_path(n), []);
                    state.done.insert(n);
                }
            }
        }
        Ok(())
    }

    fn record_speed(&self, grid: &Grid, n: usize, spent: Duration) {
        let mut state = self.lock();
        state.made_seconds += grid.duration_of(n);
        state.spent_seconds += spent.as_secs_f64();
    }

    /// Write a finished segment, wake whoever waits for it, and wait while far enough ahead.
    async fn finish(&self, generation: u64, n: usize, buffer: &mut Vec<u8>) -> Result<()> {
        let already = self.lock().done.contains(&n);
        if !already {
            write_atomic(&self.segment_path(n), buffer)?;
        }
        buffer.clear();
        {
            let mut state = self.lock();
            state.done.insert(n);
            if let Some(run) = state.running.iter_mut().find(|r| r.id == generation) {
                run.next = n + 1;
            }
        }
        self.changed.notify_waiters();
        let spec = self.spec();
        // Throttle: wait until the viewer comes within `ahead` segments (further while the machine
        // has room). A run waiting here does not count as working.
        let mut waiting: Option<WaitingGuard> = None;
        loop {
            let notified = self.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let state = self.lock();
                // With room to spare, far ahead; without, only BUSY_AHEAD seconds: a stream that has that
                // much ready steps aside for the streams whose viewers need a segment sooner.
                let busy = ((BUSY_AHEAD / spec.grid.average()).ceil() as usize).clamp(2, spec.ahead.max(2));
                let ahead = if spec.load.has_room() { spec.ahead_idle.max(spec.ahead) } else { busy };
                let mine = state.running.iter().any(|r| r.id == generation);
                // The run serving the viewer is the one that makes what they need next (the nearest at or
                // after where they are; else the newest). While it is less than CUSHION segments ahead of
                // them, the other runs wait; past that all runs share the machine.
                let serving = state
                    .running
                    .iter()
                    .filter(|r| r.next >= state.wanted)
                    .min_by_key(|r| r.next - state.wanted)
                    .or_else(|| state.running.iter().max_by_key(|r| r.id))
                    .copied();
                let behind_newest =
                    serving.is_some_and(|r| r.id != generation && !r.waiting && r.next < state.wanted + CUSHION);
                if !mine || self.unused() || (n < state.wanted + ahead && !behind_newest) {
                    drop(state);
                    if waiting.is_some() {
                        self.set_waiting(generation, false);
                    }
                    return Ok(());
                }
            }
            if waiting.is_none() {
                waiting = Some(WaitingGuard::new(&spec.load, spec.cost));
                self.set_waiting(generation, true);
            }
            let _ = tokio::time::timeout(Duration::from_secs(2), notified).await;
        }
    }
}

/// One person watching one file.
pub struct Session {
    pub id: String,
    pub token: String,
    pub user_id: i64,
    pub item_id: i64,
    pub media_file_id: i64,
    pub path: PathBuf,
    pub decision: Decision,
    pub grid: Arc<Grid>,
    pub start: f64,
    pub duration: f64,
    pub master: String,
    /// The file's subtitle streams.
    pub subtitle_indexes: Vec<u32>,
    pub video: Option<Arc<Rendition>>,
    pub audio: Vec<Arc<Rendition>>,
    pub created: Instant,
    pub last_seen: Mutex<Instant>,
    pub position: Mutex<f64>,
    pub watched_marked: Mutex<bool>,
    /// What it costs the machine, in 1080p conversions (see `cost`).
    pub cost: f64,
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
        let (mut made, mut spent) = (0.0, 0.0);
        for r in self.video.iter().take(1) {
            let (runs, segments, m, s) = r.counters();
            c.ffmpeg_runs += runs;
            c.segments_made += segments;
            made += m;
            spent += s;
        }
        for r in &self.audio {
            let (runs, segments, _, _) = r.counters();
            c.ffmpeg_runs += runs;
            c.segments_made += segments;
        }
        c.speed = (spent > 0.0).then(|| made / spent);
        if let Some(v) = &self.video {
            let (at, ready, made, runs, working) = v.readiness();
            c.viewer_at = at;
            c.ready_ahead = ready;
            c.made_ahead = made;
            c.runs = runs;
            c.runs_working = working;
        }
        c
    }

    pub fn renditions(&self) -> impl Iterator<Item = &Arc<Rendition>> {
        self.video.iter().chain(self.audio.iter())
    }

    pub fn rendition_for(&self, video: bool, index: u32) -> Option<Arc<Rendition>> {
        if video {
            return self.video.clone();
        }
        self.audio.iter().find(|r| r.stream_index() == index).cloned()
    }

    /// The segment the session starts at.
    pub fn first_segment(&self) -> usize {
        self.grid.segment_at(self.start)
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("part");
    std::fs::write(&tmp, bytes).map_err(|e| Error::Io(e.to_string()))?;
    std::fs::rename(&tmp, path).map_err(|e| Error::Io(e.to_string()))?;
    Ok(())
}

impl Session {
    /// Whether the file has a subtitle stream with this index.
    pub fn decision_has_subtitle(&self, index: u32) -> bool {
        self.subtitle_indexes.contains(&index)
    }
}

/// A run that waits for its viewer is not working: counted off while it waits.
struct WaitingGuard(Arc<Load>, usize);

impl WaitingGuard {
    fn new(load: &Arc<Load>, cost: usize) -> Self {
        load.working.fetch_sub(cost, Ordering::SeqCst);
        WaitingGuard(load.clone(), cost)
    }
}

impl Drop for WaitingGuard {
    fn drop(&mut self) {
        self.0.working.fetch_add(self.1, Ordering::SeqCst);
    }
}

/// Lower a run's priority: it fills in around the viewer while another run serves them.
fn background(pid: u32) {
    #[cfg(unix)]
    // SAFETY: setpriority only changes the scheduling priority of the given process.
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, pid as libc::id_t, 10);
    }
    #[cfg(not(unix))]
    let _ = pid;
}

impl Rendition {
    /// How many ffmpeg runs have made this rendition.
    pub fn ffmpeg_runs(&self) -> u32 {
        self.lock().runs
    }
}

impl Rendition {
    /// Mark a run as waiting for its viewer (or working again), and let the others know.
    fn set_waiting(&self, run: u64, waiting: bool) {
        if let Some(r) = self.lock().running.iter_mut().find(|r| r.id == run) {
            r.waiting = waiting;
        }
        self.changed.notify_waiters();
    }
}

impl Rendition {
    /// Where the viewer is, what is ready for them without a gap, all that is made after them
    /// (seconds), and the runs going and working.
    pub fn readiness(&self) -> (f64, f64, f64, usize, usize) {
        let grid = self.spec().grid;
        let state = self.lock();
        let wanted = state.wanted.min(grid.len().saturating_sub(1));
        let mut ready = 0.0;
        let mut n = wanted + 1;
        while n < grid.len() && state.done.contains(&n) {
            ready += grid.duration_of(n);
            n += 1;
        }
        let made: f64 = state.done.range(wanted + 1..).map(|&n| grid.duration_of(n)).sum();
        let working = state.running.iter().filter(|r| !r.waiting).count();
        (grid.starts.get(wanted).copied().unwrap_or(0.0), ready, made, state.running.len(), working)
    }
}
