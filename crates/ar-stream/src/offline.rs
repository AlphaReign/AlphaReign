//! Preparing media files for offline watching on a device, and recording plays that happened
//! while the device was away from the server.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use ar_db::rusqlite::{OptionalExtension, params};

use tokio::io::{AsyncBufReadExt, AsyncReadExt};

use crate::command::{
    self, AudioOp, Container, Hardware, Job, Map, Output, SubtitleFormat, VideoCodec, VideoEncode, VideoOp,
};
use crate::facts::{self, MediaFacts};
use crate::plan::{self, AudioSupport, Choice, Decision, Method, Profile};
use crate::{Error, Result, Streaming, Track, Tracks, fingerprint, quality_height};

/// Background job that converts or repackages an item's media file into an offline MP4.
pub const JOB_PREPARE_OFFLINE: &str = "prepare_offline_download";

/// Audio codecs that play reliably inside an `.mp4` file across Apple, Windows and Android.
const MP4_AUDIO: &[&str] = &["aac", "ac3", "eac3", "mp3", "alac"];

/// What a device gets when it downloads an item for offline playback.
#[derive(Debug, Clone)]
pub struct OfflineInspection {
    pub media_file_id: i64,
    pub source_path: PathBuf,
    pub method: &'static str,
    pub container: String,
    /// None when the source file itself can be sent directly.
    pub prepared_key: Option<String>,
    /// Known immediately for direct files and already-made conversions.
    pub size_bytes: Option<i64>,
    pub decision: Decision,
    pub duration: f64,
    pub tracks: Tracks,
    pub fonts: Vec<String>,
    pub chapters: Vec<facts::Chapter>,
    pub marks: Vec<crate::skips::Mark>,
    /// What making it costs, in 1080p conversions.
    pub(crate) cost: f64,
    /// About how large it becomes, in bytes.
    pub(crate) estimate: u64,
    pub(crate) maps: Vec<Map>,
    pub(crate) fallback_maps: Option<Vec<Map>>,
}

/// One offline viewing sitting reported when a device reconnects.
#[derive(Debug, Clone)]
pub struct OfflinePlayRecord {
    pub event_id: String,
    pub user_id: i64,
    pub item_id: i64,
    pub started_at: i64,
    pub ended_at: i64,
    pub seconds: i64,
    pub from_position: f64,
    pub to_position: f64,
    pub duration: Option<f64>,
    pub finished: bool,
    pub device_id: Option<i64>,
    pub device: String,
    pub remote: bool,
    pub method: String,
}

/// Marks an item as actively read for an offline preparation or download transfer so background
/// library conversions and just-in-time sweeps leave its source file untouched.
pub struct ActiveItemGuard {
    streaming: Streaming,
    item_id: i64,
}

impl Drop for ActiveItemGuard {
    fn drop(&mut self) {
        let mut map = self.streaming.inner.active_offline.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(count) = map.get_mut(&self.item_id) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                map.remove(&self.item_id);
            }
        }
    }
}

/// A file a device can fetch now.
#[derive(Debug, Clone)]
pub struct OfflineFile {
    pub media_file_id: i64,
    /// None when it is the file of the library itself.
    pub prepared_key: Option<String>,
    pub path: PathBuf,
    pub size_bytes: i64,
    pub method: &'static str,
    pub container: String,
}

/// The download being prepared now.
#[derive(Debug, Clone)]
pub struct Preparing {
    pub key: String,
    /// The unfinished file.
    pub working: PathBuf,
    /// What it costs while it works, in 1080p conversions.
    pub cost: f64,
    /// It waits: people who watch need the machine.
    pub paused: bool,
}

/// How often a preparation looks whether it has to step aside.
const LOOK: Duration = Duration::from_millis(500);

const GB: u64 = 1024 * 1024 * 1024;

/// Whether a file of `bytes` may be made beside the `used` ones: within the limit (alone it may be
/// larger), and never so that less than the reserve stays free on the disk.
fn fits(bytes: u64, used: u64, limit: u64, free: u64, reserve: u64) -> bool {
    (used == 0 || used.saturating_add(bytes) <= limit) && free.saturating_sub(bytes) >= reserve && free > bytes
}

/// Whether a preparation has to step aside now; asked again and again while it runs.
pub(crate) type StepAside<'a> = &'a (dyn Fn() -> bool + Send + Sync);

fn mp4_profile(profile: &Profile) -> Profile {
    let mut out = profile.clone();
    out.containers = vec!["mp4".into()];
    out.max_bitrate = 0;
    out.audio.retain(|a| MP4_AUDIO.contains(&a.codec.as_str()));
    if !out.audio.iter().any(|a| a.codec == "aac") {
        out.audio.push(AudioSupport { codec: "aac".into(), max_channels: Some(2), atmos: false });
    }
    out
}

fn build_tracks(facts: &MediaFacts, audio_plans: &std::collections::HashMap<u32, plan::StreamPlan>) -> Tracks {
    Tracks {
        audio: facts
            .audio()
            .map(|a| Track {
                index: a.index,
                kind: crate::chosen::kind(a),
                language: a.language.clone(),
                title: a.title.clone(),
                codec: a.codec.clone(),
                channels: a.channels,
                default: a.default,
                forced: a.forced,
                atmos: a.atmos,
                plan: audio_plans.get(&a.index).cloned(),
            })
            .collect(),
        subtitles: facts
            .subtitles()
            .map(|s| Track {
                index: s.index,
                kind: crate::chosen::kind(s),
                language: s.language.clone(),
                title: s.title.clone(),
                codec: s.codec.clone(),
                channels: None,
                default: s.default,
                forced: s.forced,
                atmos: false,
                plan: None,
            })
            .collect(),
    }
}

/// Try these ways of making a file one after another until one works, all together within `limit`.
/// The time it steps aside for people who watch does not count.
async fn make_file(
    ffmpeg: &Path,
    ways: Vec<Job>,
    working: &Path,
    limit: Duration,
    step_aside: StepAside<'_>,
    stop: &std::sync::atomic::AtomicBool,
) -> Result<()> {
    let mut left = limit;
    let mut result = Err(Error::Ffmpeg("there was nothing to make".into()));
    for job in &ways {
        let _ = std::fs::remove_file(working);
        result =
            run_ffmpeg(ffmpeg, &command::args(job), &mut left, step_aside, &Arc::default(), stop).await.map(|_| ());
        match &result {
            Ok(()) => return Ok(()),
            Err(Error::Timeout) => return Err(Error::TooLong(limit)),
            // ffmpeg itself does not start: the next way would not either.
            Err(Error::Tool(_) | Error::Stopped | Error::Killed(_)) => return result,
            Err(_) => {}
        }
    }
    result
}

/// Run ffmpeg to its end, for at most the time that is `left`, and take what it used from it. It runs
/// at the lowest priority, and stands still while `step_aside` says so. `done` tells how many
/// microseconds of film are made. Returns what it complained about.
pub(crate) async fn run_ffmpeg(
    ffmpeg: &Path,
    args: &[String],
    left: &mut Duration,
    step_aside: StepAside<'_>,
    done: &Arc<AtomicU64>,
    stop: &std::sync::atomic::AtomicBool,
) -> Result<String> {
    run_fed(ffmpeg, args, left, step_aside, done, None, stop).await
}

/// What ffmpeg reads, written from another thread. It ends when the writing side is dropped.
pub(crate) type Source = tokio::sync::mpsc::Receiver<Vec<u8>>;

pub(crate) struct Pipe(tokio::sync::mpsc::Sender<Vec<u8>>, Vec<u8>);

/// A pipe into ffmpeg for a thread that may wait. Writing fails when ffmpeg has ended.
pub(crate) fn pipe() -> (Pipe, Source) {
    let (into, from) = tokio::sync::mpsc::channel(4);
    (Pipe(into, Vec::new()), from)
}

impl std::io::Write for Pipe {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.1.extend_from_slice(bytes);
        if self.1.len() >= 1 << 18 {
            self.flush()?;
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if self.1.is_empty() {
            return Ok(());
        }
        let gone = |_| std::io::Error::from(std::io::ErrorKind::BrokenPipe);
        self.0.blocking_send(std::mem::take(&mut self.1)).map_err(gone)
    }
}

/// The same with something to read at its standard input.
pub(crate) async fn run_fed(
    ffmpeg: &Path,
    args: &[String],
    left: &mut Duration,
    step_aside: StepAside<'_>,
    done: &Arc<AtomicU64>,
    source: Option<Source>,
    stop: &std::sync::atomic::AtomicBool,
) -> Result<String> {
    while step_aside() {
        if stop.load(Ordering::Relaxed) {
            return Err(Error::Stopped);
        }
        tokio::time::sleep(LOOK).await;
    }
    if stop.load(Ordering::Relaxed) {
        return Err(Error::Stopped);
    }
    let mut command = tokio::process::Command::new(ffmpeg);
    command
        .args(["-progress", "pipe:1", "-nostats"])
        .args(args)
        .stdin(if source.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    lowest_priority(&mut command);
    let mut child = command.spawn().map_err(|e| Error::Tool(format!("ffmpeg could not be started: {e}")))?;
    if let (Some(mut source), Some(mut stdin)) = (source, child.stdin.take()) {
        tokio::spawn(async move {
            while let Some(bytes) = source.recv().await {
                if tokio::io::AsyncWriteExt::write_all(&mut stdin, &bytes).await.is_err() {
                    return;
                }
            }
        });
    }
    let progress = child.stdout.take().map(|stdout| {
        let done = done.clone();
        tokio::spawn(async move {
            let mut lines = tokio::io::BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(at) = line.strip_prefix("out_time_us=").and_then(|t| t.trim().parse().ok()) {
                    done.store(at, Ordering::Relaxed);
                }
            }
        })
    });
    let mut stderr = child.stderr.take();
    let errors = tokio::spawn(async move {
        let mut text = Vec::new();
        if let Some(stderr) = stderr.as_mut() {
            let _ = stderr.read_to_end(&mut text).await;
        }
        String::from_utf8_lossy(&text).into_owned()
    });
    let mut paused = false;
    let status = loop {
        let since = Instant::now();
        let ended = tokio::time::timeout(LOOK.min(*left), child.wait()).await;
        if !paused {
            *left = left.saturating_sub(since.elapsed());
        }
        if let Ok(status) = ended {
            break status.map_err(|e| Error::Io(e.to_string()))?;
        }
        if stop.load(Ordering::Relaxed) {
            if paused {
                let _ = stand_still(&child, false);
            }
            let _ = child.kill().await;
            return Err(Error::Stopped);
        }
        if left.is_zero() {
            if paused {
                let _ = stand_still(&child, false);
            }
            let _ = child.kill().await;
            return Err(Error::Timeout);
        }
        let wanted = step_aside();
        if wanted != paused && stand_still(&child, wanted) {
            paused = wanted;
        }
    };
    let errors = errors.await.unwrap_or_default();
    // Its last line says how far it came. On a busy machine ffmpeg is gone before that is read.
    if let Some(progress) = progress {
        let _ = progress.await;
    }
    if status.success() {
        return Ok(errors);
    }
    // ffmpeg ends with 255 when it was told to stop.
    #[cfg(unix)]
    let told = std::os::unix::process::ExitStatusExt::signal(&status) == Some(libc::SIGTERM);
    #[cfg(not(unix))]
    let told = false;
    if told || status.code() == Some(255) || stop.load(Ordering::Relaxed) {
        return Err(Error::Stopped);
    }
    if let Some(how) = ar_db::ended::not_by_itself(&status) {
        return Err(Error::ended("ffmpeg", &how));
    }
    let why = errors.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("offline conversion failed");
    Err(Error::Ffmpeg(why.trim().to_string()))
}

/// Everything else on the machine goes before it.
pub(crate) fn lowest_priority(command: &mut tokio::process::Command) {
    #[cfg(unix)]
    // SAFETY: between fork and exec only setpriority runs, for the new process itself; it takes no
    // lock and allocates nothing. Raising the nice value needs no privilege.
    unsafe {
        command.pre_exec(|| {
            libc::setpriority(libc::PRIO_PROCESS, 0, 19);
            Ok(())
        });
    }
    #[cfg(windows)]
    command.creation_flags(0x0000_0040); // IDLE_PRIORITY_CLASS
}

/// Stop a process where it is, or let it go on. False where that is not possible (Windows: there the
/// lowest priority has to do).
fn stand_still(child: &tokio::process::Child, still: bool) -> bool {
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        // SAFETY: a signal to our own child, which is not reaped yet (it still has an id).
        return unsafe { libc::kill(pid as libc::pid_t, if still { libc::SIGSTOP } else { libc::SIGCONT }) } == 0;
    }
    let _ = (child, still);
    false
}

/// Takes the download off as the one being prepared, however that ends.
struct PreparingGuard<'a>(&'a Streaming);

impl Drop for PreparingGuard<'_> {
    fn drop(&mut self) {
        *self.0.preparing_now() = None;
    }
}

impl Streaming {
    /// Hold a read guard on `item_id` while preparing or transferring an offline file.
    pub fn hold_offline_item(&self, item_id: i64) -> ActiveItemGuard {
        let mut map = self.inner.active_offline.lock().unwrap_or_else(|p| p.into_inner());
        *map.entry(item_id).or_insert(0) += 1;
        ActiveItemGuard { streaming: self.clone(), item_id }
    }

    fn preparing_now(&self) -> std::sync::MutexGuard<'_, Option<Preparing>> {
        self.inner.preparing.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The download being prepared now.
    pub fn preparing(&self) -> Option<Preparing> {
        self.preparing_now().clone()
    }

    /// What a download that is to be prepared waits for now: `space` (the prepared files take all
    /// the room they may), `playback` (people who watch need the machine), `turn` (another one is prepared first), or nothing.
    pub fn download_waits_for(&self, key: Option<&str>) -> Option<&'static str> {
        if key.is_some_and(|k| self.inner.no_room.lock().unwrap_or_else(|p| p.into_inner()).contains(k)) {
            return Some("space");
        }
        let now = self.preparing();
        if now.as_ref().map_or_else(|| !self.can_prepare(), |p| p.paused) {
            return Some("playback");
        }
        now.is_some_and(|p| Some(p.key.as_str()) != key).then_some("turn")
    }

    /// Whether preparing a download could go ahead now.
    pub fn can_prepare(&self) -> bool {
        !self.viewers_need_the_machine(0.1)
    }

    /// Free space that stays free on the disk of the prepared files, in bytes.
    pub(crate) fn reserve(&self) -> u64 {
        self.inner.settings.get_int("storage.min_free_gb").max(1) as u64 * GB
    }

    /// Whether another prepared file of about this many bytes fits.
    fn has_room_for(&self, bytes: u64) -> bool {
        let dir = self.offline_dir();
        let used = crate::folder_size(&dir);
        let limit = self.inner.settings.get_int("streaming.offline_gb").max(1) as u64 * GB;
        // A disk that cannot be measured is not seen as full.
        let free = fs4::available_space(&dir).unwrap_or(u64::MAX);
        fits(bytes, used, limit, free, self.reserve())
    }

    /// Folder where converted offline `.mp4` files live until transferred.
    pub fn offline_dir(&self) -> PathBuf {
        self.cache_dir().join("offline")
    }

    pub fn offline_file_path(&self, prepared_key: &str) -> PathBuf {
        self.offline_dir().join(format!("{prepared_key}.mp4"))
    }

    /// Resolve a media file's current path on disk.
    pub fn resolve_file(&self, media_file_id: i64) -> Option<(PathBuf, i64)> {
        self.locate(media_file_id)
    }

    /// Inspect an item's media file and decide whether the device can download it directly or
    /// needs a prepared MP4 from the server. `asked_file`: this file and no other (minus the id of a
    /// kept version for that version); None: what is best for the device, which can be a version.
    /// `device`: its key (`versions::Device`), to leave out what it could not play.
    pub async fn inspect_offline(
        &self,
        item_id: i64,
        asked_file: Option<i64>,
        quality: &str,
        profile: &Profile,
        device: Option<&str>,
    ) -> Result<OfflineInspection> {
        let media_file_id = match asked_file {
            Some(_) => self.pick_file(item_id, asked_file)?,
            None => self.version_to_download(self.pick_file(item_id, None)?, quality, profile, device).await?,
        };
        let (path, owner_item) = self.locate(media_file_id).ok_or(Error::NotFound)?;
        if owner_item != item_id {
            return Err(Error::NotFound);
        }
        let (facts, _keyframes, stamp) = self.facts_for(media_file_id, &path).await?;
        let max_height = quality_height(Some(quality));
        let mut direct_profile = profile.clone();
        direct_profile.max_bitrate = 0;
        let direct_choice = Choice { max_height, ..Default::default() };
        let direct_decision = plan::decide(&facts, &direct_profile, &direct_choice);

        let fonts: Vec<String> = facts.font_attachments().into_iter().map(|(_, name)| name).collect();
        let (chapters, marks) = self.chapters_and_marks(media_file_id, &facts);

        // A kept version that was chosen is sent as it is, whatever quality was asked for.
        let as_it_is = max_height.is_none() || media_file_id < 0;
        if as_it_is && direct_decision.method == Method::Direct {
            let detected = plan::container_name(&facts);
            let container = if detected != "other" {
                detected.to_string()
            } else {
                path.extension()
                    .map(|e| e.to_string_lossy().to_ascii_lowercase())
                    .filter(|e| !e.is_empty())
                    .unwrap_or_else(|| "mp4".into())
            };
            let tracks = build_tracks(&facts, &std::collections::HashMap::new());
            return Ok(OfflineInspection {
                media_file_id,
                source_path: path,
                method: "direct",
                container,
                prepared_key: None,
                size_bytes: Some(stamp.0),
                decision: direct_decision,
                duration: facts.duration,
                tracks,
                fonts,
                chapters,
                marks,
                cost: 0.0,
                estimate: 0,
                maps: Vec::new(),
                fallback_maps: None,
            });
        }

        let target_profile = mp4_profile(profile);
        let mut choice = Choice { max_height, ..Default::default() };
        let mut decision = plan::decide(&facts, &target_profile, &choice);
        if decision.method == Method::Transcode {
            self.ensure_capabilities().await;
            choice.allow_hevc_encode = Some(self.can_transcode_hevc(&target_profile));
            decision = plan::decide(&facts, &target_profile, &choice);
        }
        let metadata = if decision.video.as_ref().is_some_and(|v| v.tone_map) {
            self.hdr_metadata(media_file_id, &path, facts.video()).await
        } else {
            true
        };

        let mut maps = Vec::new();
        let mut fallback_video: Option<Map> = None;
        if let (Some(source), Some(vplan)) = (facts.video(), decision.video.as_ref()) {
            let op = if vplan.action == "copy" {
                VideoOp::Copy
            } else {
                let codec = if vplan.codec == "hevc" { VideoCodec::Hevc } else { VideoCodec::H264 };
                let (hardware, tone_map) = if vplan.tone_map {
                    self.tone_path(source, codec, metadata)
                } else {
                    (self.hardware_for(codec), None)
                };
                let encode = VideoEncode {
                    codec,
                    hardware,
                    max_height: vplan.height,
                    bitrate: vplan.bitrate,
                    quality: None,
                    tone_map,
                    lift: self.lift(source, hardware, tone_map, metadata),
                    ten_bit: codec == VideoCodec::Hevc && !vplan.tone_map && source.hdr.is_some(),
                    keyframes_at: Vec::new(),
                    burn: None,
                    slow: false,
                    inline_headers: false,
                    ..Default::default()
                };
                if hardware != Hardware::None {
                    let mut sw = encode.clone();
                    sw.hardware = Hardware::None;
                    if sw.tone_map.is_some() {
                        sw.tone_map = Some(self.software_tone_map());
                    }
                    let op = VideoOp::Encode(Box::new(sw));
                    let shown = plan::worked_on_as(source, vplan, &op);
                    fallback_video = Some(Map::Video { index: source.index, op, source: Box::new(shown) });
                }
                VideoOp::Encode(Box::new(encode))
            };
            let shown = plan::worked_on_as(source, vplan, &op);
            maps.push(Map::Video { index: source.index, op, source: Box::new(shown) });
        }

        let chosen_audio = decision.audio.as_ref().map(|a| a.index);
        let mut audio_plans = std::collections::HashMap::new();
        for a in facts.audio() {
            let one = plan::decide(&facts, &target_profile, &Choice { audio: Some(a.index), ..choice.clone() });
            if let Some(p) = &one.audio {
                audio_plans.insert(a.index, p.clone());
            }
            let op = match one.audio.as_ref().filter(|p| p.action == "convert") {
                Some(p) => AudioOp::Encode {
                    codec: p.codec.clone(),
                    channels: p.channels.unwrap_or(2),
                    bitrate: match (p.codec.as_str(), p.channels.unwrap_or(2)) {
                        ("eac3", _) => 640,
                        (_, c) if c > 2 => 384,
                        _ => 192,
                    },
                },
                None => AudioOp::Copy,
            };
            maps.push(Map::Audio { index: a.index, op, default: Some(a.index) == chosen_audio });
        }

        for s in facts.subtitles() {
            if matches!(s.codec.as_str(), "subrip" | "webvtt" | "mov_text" | "text") {
                maps.push(Map::Subtitle { index: s.index, mov_text: true });
            }
        }

        let fallback_maps = fallback_video.map(|v| {
            let mut alt = Vec::with_capacity(maps.len());
            for m in &maps {
                if matches!(m, Map::Video { .. }) {
                    alt.push(v.clone());
                } else {
                    alt.push(m.clone());
                }
            }
            alt
        });

        let lowered = crate::level::in_key(&maps);
        let prepared_key = format!("{media_file_id}-{}-{}-o{:x}{lowered}", stamp.0, stamp.1, fingerprint(&maps));
        let ready_path = self.offline_file_path(&prepared_key);
        let size_bytes = std::fs::metadata(&ready_path).ok().map(|m| m.len() as i64);
        let method = if decision.method == Method::Remux { "remux" } else { "transcode" };
        let tracks = build_tracks(&facts, &audio_plans);
        let source_bytes = stamp.0.max(0) as u64;
        let estimate = match decision.video.as_ref().filter(|v| v.action != "copy").and_then(|v| v.bitrate) {
            // The sound is about 0.4 Mb/s for each track.
            Some(bits) => {
                ((bits + 400_000 * facts.audio().count() as u64) as f64 / 8.0 * facts.duration.max(0.0)) as u64
            }
            None => source_bytes,
        };
        // Repackaging is little work, but not none.
        let cost = self.cost(&facts, &decision, metadata).max(0.1);

        Ok(OfflineInspection {
            media_file_id,
            source_path: path,
            method,
            container: "mp4".into(),
            prepared_key: Some(prepared_key),
            size_bytes,
            decision,
            duration: facts.duration,
            tracks,
            fonts,
            chapters,
            marks,
            cost,
            estimate,
            maps,
            fallback_maps,
        })
    }

    /// Build the prepared `.mp4` file for an offline download if it is not already cached.
    pub async fn prepare_offline(
        &self,
        item_id: i64,
        asked_file: Option<i64>,
        quality: &str,
        profile: &Profile,
    ) -> Result<OfflineFile> {
        let _guard = self.hold_offline_item(item_id);
        let inspected = self.inspect_offline(item_id, asked_file, quality, profile, None).await?;
        let file = |path: PathBuf, size_bytes: i64| OfflineFile {
            media_file_id: inspected.media_file_id,
            prepared_key: inspected.prepared_key.clone(),
            path,
            size_bytes,
            method: inspected.method,
            container: inspected.container.clone(),
        };
        let Some(prepared_key) = &inspected.prepared_key else {
            return Ok(file(inspected.source_path.clone(), inspected.size_bytes.unwrap_or(0)));
        };
        // Run one offline preparation at a time so preparing a whole season never overwhelms
        // live playback on a small NAS.
        let _one = self.inner.preparing_offline.lock().await;
        let target = self.offline_file_path(prepared_key);
        if let Ok(meta) = std::fs::metadata(&target) {
            return Ok(file(target, meta.len() as i64));
        }

        let dir = self.offline_dir();
        std::fs::create_dir_all(&dir).map_err(|e| Error::Io(e.to_string()))?;
        let fits = self.has_room_for(inspected.estimate);
        {
            let mut no_room = self.inner.no_room.lock().unwrap_or_else(|p| p.into_inner());
            if !fits {
                no_room.insert(prepared_key.clone());
                return Err(Error::NoRoom);
            }
            no_room.remove(prepared_key);
        }
        let nonce: u32 = rand::random();
        let working = dir.join(format!(".{prepared_key}.{nonce:08x}.part.mp4"));
        let job = |maps: Vec<Map>| Job {
            input: inspected.source_path.clone(),
            start: None,
            length: None,
            maps,
            output: Output::File { path: working.clone(), container: Container::Mp4 },
        };
        // As decided; without the subtitles, which some files have broken; then both on the processor.
        let mut ways = Vec::new();
        for maps in std::iter::once(&inspected.maps).chain(&inspected.fallback_maps) {
            ways.push(job(maps.clone()));
            if maps.iter().any(|m| matches!(m, Map::Subtitle { .. })) {
                ways.push(job(maps.iter().filter(|m| !matches!(m, Map::Subtitle { .. })).cloned().collect()));
            }
        }
        // A whole film can take several hours on a low-power processor: that long for all ways together.
        let limit = Duration::from_secs((inspected.duration.max(300.0) * 6.0).clamp(600.0, 14_400.0) as u64);
        let preparing =
            Preparing { key: prepared_key.clone(), working: working.clone(), cost: inspected.cost, paused: false };
        *self.preparing_now() = Some(preparing);
        let _listed = PreparingGuard(self);
        let step_aside = || {
            let paused = self.viewers_need_the_machine(inspected.cost);
            if let Some(p) = self.preparing_now().as_mut() {
                p.paused = paused;
            }
            paused
        };
        // The estimate can be wrong, and others use the disk too: past the reserve it ends.
        let disk_is_full = async {
            while fs4::available_space(&dir).map_or(true, |free| free >= self.reserve()) {
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        };
        let ffmpeg = self.ffmpeg();
        let made = tokio::select! {
            made = make_file(&ffmpeg, ways, &working, limit, &step_aside, self.stop_flag()) => made,
            () = disk_is_full => Err(Error::DiskFull),
        };
        let made = made.and_then(|()| {
            let size = std::fs::metadata(&working).map_err(|e| Error::Io(e.to_string()))?.len();
            std::fs::rename(&working, &target).map_err(|e| Error::Io(e.to_string()))?;
            Ok(size)
        });
        match made {
            Ok(size) => Ok(file(target, size as i64)),
            Err(e) => {
                let _ = std::fs::remove_file(&working);
                Err(e)
            }
        }
    }

    /// Extract a subtitle track directly from a stored `media_file_id` for offline bundling.
    pub async fn subtitle_for_file(&self, media_file_id: i64, index: u32, format: SubtitleFormat) -> Result<PathBuf> {
        let (path, _) = self.locate(media_file_id).ok_or(Error::NotFound)?;
        let (facts, _, _) = self.facts_for(media_file_id, &path).await?;
        if !facts.subtitles().any(|s| s.index == index) {
            return Err(Error::NotFound);
        }
        let this = self.clone();
        let start_time = facts.start_time;
        tokio::spawn(async move { this.extract_subtitle(&path, media_file_id, start_time, index, format, false).await })
            .await
            .map_err(|e| Error::Io(e.to_string()))?
    }

    /// Extract an MKV font attachment directly from a stored `media_file_id` for offline bundling.
    pub async fn font_for_file(&self, media_file_id: i64, file: &str) -> Result<PathBuf> {
        let (path, _) = self.locate(media_file_id).ok_or(Error::NotFound)?;
        let (facts, _, _) = self.facts_for(media_file_id, &path).await?;
        let fonts = facts.font_attachments();
        let &(stream_index, ref safe_name) = fonts.iter().find(|(_, name)| name == file).ok_or(Error::NotFound)?;
        self.extract_font_from_path(&path, media_file_id, stream_index, safe_name).await
    }

    /// Save an offline resume position only if no newer position or watch mark exists on the server.
    pub fn save_position_if_newer(
        &self,
        user_id: i64,
        item_id: i64,
        position: f64,
        duration: Option<f64>,
        updated_at: i64,
    ) -> Result<bool> {
        let at = updated_at.clamp(0, facts::now() + 60);
        let conn = self.inner.db.write();
        let newer_watch: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM watch_state WHERE user_id = ?1 AND item_id = ?2 AND played_at > ?3)",
                params![user_id, item_id, at],
                |r| r.get(0),
            )
            .map_err(ar_db::DbError::from)?;
        if newer_watch {
            return Ok(false);
        }
        let changed = conn
            .execute(
                "INSERT INTO play_position (user_id, item_id, position, duration, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(user_id, item_id) DO UPDATE SET
                   position = excluded.position,
                   duration = coalesce(excluded.duration, play_position.duration),
                   updated_at = excluded.updated_at
                 WHERE excluded.updated_at >= play_position.updated_at",
                params![user_id, item_id, position.max(0.0), duration, at],
            )
            .map_err(ar_db::DbError::from)?;
        Ok(changed > 0)
    }

    /// Record an offline play sitting idempotently using `(user_id, event_id)`.
    /// Returns true the first time this `event_id` is stored.
    pub fn record_offline_play(&self, play: &OfflinePlayRecord) -> Result<bool> {
        let event_id = play.event_id.trim();
        if event_id.is_empty() || event_id.len() > 128 {
            return Ok(false);
        }
        let now_ts = facts::now();
        let started_at = play.started_at.clamp(0, now_ts + 60);
        let ended_at = play.ended_at.clamp(started_at, now_ts + 60);
        let wall_span = (ended_at - started_at).max(1);
        let seconds = play.seconds.clamp(0, wall_span + 60);
        let method = match play.method.as_str() {
            "remux" => "remux",
            "transcode" | "converted" => "transcode",
            _ => "direct",
        };
        let mut conn = self.inner.db.write();
        let tx = conn.transaction().map_err(ar_db::DbError::from)?;
        let inserted = tx
            .execute(
                "INSERT OR IGNORE INTO offline_sync_event (user_id, event_id, synced_at) VALUES (?1, ?2, ?3)",
                params![play.user_id, event_id, now_ts],
            )
            .map_err(ar_db::DbError::from)?;
        if inserted == 0 {
            return Ok(false);
        }
        let meta: Option<(i64, String, Option<String>)> = tx
            .query_row(
                "SELECT t.id, t.name,
                        CASE WHEN i.kind = 'episode' THEN
                          printf('S%02dE%02d', i.season_number, i.episode_number) || coalesce(' ' || i.name, '') END
                   FROM item i JOIN title t ON t.id = i.title_id WHERE i.id = ?1",
                [play.item_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(ar_db::DbError::from)?;
        if let Some((title_id, title_name, item_name)) = meta {
            tx.execute(
                "INSERT INTO play (
                    user_id, item_id, title_id, title_name, item_name,
                    started_at, ended_at, seconds, from_position, to_position, duration, finished,
                    device_id, device, remote, method, reasons, offline
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, '[\"offline\"]', 1)",
                params![
                    play.user_id,
                    play.item_id,
                    title_id,
                    title_name,
                    item_name,
                    started_at,
                    ended_at,
                    seconds,
                    play.from_position.max(0.0),
                    play.to_position.max(0.0),
                    play.duration,
                    i64::from(play.finished),
                    play.device_id,
                    play.device,
                    i64::from(play.remote),
                    method,
                ],
            )
            .map_err(ar_db::DbError::from)?;
        }
        tx.commit().map_err(ar_db::DbError::from)?;
        let (user, title) = self.names(play.user_id, play.item_id);
        tracing::info!(user, title, device = play.device, seconds, finished = play.finished, "offline play synced");
        Ok(true)
    }

    /// Clean up prepared `.mp4` files in `<cache_dir>/offline/` that are no longer needed by any
    /// queued or ready offline download, as well as stale interrupted `.part.mp4` files.
    pub fn prune_offline_cache(&self) {
        let dir = self.offline_dir();
        let Ok(entries) = std::fs::read_dir(&dir) else { return };
        // Nobody fetched it for days: it goes, and is prepared again when its device asks for it.
        let days = self.inner.settings.get_int("streaming.offline_days").max(1);
        let active_keys: std::collections::HashSet<String> = match self.inner.db.read() {
            Ok(conn) => match conn.prepare(
                "SELECT DISTINCT prepared_key FROM offline_download
                  WHERE prepared_key IS NOT NULL
                    AND (state = 'preparing' OR (state = 'ready' AND coalesce(ready_at, updated_at) > ?1))",
            ) {
                Ok(mut stmt) => stmt
                    .query_map([facts::now() - days * 86_400], |r| r.get::<_, String>(0))
                    .ok()
                    .into_iter()
                    .flatten()
                    .flatten()
                    .collect(),
                Err(_) => return,
            },
            Err(_) => return,
        };
        let now_sys = SystemTime::now();
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let age = entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|m| now_sys.duration_since(m).ok())
                .unwrap_or(Duration::ZERO);
            if name.starts_with('.') && name.ends_with(".part.mp4") {
                // Not the one that only waits for people who watch.
                if age > Duration::from_secs(2 * 3600) && self.preparing().is_none_or(|p| p.working != path) {
                    let _ = std::fs::remove_file(&path);
                }
                continue;
            }
            if let Some(key) = name.strip_suffix(".mp4")
                && age > Duration::from_secs(300)
                && !active_keys.contains(key)
            {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// A folder with a made-up ffmpeg in it: a few lines of shell.
    fn made_up_ffmpeg(name: &str, what: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("ar-offline-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ffmpeg");
        std::fs::write(&path, format!("#!/bin/sh\necho run >> '{}/runs'\n{what}\n", dir.display())).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        (dir, path)
    }

    fn way(dir: &Path) -> Job {
        Job {
            input: dir.join("film.mkv"),
            start: None,
            length: None,
            maps: Vec::new(),
            output: Output::File { path: dir.join("out.mp4"), container: Container::Mp4 },
        }
    }

    #[tokio::test]
    async fn all_ways_of_making_a_file_share_one_limit() {
        // Each way fails only after a while: four of them would take four times as long.
        let (dir, ffmpeg) = made_up_ffmpeg("limit", "sleep 1; exit 1");
        let since = Instant::now();
        let ways = (0..4).map(|_| way(&dir)).collect();
        let never = std::sync::atomic::AtomicBool::new(false);
        let result =
            make_file(&ffmpeg, ways, &dir.join("out.mp4"), Duration::from_millis(1600), &|| false, &never).await;
        assert!(matches!(result, Err(Error::TooLong(_))), "{result:?}");
        assert!(since.elapsed() < Duration::from_millis(2800), "{:?}", since.elapsed());
        assert_eq!(std::fs::read_to_string(dir.join("runs")).unwrap().lines().count(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn how_far_it_came_is_known_when_it_has_ended() {
        // The last line comes a moment after the end, as it does when the machine has much else to do.
        let (dir, ffmpeg) = made_up_ffmpeg("last-line", "(sleep 0.5; echo out_time_us=6000000) 2>/dev/null &");
        let (done, never) = (Arc::new(AtomicU64::new(0)), std::sync::atomic::AtomicBool::new(false));
        let mut left = Duration::from_secs(60);
        run_ffmpeg(&ffmpeg, &[], &mut left, &|| false, &done, &never).await.unwrap();
        assert_eq!(done.load(Ordering::Relaxed), 6_000_000);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_prepared_file_never_takes_the_last_free_space() {
        // bytes, used, limit, free, reserve
        assert!(fits(5, 0, 30, 100, 20));
        assert!(fits(5, 25, 30, 100, 20) && !fits(6, 25, 30, 100, 20), "the limit");
        assert!(fits(40, 0, 30, 100, 20), "a single large one");
        assert!(fits(5, 0, 30, 25, 20) && !fits(6, 0, 30, 25, 20), "the reserve");
        assert!(!fits(5, 0, 30, 4, 0));
    }

    #[test]
    fn a_download_takes_only_what_viewers_leave_of_the_budget_and_never_theirs() {
        use std::sync::atomic::Ordering;
        let db = ar_db::Db::open_temp().unwrap();
        let settings = ar_db::settings::Settings::load(db.clone()).unwrap();
        settings.set("streaming.max_conversions", serde_json::json!(2)).unwrap();
        let dir = db.path().parent().unwrap().to_path_buf();
        let streaming = Streaming::new(db, settings, dir.clone(), std::sync::Arc::new(|_| None));
        let working = |units: usize| streaming.inner.load.working.store(units, Ordering::SeqCst);
        assert!(!streaming.viewers_need_the_machine(5.0), "nobody watches: also what is large goes ahead");
        working(100);
        assert!(!streaming.viewers_need_the_machine(1.0), "one of two");
        assert!(streaming.viewers_need_the_machine(1.5));
        // Someone who starts just now counts before their stream is made.
        *streaming.inner.reserved.lock().unwrap() = 1.0;
        assert!(streaming.viewers_need_the_machine(0.5) && !streaming.can_prepare());
        assert_eq!(streaming.download_waits_for(Some("a")), Some("playback"));
        *streaming.inner.reserved.lock().unwrap() = 0.0;
        // It shows as work, and not as something that keeps people out.
        working(0);
        let preparing = Preparing { key: "a".into(), working: dir.join("a"), cost: 1.5, paused: false };
        *streaming.preparing_now() = Some(preparing);
        let (_, in_use, at_work) = streaming.load();
        assert_eq!((in_use, at_work), (0.0, 1.5));
        assert_eq!(streaming.download_waits_for(Some("a")), None);
        assert_eq!(streaming.download_waits_for(Some("b")), Some("turn"));
    }

    #[tokio::test]
    async fn a_preparation_stands_still_while_people_who_watch_need_the_machine() {
        use std::sync::atomic::{AtomicBool, Ordering};
        // Two seconds of work, a line at each tenth; it notes its priority first.
        let work = "ps -o nice= -p $$ > \"$(dirname \"$0\")/nice\"
i=0; while [ $i -lt 20 ]; do echo $i >> \"$(dirname \"$0\")/work\"; i=$((i+1)); sleep 0.1; done";
        let (dir, ffmpeg) = made_up_ffmpeg("aside", work);
        let watched = std::sync::Arc::new(AtomicBool::new(false));
        let lines = |dir: &Path| std::fs::read_to_string(dir.join("work")).unwrap_or_default().lines().count();
        let making = tokio::spawn({
            let (dir, ffmpeg, watched) = (dir.clone(), ffmpeg.clone(), watched.clone());
            async move {
                let busy = move || watched.load(Ordering::SeqCst);
                // Less time than work and pause together: the pause does not count.
                let limit = Duration::from_millis(4500);
                let never = AtomicBool::new(false);
                make_file(&ffmpeg, vec![way(&dir)], &dir.join("out.mp4"), limit, &busy, &never).await
            }
        });
        tokio::time::sleep(Duration::from_millis(800)).await;
        watched.store(true, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(1000)).await;
        let at = lines(&dir);
        assert!((1..20).contains(&at), "{at}");
        tokio::time::sleep(Duration::from_millis(3000)).await;
        assert_eq!(lines(&dir), at, "it went on while people watched");
        watched.store(false, Ordering::SeqCst);
        making.await.unwrap().unwrap();
        assert_eq!(lines(&dir), 20);
        assert_eq!(std::fs::read_to_string(dir.join("nice")).unwrap().trim(), "19");
        let _ = std::fs::remove_dir_all(dir);
    }
}
