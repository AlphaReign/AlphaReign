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

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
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
/// How long a pause may last before the conversion behind it stops and its room is given back. It
/// starts again by itself when the viewer goes on.
const REST_AFTER: Duration = Duration::from_secs(120);
/// Seconds a stream prepares ahead of its viewer while the machine has no room to spare.
const BUSY_AHEAD: f64 = 30.0;
/// Seconds of work a run's speed is taken from.
const PACE_WINDOW: f64 = 20.0;
/// A short try: seconds of work a no takes, and seconds of film a yes takes (the first pieces of a
/// film are only a second long).
const EARLY_WINDOW: f64 = 5.0;
const EARLY_MEDIA: f64 = 3.0;
/// A run that has not made one segment in this time makes none.
const NOTHING_MADE: Duration = Duration::from_secs(60);

/// How fast one run makes its segments, over its last `PACE_WINDOW` seconds of work.
#[derive(Debug)]
struct Pace {
    started: Instant,
    /// Seconds of media and seconds of work, for each segment after the first (which has the opening
    /// of the file in it).
    pieces: std::collections::VecDeque<(f64, f64)>,
    first_made: bool,
}

impl Pace {
    fn new() -> Self {
        Pace { started: Instant::now(), pieces: Default::default(), first_made: false }
    }

    fn add(&mut self, media: f64, work: f64) {
        if !std::mem::replace(&mut self.first_made, true) {
            return;
        }
        self.pieces.push_back((media, work));
        let mut total: f64 = self.pieces.iter().map(|p| p.1).sum();
        while let Some(front) = self.pieces.front().filter(|p| total - p.1 >= PACE_WINDOW) {
            total -= front.1;
            self.pieces.pop_front();
        }
    }

    /// Media seconds made per second of work; None while it is too early to say.
    fn speed(&self) -> Option<f64> {
        if !self.first_made {
            return (self.started.elapsed() >= NOTHING_MADE).then_some(0.0);
        }
        let (media, work) = self.pieces.iter().fold((0.0, 0.0), |sum, p| (sum.0 + p.0, sum.1 + p.1));
        (work >= PACE_WINDOW).then_some(media / work)
    }

    /// The same for a short try, from little work: `keeps_up` is the speed that is enough.
    fn early(&self, keeps_up: f64) -> Option<f64> {
        let (media, work) = self.pieces.iter().fold((0.0, 0.0), |sum, p| (sum.0 + p.0, sum.1 + p.1));
        let enough = media >= EARLY_MEDIA && media >= keeps_up * work;
        (enough || work >= EARLY_WINDOW).then(|| media / work.max(0.001))
    }
}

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
    /// How fast the runs are, by their number.
    paces: HashMap<u64, Pace>,
    /// The server cannot make this as fast as it is watched: nothing more is made.
    too_slow: bool,
    /// The last segment asked for (most recent viewer, fallback when `viewers` is empty).
    wanted: usize,
    /// Each active session's current segment index, so shared renditions never thrash or prune one another.
    viewers: HashMap<String, usize>,
    /// Most recent fatal error and the generation that produced it, visible to all concurrent waiters.
    error: Option<(u64, String)>,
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
            Map::SubtitleFile { .. } | Map::Joined { .. } | Map::Attachments => 0,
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
        self.detach_viewer(None)
    }

    pub fn detach_viewer(&self, viewer: Option<&str>) -> bool {
        if let Some(v) = viewer {
            self.lock().viewers.remove(v);
        }
        let left = self.users.fetch_sub(1, Ordering::SeqCst).saturating_sub(1);
        if left == 0 {
            let mut state = self.lock();
            state.running.clear();
            state.viewers.clear();
            drop(state);
            self.changed.notify_waiters();
        }
        left == 0
    }

    /// Stop the runs, as nobody watches for now. The next request starts one again.
    pub fn rest(&self) {
        let stopped = !std::mem::take(&mut self.lock().running).is_empty();
        if stopped {
            tracing::debug!(rendition = %self.key, "every viewer has paused for a while: ffmpeg stops");
            self.changed.notify_waiters();
        }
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

    /// Remove segments more than `behind` before every viewer and more than `ahead` past every
    /// viewer, to keep the cache under its cap. Returns the bytes freed.
    pub fn prune(&self, behind: usize, ahead: usize) -> u64 {
        let mut freed = 0;
        let mut state = self.lock();
        let positions: Vec<usize> =
            if state.viewers.is_empty() { vec![state.wanted] } else { state.viewers.values().copied().collect() };
        let running: Vec<usize> = state.running.iter().map(|r| r.next).collect();
        let ahead_cap = ahead.max(1);
        let drop: Vec<usize> = state
            .done
            .iter()
            .copied()
            .filter(|n| {
                let needed_by_viewer = positions.iter().any(|w| *n + behind >= *w && *n <= *w + ahead_cap);
                let near_runner = running.iter().any(|r| *n + 2 >= *r && *n <= *r + 2);
                !needed_by_viewer && !near_runner
            })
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
        self.init_for("", first).await
    }

    pub async fn init_for(self: &Arc<Self>, viewer: &str, first: usize) -> Result<PathBuf> {
        self.wait_for(viewer, first, true).await?;
        Ok(self.init_path())
    }

    /// Segment `n`, made if need be.
    pub async fn segment(self: &Arc<Self>, n: usize) -> Result<PathBuf> {
        self.segment_for("", n).await
    }

    pub async fn segment_for(self: &Arc<Self>, viewer: &str, n: usize) -> Result<PathBuf> {
        if n >= self.spec().grid.len() {
            return Err(Error::NotFound);
        }
        self.wait_for(viewer, n, false).await?;
        Ok(self.segment_path(n))
    }

    async fn wait_for(self: &Arc<Self>, viewer: &str, n: usize, init_only: bool) -> Result<()> {
        let deadline = Instant::now() + WAIT;
        let ready = |state: &RenditionState| if init_only { state.init } else { state.done.contains(&n) };
        let observed_gen = self.lock().generation;
        // The run this request started. When that one fails the answer is known, whatever else runs.
        let mut mine: Option<u64> = None;
        let failed = |state: &RenditionState, mine: Option<u64>| {
            let (failed_gen, err) = state.error.as_ref()?;
            let told = mine == Some(*failed_gen) || (*failed_gen > observed_gen && state.running.is_empty());
            told.then(|| Error::Ffmpeg(err.clone()))
        };
        let failed =
            |state: &RenditionState, mine| if state.too_slow { Some(Error::TooSlow) } else { failed(state, mine) };
        loop {
            if self.unused() {
                return Err(Error::NotFound);
            }
            let moved = {
                let mut state = self.lock();
                if ready(&state) {
                    if !init_only {
                        state.wanted = n;
                        state.viewers.insert(viewer.to_string(), n);
                    }
                    return Ok(());
                }
                if let Some(error) = failed(&state, mine) {
                    return Err(error);
                }
                // The viewer is here now: the running ffmpeg may go on (or must wait).
                let prev = if viewer.is_empty() { Some(state.wanted) } else { state.viewers.get(viewer).copied() };
                let moved = !init_only && prev != Some(n);
                if !init_only {
                    state.wanted = n;
                    state.viewers.insert(viewer.to_string(), n);
                }
                let near = if init_only {
                    !state.running.is_empty()
                } else {
                    state.running.iter().any(|r| n >= r.next && n <= r.next + NEAR)
                };
                if !near {
                    state.error = None;
                    self.spawn_run(&mut state, n);
                    mine = Some(state.generation);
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
            {
                let state = self.lock();
                if ready(&state) {
                    return Ok(());
                }
                if let Some(error) = failed(&state, mine) {
                    return Err(error);
                }
            }
            let left = deadline.saturating_duration_since(Instant::now());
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
        let mut evicted = false;
        while state.running.len() >= max_runs {
            let farthest = state
                .running
                .iter()
                .enumerate()
                .max_by_key(|(_, r)| r.next.abs_diff(n))
                .map(|(i, _)| i)
                .expect("not empty");
            state.running.remove(farthest);
            evicted = true;
        }
        if evicted {
            self.changed.notify_waiters();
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
        state.paces.retain(|id, _| state.running.iter().any(|r| r.id == *id));
        state.paces.insert(generation, Pace::new());
        let rendition = self.clone();
        tokio::spawn(async move {
            let made_this_run = Arc::new(AtomicUsize::new(0));
            let result = rendition.produce(generation, n, made_this_run.clone()).await;
            let mut state = rendition.lock();
            if let Some(i) = state.running.iter().position(|r| r.id == generation) {
                state.running.remove(i);
                if let Err(e) = result {
                    let made_nothing = made_this_run.load(Ordering::SeqCst) == 0;
                    let mut spec = rendition.spec.lock().unwrap_or_else(|p| p.into_inner());
                    // Taken only when it is used: a run that made something first leaves it for later.
                    let software = if made_nothing { spec.fallback.take() } else { None };
                    match software {
                        // The hardware failed before making a segment: replace with software and
                        // discard any hardware init.mp4 so headers match the software encoder. Other
                        // hardware runs stop: their segments would not go with the new header.
                        Some(software) => {
                            state.running.clear();
                            tracing::warn!(rendition = %rendition.key, error = %e, "hardware run failed; trying the processor");
                            spec.map = software;
                            state.init = false;
                            let _ = std::fs::remove_file(rendition.init_path());
                            for old in std::mem::take(&mut state.done) {
                                let _ = std::fs::remove_file(rendition.segment_path(old));
                            }
                        }
                        _ => {
                            tracing::warn!(rendition = %rendition.key, error = %e, "a stream run failed");
                            state.error = Some((generation, e.to_string()));
                        }
                    }
                }
            }
            drop(state);
            rendition.changed.notify_waiters();
        });
    }

    /// One ffmpeg run from segment `start` on.
    async fn produce(self: &Arc<Self>, generation: u64, start: usize, made_this_run: Arc<AtomicUsize>) -> Result<()> {
        std::fs::create_dir_all(&self.dir).map_err(|e| Error::Io(e.to_string()))?;
        let spec = self.spec();
        let grid = spec.grid.clone();
        let video = matches!(spec.map, Map::Video { .. });
        let job = command::Job {
            input: spec.input.clone(),
            start: (start > 0).then(|| grid.starts[start]),
            length: None,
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
        let mut pending_init: Option<Vec<u8>> = None;
        let mut last_end: f64 = 0.0;
        let mut working = Duration::ZERO;
        let mut since = Instant::now();
        let stale = |r: &Rendition| r.unused() || !r.lock().running.iter().any(|run| run.id == generation);
        if let Some(run) = self.lock().running.iter_mut().find(|run| run.id == generation) {
            run.pid = child.id();
        }
        struct PidGuard<'a> {
            rendition: &'a Rendition,
            generation: u64,
        }
        impl Drop for PidGuard<'_> {
            fn drop(&mut self) {
                if let Some(run) = self.rendition.lock().running.iter_mut().find(|r| r.id == self.generation) {
                    run.pid = None;
                }
            }
        }
        let _pid_guard = PidGuard { rendition: self, generation };
        let _working = Working::new(&spec.load, spec.cost);
        loop {
            let wait_stale = async {
                loop {
                    let notified = self.changed.notified();
                    if stale(self) {
                        return;
                    }
                    notified.await;
                }
            };
            let piece = tokio::select! {
                biased;
                _ = wait_stale => {
                    let _ = child.start_kill();
                    return Ok(());
                }
                res = split.next() => res.map_err(|e| Error::Ffmpeg(e.to_string()))?,
            };
            match piece {
                Some(Piece::Init(bytes)) => {
                    if !self.lock().init {
                        pending_init = Some(bytes);
                    }
                }
                Some(Piece::Fragment { time, duration, bytes }) => {
                    if let Some(init) = pending_init.take()
                        && !self.lock().init
                    {
                        write_atomic(&self.init_path(), &init)?;
                        self.lock().init = true;
                        self.changed.notify_waiters();
                    }
                    let time = time - TIMELINE_OFFSET;
                    last_end = last_end.max(time + duration.max(0.0));
                    // `fmp4` reports presentation time (tfdt + first sample composition offset);
                    // allow a few milliseconds for container timescale rounding on video cuts, and
                    // keep up to 40 ms of audio pre-roll at the seek target so opening audio is not lost.
                    let segment_of = |t: f64| {
                        let adjusted = if video {
                            t + 0.015
                        } else if start > 0 && t + 0.040 >= grid.starts[start] && t < grid.starts[start] {
                            grid.starts[start]
                        } else {
                            t
                        };
                        grid.segment_at(adjusted).min(grid.len() - 1)
                    };
                    let n = segment_of(time);
                    if n < start {
                        continue;
                    }
                    // Reached what another run made already: this run has filled its gap.
                    if current.is_none() && n > start && self.lock().done.contains(&n) {
                        let _ = child.start_kill();
                        return Ok(());
                    }
                    if current.is_some_and(|c| c != n) {
                        let finished = current.take().expect("checked");
                        working += since.elapsed();
                        self.record_speed(generation, &grid, finished, working);
                        working = Duration::ZERO;
                        made_this_run.fetch_add(1, Ordering::SeqCst);
                        self.finish(generation, finished, &mut buffer).await?;
                        since = Instant::now();
                        if stale(self) || self.lock().done.contains(&n) {
                            let _ = child.start_kill();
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
                        self.record_speed(generation, &grid, n, working);
                        working = Duration::ZERO;
                        made_this_run.fetch_add(1, Ordering::SeqCst);
                        self.finish(generation, n, &mut buffer).await?;
                        since = Instant::now();
                        if stale(self) || (n + 1 < grid.len() && self.lock().done.contains(&(n + 1))) {
                            let _ = child.start_kill();
                            return Ok(());
                        }
                    }
                }
                None => {
                    if let Some(finished) = current.take() {
                        made_this_run.fetch_add(1, Ordering::SeqCst);
                        self.finish(generation, finished, &mut buffer).await?;
                    }
                    break;
                }
            }
        }
        // Clear `run.pid` before reaping the child so `background()` can never signal a recycled PID.
        drop(_pid_guard);
        let status = child.wait().await.map_err(|e| Error::Ffmpeg(e.to_string()))?;
        let errors = errors.await.unwrap_or_default();
        if !status.success() && !stale(self) {
            let why =
                errors.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("ffmpeg stopped").trim().to_string();
            return Err(Error::Ffmpeg(why));
        }
        tracing::debug!(rendition = %self.key, seconds = started.elapsed().as_secs_f64(), "ffmpeg run ended");
        // Segments the grid has but the file never reached (a short last piece): mark them empty
        // only when ffmpeg actually reached near the end of the file, so a truncated read does not
        // poison the cache with 0-byte segments.
        if !stale(self) {
            let last = grid.len() - 1;
            // A sound track may end long before the picture: ffmpeg has nothing to complain about then.
            let near_end = errors.trim().is_empty() || grid.end <= 10.0 || last_end + 15.0 >= grid.end || start == last;
            if !near_end && made_this_run.load(Ordering::SeqCst) == 0 {
                return Err(Error::Ffmpeg("ffmpeg stopped before producing any segments".into()));
            }
            if near_end {
                let mut state = self.lock();
                for n in start..=last {
                    if !state.done.contains(&n) && !self.segment_path(n).exists() {
                        let _ = std::fs::write(self.segment_path(n), []);
                        state.done.insert(n);
                    }
                }
            }
        }
        Ok(())
    }

    /// How fast it is made now, all its runs together; None when nothing is made, or too early to say.
    pub fn speed_now(&self) -> Option<f64> {
        let state = self.lock();
        if state.running.is_empty() {
            return None;
        }
        state.running.iter().map(|r| state.paces.get(&r.id)?.speed()).sum()
    }

    /// The same for a short try, which has one run: `keeps_up` is the speed that is enough.
    pub fn early_speed(&self, keeps_up: f64) -> Option<f64> {
        let state = self.lock();
        state.paces.get(&state.running.last()?.id)?.early(keeps_up)
    }

    /// Whether anything makes it at this moment.
    pub fn is_made_now(&self) -> bool {
        !self.lock().running.is_empty()
    }

    /// Seconds made without a gap from this place on.
    pub fn ready_from(&self, position: f64) -> f64 {
        let grid = self.spec().grid;
        let state = self.lock();
        let mut n = grid.segment_at(position);
        let mut end = position;
        while n < grid.len() && state.done.contains(&n) {
            end = grid.starts[n] + grid.duration_of(n);
            n += 1;
        }
        if n >= grid.len() { f64::INFINITY } else { (end - position).max(0.0) }
    }

    /// Stop making it: whoever asks for a segment that is not there is told `Error::TooSlow`.
    pub fn give_up(&self) {
        let mut state = self.lock();
        state.too_slow = true;
        state.running.clear();
        drop(state);
        self.changed.notify_waiters();
    }

    pub fn gave_up(&self) -> bool {
        self.lock().too_slow
    }

    fn record_speed(&self, generation: u64, grid: &Grid, n: usize, spent: Duration) {
        let mut state = self.lock();
        if let Some(pace) = state.paces.get_mut(&generation) {
            pace.add(grid.duration_of(n), spent.as_secs_f64());
        }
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
                // Track whichever active viewer this run is feeding (the furthest viewer at or before `n + 1 + NEAR`,
                // falling back to `state.wanted`).
                let target_wanted = state
                    .viewers
                    .values()
                    .copied()
                    // A viewer a little further on waits for this run too (see `NEAR`).
                    .filter(|&w| w <= n + 1 + NEAR)
                    .max()
                    .or_else(|| state.viewers.values().copied().min())
                    .unwrap_or(state.wanted);
                // The run serving that viewer is the one that makes what they need next.
                let serving = state
                    .running
                    .iter()
                    .filter(|r| r.next >= target_wanted)
                    .min_by_key(|r| r.next - target_wanted)
                    .or_else(|| state.running.iter().max_by_key(|r| r.id))
                    .copied();
                let behind_newest =
                    serving.is_some_and(|r| r.id != generation && !r.waiting && r.next < target_wanted + CUSHION);
                if !mine || self.unused() || (n < target_wanted + ahead && !behind_newest) {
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
    pub start_time: f64,
    pub duration: f64,
    pub master: String,
    /// The file's subtitle streams.
    pub subtitle_indexes: Vec<u32>,
    /// The file's embedded font attachments `(stream_index, safe_filename)`.
    pub fonts: Vec<(u32, String)>,
    pub video: Option<Arc<Rendition>>,
    pub audio: Vec<Arc<Rendition>>,
    pub created: Instant,
    pub last_seen: Mutex<Instant>,
    /// Since when the viewer has it paused.
    pub paused: Mutex<Option<Instant>>,
    pub position: Mutex<f64>,
    /// Where it was when the item was marked as watched.
    pub watched_marked: Mutex<Option<f64>>,
    /// The last report said that the viewer is through with it.
    pub done: std::sync::atomic::AtomicBool,
    /// What it costs the machine, in 1080p conversions (see `cost`).
    pub cost: f64,
    /// The pixels of the source when it is Dolby Vision larger than 1080p on a machine that may not
    /// keep up with it.
    pub large_dovi: Option<u64>,
    pub viewer: crate::plays::Viewer,
    pub record: Mutex<crate::plays::Record>,
    /// A stream that fails is asked for again and again: the log says it once.
    pub failure_logged: std::sync::atomic::AtomicBool,
    /// It played for a minute, and what that says about the device was noted.
    pub settled: std::sync::atomic::AtomicBool,
    pub marks: Vec<crate::skips::Mark>,
    /// What the line and the server do for it.
    pub meter: Arc<crate::line::Meter>,
    /// Bits a second of what is sent, as the file or the conversion says it; 0 when that is not known.
    pub bits: u64,
    /// Since when a larger picture takes its place: it gives what is made until that one has arrived.
    pub leaving: Mutex<Option<Instant>>,
    /// The session whose place this one takes, until its own picture has arrived.
    pub replaces: Mutex<Option<String>>,
}

impl Session {
    pub fn leaving_for(&self) -> Option<Duration> {
        self.leaving.lock().unwrap_or_else(|p| p.into_inner()).map(|since| since.elapsed())
    }

    pub fn is_leaving(&self) -> bool {
        self.leaving_for().is_some()
    }

    /// The player has a piece of its picture, or says that it plays.
    pub fn has_arrived(&self) -> bool {
        self.meter.has_picture() || *self.position.lock().unwrap_or_else(|p| p.into_inner()) > self.start + 1.0
    }

    /// What held it up, when it stalled at `at` or where it was last.
    pub fn limit(&self, at: Option<f64>) -> crate::line::Limit {
        let at = at.unwrap_or_else(|| *self.position.lock().unwrap_or_else(|p| p.into_inner()));
        let gave_up = self.video.as_ref().is_some_and(|v| v.gave_up());
        self.meter.limit(at, self.bits, gave_up, Instant::now())
    }

    /// The hardware its picture is made with; None when nothing is converted.
    pub fn hardware(&self) -> Option<String> {
        match self.video.as_ref()?.spec().map {
            Map::Video { op: crate::command::VideoOp::Encode(e), .. } => Some(e.hardware.name().to_string()),
            _ => None,
        }
    }

    pub fn touch(&self) {
        *self.last_seen.lock().unwrap_or_else(|p| p.into_inner()) = Instant::now();
    }

    pub fn is_paused(&self) -> bool {
        self.paused_for().is_some()
    }

    pub fn set_paused(&self, paused: bool) {
        let mut since = self.paused.lock().unwrap_or_else(|p| p.into_inner());
        *since = if paused { since.or_else(|| Some(Instant::now())) } else { None };
    }

    pub fn paused_for(&self) -> Option<Duration> {
        self.paused.lock().unwrap_or_else(|p| p.into_inner()).map(|since| since.elapsed())
    }

    /// Paused for long enough that nothing is made for it and it holds no room: someone who went
    /// to answer the door keeps their place, someone who went to bed does not keep others out. The same for one
    /// whose place a larger picture takes.
    pub fn is_resting(&self) -> bool {
        self.is_leaving() || self.paused_for().is_some_and(|time| time > REST_AFTER)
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
        c.speed = (spent > 0.0).then_some(made / spent);
        if let Some(v) = &self.video {
            let (at, ready, made, runs, working) = v.readiness_for(Some(&self.id));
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

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("out");
    let tmp = path.with_file_name(format!(".{name}.{seq}.part"));
    std::fs::write(&tmp, bytes).map_err(|e| Error::Io(e.to_string()))?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(Error::Io(e.to_string()));
    }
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
        self.readiness_for(None)
    }

    pub fn readiness_for(&self, viewer: Option<&str>) -> (f64, f64, f64, usize, usize) {
        let grid = self.spec().grid;
        let state = self.lock();
        let raw_wanted = viewer.and_then(|v| state.viewers.get(v).copied()).unwrap_or(state.wanted);
        let wanted = raw_wanted.min(grid.len().saturating_sub(1));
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

#[cfg(test)]
mod pace_tests {
    use super::*;

    #[test]
    fn the_speed_of_a_run_is_that_of_its_last_seconds_of_work() {
        let mut pace = Pace::new();
        assert_eq!(pace.speed(), None);
        // Opening a large file on a slow disk is in the first segment, and says nothing.
        pace.add(3.0, 19.0);
        for _ in 0..4 {
            pace.add(3.0, 4.0);
            assert_eq!(pace.speed(), None, "too early");
        }
        pace.add(3.0, 4.0);
        assert_eq!(pace.speed(), Some(0.75));
        // An easier part: what was slow before is forgotten.
        for _ in 0..30 {
            pace.add(3.0, 1.0);
        }
        assert!(pace.speed().unwrap() > 2.5);
        // A short try: a yes after one piece, a no after a few seconds of work.
        let mut slow = Pace::new();
        slow.add(3.0, 9.0);
        assert_eq!(slow.early(0.95), None, "the first piece says nothing");
        slow.add(3.0, 4.0);
        assert_eq!(slow.early(0.95), None);
        slow.add(3.0, 4.0);
        assert_eq!(slow.early(0.95), Some(0.75));
        let mut fast = Pace::new();
        fast.add(3.0, 9.0);
        fast.add(1.0, 0.5);
        assert_eq!(fast.early(0.95), None, "one second of film is too little");
        fast.add(2.0, 1.5);
        assert_eq!(fast.early(0.95), Some(1.5));
        let stuck = Pace { started: Instant::now() - NOTHING_MADE, ..Pace::new() };
        assert_eq!(stuck.speed(), Some(0.0));
    }
}
