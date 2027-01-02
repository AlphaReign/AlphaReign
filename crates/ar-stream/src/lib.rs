//! Watching in AlphaReign: what is in each file, how a device plays it, and the streams.
//! See docs/streaming/ for the design and the contract the clients follow.
//!
//! For other jobs that work on media (a convert job, a quality check), the parts to use are:
//! `facts` (what is in a file, `MediaFacts::quality`), `plan::decide` with `plan::devices` (what a
//! device plays and what must change), `caps` (what ffmpeg and the hardware can do here, through
//! `Streaming::capabilities` and `Streaming::hardware_for`), and `command` (the one ffmpeg command
//! builder, with file output).

mod alike;
mod alone;
pub mod caps;
pub mod chosen;
pub mod command;
pub mod conversion;
pub mod estimate;
pub mod facts;
pub mod fmp4;
pub mod keyframes;
pub mod labels;
pub mod level;
pub mod line;
pub(crate) mod look;
pub mod offline;
pub mod offline_queue;
mod picked;
mod pieces;
pub mod plain;
pub mod plan;
pub mod plays;
pub mod previews;
pub mod reading;
mod recovery;
pub mod session;
pub mod skips;
pub mod tools;
pub mod versions;

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use ar_db::rusqlite::{OptionalExtension, params};
use ar_db::{Db, Settings};
use serde::Serialize;

use crate::caps::Capabilities;
use crate::command::{AudioOp, Burn, Hardware, Lift, Map, SubtitleFormat, ToneMap, VideoCodec, VideoEncode, VideoOp};
use crate::facts::MediaFacts;
use crate::plan::{AudioEntry, Choice, Decision, Grid, Method, Profile, SubtitleEntry};
pub use crate::recovery::Retry;
use crate::recovery::{Next, Tried, Way};
use crate::session::{Rendition, Session, Spec};

/// The job that reads the facts and keyframes of files.
pub const JOB_READ_FACTS: &str = "read_media_facts";

/// The version of the contract in docs/streaming/api.md.
pub const CONTRACT: u32 = 1;

/// Remux segments are at least this long, except the last.
const MIN_SEGMENT: f64 = 3.0;
/// Transcode segments, after a one-second first one.
const TRANSCODE_SEGMENT: f64 = 3.0;
/// Raised when what ffmpeg writes changes for the same stream map, so older pieces are not used
/// (2: copied HEVC is tagged hvc1; 3: no track for chapters or timecode).
const CACHE_FORMAT: u32 = 3;

/// A playing session with no request and no report for this long is ended.
const IDLE: Duration = Duration::from_secs(90);
/// The same for a paused one, whose page reports less often and may be asleep.
const PAUSED_IDLE: Duration = Duration::from_secs(30 * 60);
/// So long a session goes on when a larger picture was asked for in its place and has not arrived.
const LEAVING: Duration = Duration::from_secs(60);
/// A paused session is ended after this long even when its page goes on reporting. It holds no
/// room by then (see `Session::is_resting`), only its file, which is not deleted meanwhile.
const LONGEST_PAUSE: Duration = Duration::from_secs(12 * 60 * 60);

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Db(#[from] ar_db::DbError),
    #[error("{0}")]
    Tool(String),
    #[error("the file cannot be read: {0}")]
    Unreadable(String),
    #[error("ffmpeg: {0}")]
    Ffmpeg(String),
    #[error("{0}")]
    Io(String),
    /// A program was ended from outside, and not told to stop: by a person, or a system without memory.
    #[error("{0}")]
    Killed(String),
    /// A program crashed. That may come from the file, or not.
    #[error("{0}")]
    Crashed(String),
    /// What a person asked for cannot be.
    #[error("{0}")]
    Invalid(String),
    /// A version that was made and is not used, and why.
    #[error("{0}")]
    NotRight(String),
    #[error("not found")]
    NotFound,
    #[error("the stream was not ready in time")]
    Timeout,
    /// ffmpeg was told to stop from outside, as when the whole machine or service stops.
    #[error("ffmpeg was stopped")]
    Stopped,
    #[error("the disk of the prepared files is full")]
    DiskFull,
    /// The prepared files take all the room they may.
    #[error("no room for another prepared file")]
    NoRoom,
    /// Preparing a download used up the time one try may take.
    #[error("not done after {} s", .0.as_secs())]
    TooLong(std::time::Duration),
    #[error("{0}")]
    NotPlayable(&'static str),
    /// A conversion that cannot keep up with watching. It stops instead of stuttering without end.
    #[error(
        "The server cannot convert this movie as fast as it plays. Start it again: the server then makes a smaller picture."
    )]
    TooSlow,
    /// Every way was given and none played, in one sentence for the person.
    #[error("{0}")]
    NoWayLeft(String),
    #[error("watching in AlphaReign is switched off")]
    Disabled,
    #[error("the server is converting as many streams as it can; try again when one ends, or a lower quality")]
    Busy,
}

impl Error {
    /// A program that does not start, ran out of time as on a busy machine, or did not end by itself, says nothing about the
    /// file it was to look at.
    pub fn is_not_about_the_file(&self) -> bool {
        matches!(self, Error::Tool(_) | Error::Timeout | Error::Killed(_) | Error::Crashed(_))
    }

    pub(crate) fn ended(program: &str, how: &ar_db::ended::Ended) -> Error {
        let why = format!("{program}: {}", how.why());
        if how.is_crash() { Error::Crashed(why) } else { Error::Killed(why) }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// Below this speed a conversion does not keep up with watching.
const KEEPS_UP: f64 = 0.95;
/// With less than this many seconds ready after the viewer, a conversion that does not keep up is at its end.
const LAST_SECONDS: f64 = 12.0;
/// How long the server remembers that converting a file was too slow or failed. Then it tries anew.
const TROUBLE: Duration = Duration::from_secs(10 * 60);
/// The same for what a try with a large Dolby Vision film taught about all films of that size.
const LEARNED: Duration = Duration::from_secs(60 * 60);
/// The longest a start waits for such a try. Undecided by then, the stream starts and is judged as any other.
const TRY: Duration = Duration::from_secs(25);
/// The size a large Dolby Vision film is tried at. Reading it is most of the work: what is too slow
/// here is too slow at every size.
const TRY_HEIGHT: u32 = 480;
const TOO_SLOW: &str = "This server is too slow to convert this movie for your device, even as a small picture. It plays on a device that shows the original picture, or as another version of the movie that needs no conversion.";
const TOO_SLOW_DOVI: &str = "This server is too slow to convert this Dolby Vision movie for your device, even as a small picture. It plays on a device that shows Dolby Vision, or as another version of the movie in HDR10 or SDR.";
const CANNOT_CONVERT: &str = "This server cannot convert this movie for your device: it failed twice. It plays on a device that shows the original picture, or as another version of the movie.";

/// What went wrong with converting a file a short while ago.
#[derive(Debug, Default)]
struct Trouble {
    /// The smallest picture that was too much for the server.
    too_slow: Option<(u32, Instant)>,
    /// When sessions of it failed in the server.
    failed: Vec<Instant>,
}

/// What the last try with a Dolby Vision film larger than 1080p showed (see `Streaming::try_large`).
#[derive(Debug, Clone, Copy)]
struct Learned {
    /// The pixels of the film's picture.
    pixels: u64,
    keeps_up: bool,
    at: Instant,
}

/// The pixels of a Dolby Vision picture without a base layer that is larger than 1080p.
fn large_dovi(video: Option<&facts::Stream>) -> Option<u64> {
    let video = video.filter(|v| v.hdr_base() == Some("dovi"))?;
    let pixels = u64::from(video.width?) * u64::from(video.height?);
    (pixels > 1920 * 1200).then_some(pixels)
}

/// Finds where a media file is on disk: (path, item id). Given by the server, which knows the
/// library folders.
pub type Resolver = Arc<dyn Fn(i64) -> Option<(PathBuf, i64)> + Send + Sync>;

/// Seconds before the place where an item was marked as watched from which on its place counts again.
const WELL_BACK: f64 = 120.0;

#[derive(Clone)]
pub struct Streaming {
    inner: Arc<Inner>,
}

struct Inner {
    db: Db,
    settings: Settings,
    data_dir: PathBuf,
    resolve: Resolver,
    sessions: Mutex<HashMap<String, Arc<Session>>>,
    /// Renditions in use, shared by the sessions that need the same thing.
    renditions: Mutex<HashMap<String, Arc<Rendition>>>,
    caps: RwLock<Option<Capabilities>>,
    /// How busy making streams keeps the machine, against what it keeps up with.
    load: Arc<session::Load>,
    /// One subtitle extraction at a time; each reads the whole file.
    extracting: tokio::sync::Mutex<()>,
    /// One offline full-file preparation at a time so live streams never starve.
    preparing_offline: tokio::sync::Mutex<()>,
    /// The download being prepared now, and whether it has stepped aside for people who watch.
    preparing: Mutex<Option<offline::Preparing>>,
    /// Downloads there was no room for at the last look, by the name of their prepared file.
    no_room: Mutex<std::collections::HashSet<String>>,
    /// Items actively being read for offline preparation or transfer, by item id -> ref count.
    active_offline: Mutex<HashMap<i64, usize>>,
    /// One ffmpeg test at a time: a start that needs it waits for the one already running.
    testing: tokio::sync::Mutex<()>,
    /// Files that were too slow to convert, or could not be, a short while ago, by media file id.
    trouble: Mutex<HashMap<i64, Trouble>>,
    /// Whether this machine keeps up with Dolby Vision films larger than 1080p.
    learned: Mutex<Option<Learned>>,
    /// How the last sessions were played (see `Tried`), by session id.
    tried: Mutex<HashMap<String, Tried>>,
    /// Files whose pictures were asked for HDR10's light data (see `hdr_metadata`).
    hdr_metadata: Mutex<HashMap<i64, bool>>,
    /// Conversion work let in but not yet a session: starts at the same moment see each other.
    reserved: Arc<Mutex<f64>>,
    library_root: std::sync::OnceLock<versions::LibraryRoot>,
    /// The version being made now.
    making: Mutex<Option<versions::Making>>,
    versions_need_room: std::sync::atomic::AtomicBool,
    /// Waiting versions that did not fit on the disk, and how much room there has to be before the next try.
    versions_no_room: Mutex<HashMap<i64, u64>>,
    /// How often a program was ended from outside or crashed at a work, since the start. See [`Streaming::passes`].
    broke_off: Mutex<HashMap<(&'static str, i64), u32>>,
    reading: Mutex<Option<reading::Reading>>,
    piece_length: std::sync::OnceLock<f64>,
    /// The night's small work is going on (see `previews::night_work`).
    night_work: std::sync::atomic::AtomicBool,
    /// Which films get pictures next.
    previews: Mutex<previews::Queue>,
    /// Cached `(codec, max_frame_bytes)` of preview H.264 films to avoid re-scanning boxes on start.
    preview_heads: Mutex<HashMap<PathBuf, (String, u64)>>,
    /// The sheets of one film are made at a time.
    sheets: tokio::sync::Mutex<()>,
    /// Episode files on an offline drive skipped for the night by audio intro/credits detection.
    skips_away: Mutex<std::collections::HashSet<i64>>,
    /// Set during server shutdown so background ffmpeg work stops cleanly instead of stalling exit.
    stopping: std::sync::atomic::AtomicBool,
    /// The test of a few films before existing files are converted.
    tests: Mutex<Option<estimate::Tests>>,
}

/// Work let in by admission, given back when the session is listed (or the start fails).
struct Reservation {
    reserved: Arc<Mutex<f64>>,
    units: f64,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        *self.reserved.lock().unwrap_or_else(|p| p.into_inner()) -= self.units;
    }
}

/// What a client asks for to start watching.
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StartRequest {
    pub item_id: i64,
    pub media_file_id: Option<i64>,
    /// A kept version, by its id; 0 the original; absent: the server chooses.
    pub version_id: Option<i64>,
    pub audio_track: Option<u32>,
    pub subtitle_track: Option<u32>,
    /// The first start of an item: tracks that are not named here are those the person chose for the show.
    pub remembered: bool,
    /// Set by the server: what was chosen is left out where it would have to be drawn into the picture.
    #[serde(skip)]
    pub without_burning: bool,
    pub start: Option<f64>,
    /// auto or original (the best the limits allow), or a height: 2160p, 1080p, 720p, 480p.
    pub quality: Option<String>,
    pub profile: Profile,
    /// The session this one takes the place of, because playing it failed.
    pub previous: Option<Previous>,
    /// The app's own version and build. What a device could not play is tried anew with another one.
    pub app_version: Option<String>,
    /// Set by the server, not by the client.
    #[serde(skip)]
    pub viewer: plays::Viewer,
}

/// What a client says about a session that did not play.
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Previous {
    pub session_id: String,
    /// open, decode, stalled, network, or larger: no failure, the server offered a larger picture. Only the
    /// first three are the fault of the way it was played.
    pub failed: String,
    /// The player's own words, for the log.
    pub detail: Option<String>,
}

/// The answer to a start: contract draft 1.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Started {
    pub contract: u32,
    pub session_id: String,
    /// The show or film the item is of.
    pub title_id: i64,
    /// What is played: a kept version by its id, or 0 for the original.
    pub version_id: i64,
    /// What the person may choose from, the original first.
    pub versions: Vec<versions::VersionInfo>,
    #[serde(flatten)]
    pub decision: Decision,
    pub duration: f64,
    pub start: f64,
    pub urls: Urls,
    pub tracks: Tracks,
    /// The next episode, for Up next; null for a movie or the last episode.
    pub next: Option<NextItem>,
    /// The file's chapters, on the player's timeline; empty when it has none.
    pub chapters: Vec<facts::Chapter>,
    /// Parts a player can offer to skip (see `skips`).
    pub marks: Vec<skips::Mark>,
    /// Small pictures for the bar while seeking; null while there are none.
    pub previews: Option<previews::Previews>,
    /// What the person wants for each kind of mark.
    pub skip: skips::Skip,
    /// How the tracks were chosen; null for a start without `remembered`.
    pub choice: Option<chosen::Choice>,
    /// After a failure: which way of the play this is, and a sentence for the person.
    pub retry: Option<Retry>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Urls {
    pub hls: Option<String>,
    pub file: Option<String>,
    /// The chosen subtitle as a file the client draws or shows (ASS, PGS or WebVTT).
    pub subtitle: Option<String>,
    /// Embedded MKV font attachments for styled ASS/SSA subtitle rendering.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fonts: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tracks {
    pub audio: Vec<Track>,
    pub subtitles: Vec<Track>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    pub index: u32,
    /// full, forced or hearing_impaired; of a sound main, commentary or described (see `chosen`).
    pub kind: &'static str,
    pub language: Option<String>,
    pub title: Option<String>,
    pub codec: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channels: Option<u32>,
    pub default: bool,
    pub forced: bool,
    /// The file's track carries Dolby Atmos. Whether the client gets Atmos is in `audio.atmos`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub atmos: bool,
    /// Sound: what the server does with this track when it is chosen, in the shape of `audio`.
    /// Null when the file is played as it is, and for subtitles.
    pub plan: Option<plan::StreamPlan>,
}

/// One session as listed in Now playing.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    pub session_id: String,
    pub user_id: i64,
    pub item_id: i64,
    pub media_file_id: i64,
    /// A kept version of the file, or 0 for the file itself.
    pub version_id: i64,
    pub method: Method,
    pub reasons: Vec<&'static str>,
    pub hardware: Option<String>,
    pub position: f64,
    pub duration: f64,
    pub seconds: u64,
    pub counters: session::Counters,
}

/// A resume point.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Position {
    pub item_id: i64,
    pub position: f64,
    pub duration: Option<f64>,
    pub updated_at: i64,
}

fn fingerprint(value: &impl std::fmt::Debug) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    format!("{value:?}").hash(&mut h);
    h.finish()
}

/// The height a quality name asks for.
fn quality_height(quality: Option<&str>) -> Option<u32> {
    match quality? {
        "2160p" => Some(2160),
        "1440p" => Some(1440),
        "1080p" => Some(1080),
        "720p" => Some(720),
        "480p" => Some(480),
        _ => None,
    }
}

impl Streaming {
    pub fn new(db: Db, settings: Settings, data_dir: PathBuf, resolve: Resolver) -> Self {
        Self {
            inner: Arc::new(Inner {
                db,
                settings,
                data_dir,
                resolve,
                sessions: Mutex::new(HashMap::new()),
                renditions: Mutex::new(HashMap::new()),
                caps: RwLock::new(None),
                load: session::Load::new(2),
                extracting: tokio::sync::Mutex::new(()),
                preparing_offline: tokio::sync::Mutex::new(()),
                active_offline: Mutex::default(),
                preparing: Mutex::default(),
                no_room: Mutex::default(),
                testing: tokio::sync::Mutex::new(()),
                trouble: Mutex::default(),
                learned: Mutex::default(),
                tried: Mutex::default(),
                hdr_metadata: Mutex::default(),
                reserved: Arc::new(Mutex::new(0.0)),
                library_root: Default::default(),
                making: Mutex::default(),
                tests: Mutex::default(),
                versions_need_room: Default::default(),
                versions_no_room: Mutex::default(),
                broke_off: Mutex::default(),
                reading: Mutex::default(),
                piece_length: Default::default(),
                night_work: Default::default(),
                previews: Mutex::default(),
                preview_heads: Mutex::default(),
                sheets: Default::default(),
                skips_away: Mutex::default(),
                stopping: Default::default(),
            }),
        }
    }

    pub fn ffmpeg(&self) -> PathBuf {
        tools::ffmpeg(&self.inner.settings)
    }

    pub fn settings(&self) -> &Settings {
        &self.inner.settings
    }

    /// Signal all background ffmpeg tasks (versions, previews, skips, offline prep, proving) to stop cleanly.
    pub fn stop_background(&self) {
        self.inner.stopping.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Whether an error at `what` for this file or version is of the moment: then nothing is written down, and it is tried
    /// again. A program that did not end by itself gets so many tries, or a film that takes all memory would be begun for ever.
    pub(crate) fn passes(&self, what: &'static str, id: i64, error: &Error) -> bool {
        const TRIES: u32 = 3;
        match error {
            Error::Tool(_) | Error::Io(_) | Error::Stopped => true,
            _ if self.is_stopping() => true,
            Error::Killed(_) | Error::Crashed(_) => {
                let mut broke_off = self.inner.broke_off.lock().unwrap_or_else(|p| p.into_inner());
                let tries = broke_off.entry((what, id)).or_default();
                *tries += 1;
                *tries < TRIES || broke_off.remove(&(what, id)).is_none()
            }
            _ => false,
        }
    }

    pub(crate) fn is_stopping(&self) -> bool {
        self.inner.stopping.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub(crate) fn stop_flag(&self) -> &std::sync::atomic::AtomicBool {
        &self.inner.stopping
    }

    pub fn ffprobe(&self) -> PathBuf {
        tools::ffprobe(&self.inner.settings)
    }

    /// Whether watching is switched on.
    pub fn enabled(&self) -> bool {
        self.inner.settings.get_bool("streaming.enabled")
    }

    /// Test ffmpeg and the hardware; kept until the next test.
    pub async fn detect_capabilities(&self) -> Capabilities {
        let _one = self.inner.testing.lock().await;
        self.run_test().await
    }

    /// The test, when none was made yet (or wait for the one running).
    async fn ensure_capabilities(&self) {
        if self.capabilities().is_some() {
            return;
        }
        let _one = self.inner.testing.lock().await;
        if self.capabilities().is_none() {
            self.run_test().await;
        }
    }

    async fn run_test(&self) -> Capabilities {
        let wanted = self.inner.settings.get_text("streaming.hardware");
        let mut caps = caps::detect(&self.ffmpeg(), &self.ffprobe(), wanted.trim(), &self.cache_dir()).await;
        caps.fps_1080 = self.remember_throughput(&caps);
        if let Some(version) = &caps.ffmpeg {
            let working: Vec<&str> = caps.encoders.iter().filter(|e| e.works).map(|e| e.encoder.as_str()).collect();
            for t in &caps.tone_maps {
                tracing::info!(source = %t.source, hardware = %t.hardware, method = ?t.method, works = t.works, speed = t.speed.map(|s| (s * 10.0).round() / 10.0), lift = ?t.lift, brightness_off = ?t.brightness_off, error = t.error.as_deref().unwrap_or(""), "streaming: HDR to SDR tested");
            }
            tracing::info!(ffmpeg = %version, hardware = caps.hardware.as_deref().unwrap_or("none"), encoders = %working.join(", "), "streaming: ffmpeg tested");
        } else {
            tracing::warn!(path = %self.ffmpeg().display(), "streaming: ffmpeg cannot be run");
        }
        *self.inner.caps.write().unwrap_or_else(|p| p.into_inner()) = Some(caps.clone());
        let budget = self.budget();
        // Room to spare is judged by what the machine keeps up with, whatever the admission setting.
        self.inner.load.budget.store(self.measured_budget().max(1) * 100, std::sync::atomic::Ordering::SeqCst);
        tracing::info!(budget, "streaming: 1080p conversions this machine keeps up with");
        caps
    }

    /// The encoder test's frames a second, kept over the last five tests with the same ffmpeg and
    /// hardware (in the data folder), and the best of them used: whatever else the machine does
    /// at a start only slows a test down, so one busy start no longer lowers the budget.
    fn remember_throughput(&self, caps: &Capabilities) -> Option<f64> {
        let file = self.inner.data_dir.join("streaming-throughput.json");
        let key = format!("{}|{}", caps.ffmpeg.as_deref().unwrap_or(""), caps.hardware.as_deref().unwrap_or("none"));
        let saved: serde_json::Value =
            std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let mut runs: Vec<f64> = if saved["key"] == key.as_str() {
            saved["fps"].as_array().map(|a| a.iter().filter_map(|v| v.as_f64()).collect()).unwrap_or_default()
        } else {
            Vec::new()
        };
        if let Some(fps) = caps.fps_1080 {
            runs.push(fps);
        }
        let keep = runs.len().saturating_sub(5);
        runs.drain(..keep);
        let _ = std::fs::write(&file, serde_json::json!({"key": key, "fps": runs}).to_string());
        let best = runs.iter().copied().fold(None, |b: Option<f64>, f| Some(b.map_or(f, |b| b.max(f))));
        tracing::info!(now = caps.fps_1080, best, tests = runs.len(), "streaming: encoder frames a second at 1080p");
        best
    }

    pub fn capabilities(&self) -> Option<Capabilities> {
        self.inner.caps.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// The hardware to encode `codec` with: the one chosen at the test, when its encoder for this
    /// codec passed; else the processor.
    pub fn hardware_for(&self, codec: VideoCodec) -> Hardware {
        let Some(caps) = self.capabilities() else { return Hardware::None };
        match caps.hardware.as_deref().map(Hardware::from_name) {
            Some(hw) if hw != Hardware::None && caps.encoder_works(codec.encoder(hw)) => hw,
            _ => Hardware::None,
        }
    }

    /// Only target HEVC for live transcoding when a hardware HEVC encoder passed testing (or when
    /// the client profile cannot decode H.264 at all and software `libx265` works).
    fn can_transcode_hevc(&self, profile: &Profile) -> bool {
        if self.hardware_for(VideoCodec::Hevc) != Hardware::None {
            return true;
        }
        let client_has_h264 = profile.video.iter().any(|v| v.codec == "h264");
        !client_has_h264 && self.capabilities().is_some_and(|c| c.encoder_works("libx265"))
    }

    /// How HDR becomes SDR on the processor with this ffmpeg: the best filter it has.
    pub fn software_tone_map(&self) -> ToneMap {
        self.capabilities().map_or(ToneMap::Basic, |c| c.software_tone_map())
    }

    /// The hardware and the way to turn this picture into SDR: the first that passed the test for
    /// its kind of HDR. `metadata`: whether the file has HDR10's light data, which some tone
    /// mappers need. Dolby Vision without a base layer always reshapes and tone-maps on the
    /// processor (paired with a working hardware encoder when available) so its IPTPQc2 colours
    /// are converted properly rather than refused or shown green.
    fn tone_path(&self, source: &facts::Stream, codec: VideoCodec, metadata: bool) -> (Hardware, Option<ToneMap>) {
        let Some(caps) = self.capabilities() else { return (Hardware::None, Some(ToneMap::Basic)) };
        tone_path_on(&caps, self.hardware_for(codec), source, codec, metadata)
    }

    /// What an HDR10 picture gets first where the chip makes SDR too dark, and how much stronger the
    /// colours of HLG become. `metadata`: as in `tone_path`.
    fn lift(
        &self,
        source: &facts::Stream,
        hardware: Hardware,
        tone_map: Option<ToneMap>,
        metadata: bool,
    ) -> Option<Lift> {
        let measured = tone_map == Some(ToneMap::Hardware) && source.hdr_base() == Some("hdr10");
        if tone_map == Some(ToneMap::Colours) {
            return self.capabilities()?.colours(hardware);
        }
        self.capabilities().filter(|_| measured)?.lift(hardware, metadata)
    }

    /// Whether the startup HDR test found that software tone-mapping could not keep up at 1080p.
    fn software_tone_map_is_slow(&self) -> bool {
        self.capabilities().is_some_and(|c| {
            let soft: Vec<_> = c.tone_maps.iter().filter(|t| !t.method.on_the_chip()).collect();
            !soft.is_empty() && !soft.iter().any(|t| t.works)
        })
    }

    /// Whether a file's pictures carry HDR10's light data; asked once for each file, and only where
    /// the answer matters.
    async fn hdr_metadata(&self, media_file_id: i64, path: &Path, source: Option<&facts::Stream>) -> bool {
        let matters = source.is_some_and(|s| s.hdr_base() == Some("hdr10"))
            && self.capabilities().is_some_and(|c| {
                let on_the_gpu = |source: &str| {
                    c.tone_maps.iter().any(|t| t.works && t.method == ToneMap::Hardware && t.source == source)
                };
                let lifts = |hw: &str| [true, false].map(|light| c.lift(Hardware::from_name(hw), light));
                on_the_gpu("hdr10")
                    && (!on_the_gpu("hdr10-plain")
                        || c.tone_maps.iter().any(|t| lifts(&t.hardware)[0] != lifts(&t.hardware)[1]))
            });
        if !matters {
            return true;
        }
        let known =
            |s: &Self| s.inner.hdr_metadata.lock().unwrap_or_else(|p| p.into_inner()).get(&media_file_id).copied();
        if let Some(has) = known(self) {
            return has;
        }
        // Not kept when ffprobe was ended: it is asked again the next time.
        let Some(has) = facts::has_hdr_metadata(&self.ffprobe(), path).await else { return false };
        self.inner.hdr_metadata.lock().unwrap_or_else(|p| p.into_inner()).insert(media_file_id, has);
        has
    }

    /// The folder for stream pieces.
    pub fn cache_dir(&self) -> PathBuf {
        let set = self.inner.settings.get_text("streaming.cache_dir");
        if set.trim().is_empty() { self.inner.data_dir.join("cache").join("stream") } else { PathBuf::from(set.trim()) }
    }

    /// Remove pieces left by an earlier run of the program.
    pub fn clear_cache(&self) {
        let dir = self.cache_dir();
        for sub in ["r", "subs", "fonts", "version-test", "previews"] {
            let _ = std::fs::remove_dir_all(dir.join(sub));
        }
    }

    /// Media files with no facts, or facts about an older version of the file: up to `limit` of those that are
    /// there now, so that a disk that is off does not keep the others waiting.
    pub fn files_to_read(&self, limit: usize) -> Result<Vec<i64>> {
        let conn = self.inner.db.read()?;
        let mut stmt = conn
            .prepare(
                "SELECT mf.id FROM media_file mf JOIN item i ON i.id = mf.item_id
                  LEFT JOIN media_facts f ON f.media_file_id = mf.id
                 WHERE mf.deleted_at IS NULL AND i.kind IN ('movie', 'episode')
                   AND (f.media_file_id IS NULL OR f.size_bytes != mf.size_bytes)
                 ORDER BY mf.id DESC",
            )
            .map_err(ar_db::DbError::from)?;
        let ids = stmt
            .query_map([], |r| r.get(0))
            .map_err(ar_db::DbError::from)?
            .collect::<std::result::Result<Vec<i64>, _>>()
            .map_err(ar_db::DbError::from)?;
        drop(stmt);
        drop(conn);
        let there = |id: &i64| self.locate(*id).is_some_and(|(path, _)| path.is_file());
        Ok(ids.into_iter().filter(there).take(limit).collect())
    }

    /// Read and store one file's facts and keyframes. `scan_packets` allows reading the whole
    /// file when it has no index of its own.
    pub async fn read_facts(&self, media_file_id: i64, scan_packets: bool) -> Result<facts::Stored> {
        let (path, _) = self.locate(media_file_id).ok_or(Error::NotFound)?;
        facts::read_and_store(&self.inner.db, &self.ffprobe(), media_file_id, &path, scan_packets).await
    }

    /// Where a file is and the item it belongs to; minus the id of a kept version for that version.
    pub(crate) fn locate(&self, file: i64) -> Option<(PathBuf, i64)> {
        if file < 0 { self.version_file(-file) } else { (self.inner.resolve)(file) }
    }

    /// Stored facts, read now when missing or out of date.
    async fn facts_for(&self, media_file_id: i64, path: &Path) -> Result<(MediaFacts, Vec<f64>, (i64, i64))> {
        let begin_in = self.begins_in(media_file_id)?;
        if media_file_id < 0 {
            let (facts, keyframes, stamp) = self.version_facts(-media_file_id, path)?;
            return Ok((MediaFacts { begin_in, ..facts }, keyframes, stamp));
        }
        let stamp = facts::file_stamp(path).map_err(|e| Error::Unreadable(e.to_string()))?;
        let stored = match facts::load(&self.inner.db, media_file_id)? {
            Some(s) if (s.size_bytes, s.modified_at) == stamp && s.facts.is_some() => s,
            _ => self.read_facts(media_file_id, false).await?,
        };
        let facts = stored.facts.ok_or_else(|| Error::Unreadable(stored.error.unwrap_or_else(|| "unknown".into())))?;
        Ok((MediaFacts { begin_in, ..facts }, stored.keyframes, stamp))
    }

    /// The language a file begins with when nobody chose one, if it is not for the file itself to say: a
    /// file rule put it in the place of another one, and what was heard first there is heard first here.
    /// When that file did not say its language, it is the one the title was made in. None after a person
    /// chose a release by hand.
    pub fn begins_in(&self, file: i64) -> Result<Option<String>> {
        let file = if file < 0 { self.original_of(file).unwrap_or(0) } else { file };
        let conn = self.inner.db.read()?;
        let row: Option<(Option<String>, Option<String>)> = conn
            .query_row(
                "SELECT x.facts, t.original_language FROM media_file f
                   JOIN file_case c ON c.item_id = f.item_id AND c.state = 'solved' AND c.media_file_id != f.id
                   JOIN item i ON i.id = f.item_id JOIN title t ON t.id = i.title_id
                   LEFT JOIN media_facts x ON x.media_file_id = c.media_file_id
                  WHERE f.id = ?1 AND NOT EXISTS (SELECT 1 FROM download d WHERE d.item_id = f.item_id AND d.by_hand = 1
                                                     AND d.state = 'imported' AND d.name = f.release_name)
                  ORDER BY c.id LIMIT 1",
                [file],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(ar_db::DbError::from)?;
        let Some((before, made_in)) = row else { return Ok(None) };
        let before = before.and_then(|f| serde_json::from_str::<MediaFacts>(&f).ok());
        let heard = before.as_ref().and_then(|f| f.first_sound()).and_then(|a| a.spoken());
        Ok(heard.or_else(|| made_in.as_deref().and_then(ar_parser::language::track_language)))
    }

    /// The media file to play for an item: the one asked for, else the newest.
    fn pick_file(&self, item_id: i64, asked: Option<i64>) -> Result<i64> {
        if let Some(version) = asked.filter(|f| *f < 0) {
            let owner = self.version_file(-version).map(|(_, item)| item);
            return owner.filter(|item| *item == item_id).map(|_| version).ok_or(Error::NotFound);
        }
        let conn = self.inner.db.read()?;
        let id: Option<i64> = conn
            .query_row(
                "SELECT id FROM media_file WHERE item_id = ?1 AND deleted_at IS NULL AND (?2 IS NULL OR id = ?2)
                 ORDER BY added_at DESC LIMIT 1",
                params![item_id, asked],
                |r| r.get(0),
            )
            .optional()
            .map_err(ar_db::DbError::from)?;
        id.ok_or(Error::NotFound)
    }

    fn remember_way(&self, id: &str, tried: Tried) {
        let mut all = self.inner.tried.lock().unwrap_or_else(|p| p.into_inner());
        if all.len() >= 500 {
            all.retain(|_, t| t.at.elapsed() < Duration::from_secs(6 * 60 * 60));
        }
        if all.len() >= 500
            && let Some(oldest) = all.iter().max_by_key(|(_, t)| t.at.elapsed()).map(|(k, _)| k.clone())
        {
            all.remove(&oldest);
        }
        all.insert(id.to_string(), tried);
    }

    /// A rendition for a session: the one in use when another session needs the same, else a
    /// new one (which finds what an earlier session left in the cache).
    fn rendition(&self, key: String, spec: Spec) -> Arc<Rendition> {
        let mut map = self.inner.renditions.lock().unwrap_or_else(|p| p.into_inner());
        let r = map
            .entry(key.clone())
            .or_insert_with(|| Arc::new(Rendition::new(key.clone(), self.cache_dir().join("r").join(&key), spec)))
            .clone();
        r.attach();
        r
    }

    fn release(&self, r: &Arc<Rendition>, viewer: Option<&str>) {
        // Under the lock a new session attaches with, so none takes hold of it in between.
        let mut map = self.inner.renditions.lock().unwrap_or_else(|p| p.into_inner());
        if r.detach_viewer(viewer) && map.get(&r.key).is_some_and(|m| Arc::ptr_eq(m, r)) {
            map.remove(&r.key);
        }
    }

    /// One start (see `recovery` for what comes after a failure): `after` says where it begins.
    async fn start_once(
        &self,
        user_id: i64,
        request: &StartRequest,
        limit: u64,
        after: Option<Next>,
    ) -> Result<Started> {
        let mut numbered = self.numbered_by(user_id, request);
        let device = versions::Device::new(user_id, &request.viewer, &request.profile);
        let (mut request, mut remembered) = (request.clone(), None);
        if request.remembered {
            // In the numbers of the original, which are translated when a version is played.
            let asked = after.as_ref().map(|n| n.file).or(request.media_file_id).filter(|f| *f >= 0);
            (request, remembered) = self.remembered_tracks(user_id, &request, numbered, asked).await?;
            numbered = None;
        }
        let chosen = self.choose_version(&device, &request, numbered, after, limit).await?;
        if let Some((file, _)) = remembered.as_ref().filter(|(file, _)| chosen.file >= 0 && *file != chosen.file) {
            // Another file of the same item, with tracks of its own.
            tracing::debug!(from = file, to = chosen.file, "the chosen tracks are looked for in another file");
            let named = StartRequest { audio_track: None, subtitle_track: None, ..request.clone() };
            (request, remembered) = self.remembered_tracks(user_id, &named, None, Some(chosen.file)).await?;
        }
        let request = &request;
        let after = chosen.after;
        let media_file_id = chosen.file;
        let at_least = after.as_ref().map_or(Way::Direct, |n| n.at_least);
        let (path, item_id) = self.locate(media_file_id).ok_or(Error::NotFound)?;
        if item_id != request.item_id {
            return Err(Error::NotFound);
        }
        let (facts, keyframes, stamp) = self.facts_for(media_file_id, &path).await?;
        let (audio, subtitle) = self.tracks_in(numbered, media_file_id, &facts, request);
        let mut choice = Choice {
            audio,
            subtitle,
            max_height: [quality_height(request.quality.as_deref()), after.as_ref().and_then(|n| n.max_height)]
                .into_iter()
                .flatten()
                .min(),
            max_bitrate: limit,
            allow_hevc_encode: None,
            force_transcode: at_least >= Way::Transcode,
            no_direct: at_least >= Way::Remux,
        };
        let mut surest = at_least == Way::Surest;
        let trouble = self.trouble_with(media_file_id);
        let mut decision = plan::decide(&facts, &request.profile, &choice);
        // A remux without a keyframe index must convert on a fixed grid: decide that before
        // capabilities, codec selection, and admission control so all transcode rules apply.
        if decision.method == Method::Remux && keyframes.is_empty() {
            choice.force_transcode = true;
        }
        if after.is_none() && (decision.method == Method::Transcode || choice.force_transcode) {
            // A client that does not say what failed before: the server knows of its own failures. The
            // surest way next, and then the truth.
            match trouble.1 {
                0 => {}
                1 => surest = true,
                _ => return Err(Error::NotPlayable(CANNOT_CONVERT)),
            }
        }
        // Only a conversion needs the ffmpeg test (encoders, hardware, the budget): direct play
        // and repackaging start without it.
        if decision.method == Method::Transcode || choice.force_transcode {
            self.ensure_capabilities().await;
            choice.allow_hevc_encode = Some(!surest && self.can_transcode_hevc(&request.profile));
            decision = plan::decide(&facts, &request.profile, &choice);
        }
        let metadata = if decision.video.as_ref().is_some_and(|v| v.tone_map) {
            self.hdr_metadata(media_file_id, &path, facts.video()).await
        } else {
            true
        };
        // Dolby Vision without a base layer must be reshaped and tone-mapped on the processor.
        // Always convert it rather than refusing; when quality was left on auto and the startup
        // test measured 1080p processor tone-mapping below real-time headroom (such as on a small
        // NAS CPU), scaling to 720p first more than halves the per-pixel filter work so it streams
        // smoothly in real time.
        if decision.video.as_ref().is_some_and(|v| v.tone_map && v.height.is_some_and(|h| h > 720))
            && facts.video().is_some_and(|s| s.hdr_base() == Some("dovi"))
            && choice.max_height.is_none()
            && self.software_tone_map_is_slow()
        {
            choice.max_height = Some(720);
            decision = plan::decide(&facts, &request.profile, &choice);
            decision.reasons.retain(|r| *r != "quality_chosen");
        }
        // One larger than 1080p is mostly the work of reading it, so a smaller picture hardly helps. It
        // begins at the smallest size, and a short try decides (below). What a try taught holds a while
        // for films as large; the viewer's own choice of size counts once a try went well.
        let large = large_dovi(facts.video())
            .filter(|_| decision.video.as_ref().is_some_and(|v| v.tone_map) && self.software_tone_map_is_slow());
        let mut to_try = false;
        if let Some(pixels) = large {
            let learned = self.learned(pixels);
            if learned == Some(false) {
                return Err(Error::NotPlayable(TOO_SLOW_DOVI));
            }
            to_try = learned.is_none();
            let chosen = quality_height(request.quality.as_deref()).is_some();
            if (to_try || !chosen) && choice.max_height.is_none_or(|h| h > TRY_HEIGHT) {
                choice.max_height = Some(TRY_HEIGHT);
                decision = plan::decide(&facts, &request.profile, &choice);
                decision.reasons.retain(|r| *r != "quality_chosen");
                decision.reasons.push("server_slow");
            }
        }
        // It was too slow a moment ago: smaller now, whoever asks, and the truth when nothing is smaller.
        if let Some(limit) = trouble.0.filter(|_| decision.method == Method::Transcode)
            && let Some(plan) = decision.video.as_ref().filter(|v| v.action != "copy")
            && plan.height.or(facts.video().and_then(|v| v.height)).is_none_or(|h| h >= limit)
        {
            let Some(height) = [1080, 720, 480].into_iter().find(|h| *h < limit) else {
                let dovi = facts.video().is_some_and(|s| s.hdr_base() == Some("dovi"));
                return Err(Error::NotPlayable(if dovi { TOO_SLOW_DOVI } else { TOO_SLOW }));
            };
            choice.max_height = Some(height);
            decision = plan::decide(&facts, &request.profile, &choice);
            decision.reasons.retain(|r| *r != "quality_chosen");
            decision.reasons.push("server_slow");
        }
        // Admission: a conversion must fit in what the machine keeps up with. A quality left to
        // the server steps down to 720p first; past that the server says it is busy.
        // The work is reserved at once, under one lock, so viewers who start together do not all
        // see the same room.
        let mut _reservation: Option<Reservation> = None;
        if decision.method == Method::Transcode {
            let budget = self.budget() as f64;
            let mut reserved = self.inner.reserved.lock().unwrap_or_else(|p| p.into_inner());
            let used = self.units_in_use() + *reserved;
            // Watching what is being made for someone already costs nothing more.
            let cost = |d: &Decision| if self.is_made(media_file_id, d) { 0.0 } else { self.cost(&facts, d, metadata) };
            let fits = |d: &Decision| used + cost(d) <= budget + 0.01;
            if !fits(&decision) {
                // Also a size the server took after a stall is no choice of the viewer.
                let by_server =
                    after.as_ref().is_some_and(|n| n.max_height.is_some() && n.max_height == choice.max_height)
                        && quality_height(request.quality.as_deref()).is_none();
                let auto = choice.max_height.is_none() || by_server;
                // One size down at a time, the first that fits: a 4K film on a small server becomes
                // 1080p when that fits, not 720p at once.
                let made = decision.video.as_ref().and_then(|v| v.height).or(facts.video().and_then(|v| v.height));
                let steps = [1440, 1080, 720].into_iter().filter(|h| made.is_some_and(|m| m > *h));
                if auto {
                    for height in steps {
                        choice.max_height = Some(height);
                        let mut lower = plan::decide(&facts, &request.profile, &choice);
                        // The server chose the lower quality, not the viewer.
                        lower.reasons.retain(|r| *r != "quality_chosen");
                        lower.reasons.push("server_busy");
                        let ok = fits(&lower);
                        decision = lower;
                        if ok {
                            break;
                        }
                    }
                }
                if !fits(&decision) {
                    return Err(Error::Busy);
                }
            }
            let units = cost(&decision);
            *reserved += units;
            _reservation = Some(Reservation { reserved: self.inner.reserved.clone(), units });
        }
        if after.as_ref().is_some_and(|n| n.max_height.is_some())
            && quality_height(request.quality.as_deref()).is_none()
        {
            // The server chose the smaller picture, not the viewer.
            decision.reasons.retain(|r| *r != "quality_chosen");
        }
        if after.as_ref().is_some_and(|n| n.changed) && !keyframes.is_empty() {
            decision.reasons.retain(|r| *r != "keyframes_not_read");
        }
        match after.as_ref().and_then(|n| n.why) {
            None => {}
            Some(recovery::Why::Failed) => decision.reasons.push("previous_failed"),
            Some(recovery::Why::Larger) => decision.reasons.push("larger_again"),
            Some(recovery::Why::Stalled(limit)) => {
                decision.reasons.push("stalled");
                match limit {
                    line::Limit::Line { .. } => decision.reasons.push("line_slow"),
                    line::Limit::Converting if !decision.reasons.contains(&"server_slow") => {
                        decision.reasons.push("server_slow");
                    }
                    _ => {}
                }
            }
        }
        if after.as_ref().is_some_and(|n| n.remembered) {
            decision.reasons.push("failed_before");
        }
        let start = match request.start {
            Some(s) => s,
            None => self.position(user_id, item_id)?.map(|p| p.position).unwrap_or(0.0),
        }
        .clamp(0.0, facts.duration.max(0.0));
        let end = facts.duration.max(keyframes.last().copied().unwrap_or(0.0));
        let grid = Arc::new(match decision.method {
            Method::Transcode => Grid::fixed(facts.start_time.max(0.0), end, TRANSCODE_SEGMENT),
            _ => Grid::from_keyframes(&keyframes, end, MIN_SEGMENT),
        });
        let ahead = ((self.inner.settings.get_int("streaming.read_ahead_seconds").max(20) as f64) / grid.average())
            .ceil() as usize;
        let id = hex::encode(rand::random::<[u8; 12]>());
        let token = hex::encode(rand::random::<[u8; 16]>());
        let base = format!("{media_file_id}-{}-{}-{:x}-c{CACHE_FORMAT}", stamp.0, stamp.1, grid.fingerprint());
        let idle_seconds = self.inner.settings.get_int("streaming.idle_ahead_seconds").max(0) as f64;
        let spec = |map: Map, fallback: Option<Map>| {
            let encode = matches!(map, Map::Video { op: VideoOp::Encode(_), .. });
            Spec {
                input: path.clone(),
                ffmpeg: self.ffmpeg(),
                grid: grid.clone(),
                map,
                fallback,
                ahead: ahead.max(3),
                // Transcodes reach ten minutes ahead while the machine has room: seeks then find their
                // place made. Remuxes stay close: they are cheap to restart and large on disk.
                ahead_idle: if encode {
                    ((idle_seconds / grid.average()).ceil() as usize).max(ahead)
                } else {
                    ahead.max(3)
                },
                max_runs: 3,
                load: self.inner.load.clone(),
                cost: if encode { (self.cost(&facts, &decision, metadata) * 100.0) as usize } else { 0 },
            }
        };

        let mut hardware_used = None;
        let video = match (decision.method, facts.video(), decision.video.as_ref()) {
            (Method::Direct, _, _) | (_, None, _) | (_, _, None) => None,
            (_, Some(source), Some(plan)) => {
                let op = if plan.action == "copy" {
                    VideoOp::Copy
                } else {
                    let codec = if plan.codec == "hevc" { VideoCodec::Hevc } else { VideoCodec::H264 };
                    let burn = decision.subtitle.as_ref().filter(|s| s.action == "burn").map(|s| {
                        if s.codec.contains("pgs") || s.codec.contains("dvd") || s.codec.contains("dvb") {
                            Burn::Image { index: s.index }
                        } else {
                            Burn::Text { nth: facts.subtitles().position(|x| x.index == s.index).unwrap_or(0) as u32 }
                        }
                    });
                    let (hardware, tone_map) = match (plan.tone_map, burn.is_some()) {
                        (tone, _) if surest => (Hardware::None, tone.then(|| self.software_tone_map())),
                        (false, _) => (self.hardware_for(codec), None),
                        (true, true) => (self.hardware_for(codec), Some(self.software_tone_map())),
                        (true, false) => {
                            let (hardware, how) = self.tone_path(source, codec, metadata);
                            if how.is_none()
                                && source.hdr_base() == Some("hlg")
                                && let Err(e) = self.want_in_sdr(media_file_id)
                            {
                                tracing::warn!(error = %e, "a version in SDR could not be put on the list");
                            }
                            (hardware, how)
                        }
                    };
                    hardware_used = Some(hardware.name().to_string());
                    VideoOp::Encode(Box::new(VideoEncode {
                        codec,
                        hardware,
                        max_height: plan.height,
                        bitrate: plan.bitrate,
                        quality: None,
                        tone_map,
                        lift: self.lift(source, hardware, tone_map, metadata),
                        ten_bit: codec == VideoCodec::Hevc && !plan.tone_map && source.hdr.is_some(),
                        keyframes_at: grid.starts.clone(),
                        burn,
                        slow: false,
                        inline_headers: false,
                        ..Default::default()
                    }))
                };
                let shown = plan::worked_on_as(source, plan, &op);
                let map = Map::Video { index: source.index, op: op.clone(), source: Box::new(shown.clone()) };
                let fallback = match &op {
                    VideoOp::Encode(e) if e.hardware != Hardware::None => {
                        let mut software = (**e).clone();
                        software.hardware = Hardware::None;
                        software.inline_headers = true;
                        if software.tone_map.is_some() {
                            software.tone_map = Some(self.software_tone_map());
                        }
                        Some(Map::Video {
                            index: source.index,
                            op: VideoOp::Encode(Box::new(software)),
                            source: Box::new(shown),
                        })
                    }
                    _ => None,
                };
                let lowered = level::in_key(std::slice::from_ref(&map));
                let key = format!("{base}-v{:x}{lowered}", fingerprint(&map));
                Some(self.rendition(key, spec(map, fallback)))
            }
        };
        // Every audio track can be switched to without touching the video; the chosen one first.
        let mut audio = Vec::new();
        let mut audio_plans: HashMap<u32, plan::StreamPlan> = HashMap::new();
        if decision.method != Method::Direct {
            for a in facts.audio() {
                let one = plan::decide(&facts, &request.profile, &Choice { audio: Some(a.index), ..choice.clone() });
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
                let map = Map::Audio { index: a.index, op, default: true };
                let key = format!("{base}-a{:x}", fingerprint(&map));
                audio.push(self.rendition(key, spec(map, None)));
            }
        }

        let tracks = Tracks {
            audio: facts
                .audio()
                .map(|a| Track {
                    index: a.index,
                    kind: chosen::kind(a),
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
                    kind: chosen::kind(s),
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
        };
        let fonts = facts.font_attachments();
        let font_urls: Vec<String> = fonts.iter().map(|(_, name)| format!("/stream/{token}/fonts/{name}")).collect();
        let subtitle_url = decision.subtitle.as_ref().filter(|s| s.action != "burn").map(|s| {
            let ext = match s.codec.as_str() {
                "ass" => "ass",
                "pgs" => "sup",
                _ => "vtt",
            };
            format!("/stream/{token}/s/{}.{ext}", s.index)
        });
        let urls = match decision.method {
            Method::Direct => Urls {
                hls: None,
                file: Some(format!("/stream/{token}/file")),
                subtitle: subtitle_url,
                fonts: font_urls,
            },
            _ => Urls {
                hls: Some(format!("/stream/{token}/master.m3u8")),
                file: None,
                subtitle: subtitle_url,
                fonts: font_urls,
            },
        };
        self.remember_way(
            &id,
            Tried {
                user_id,
                item_id,
                file: media_file_id,
                way: match decision.method {
                    Method::Direct => Way::Direct,
                    Method::Remux => Way::Remux,
                    // Already H.264 from the processor: there is nothing surer.
                    Method::Transcode
                        if hardware_used.as_deref() == Some("none")
                            && decision.video.as_ref().is_some_and(|v| v.codec == "h264") =>
                    {
                        Way::Surest
                    }
                    Method::Transcode => Way::Transcode,
                },
                height: decision.video.as_ref().and_then(|v| v.height).or_else(|| facts.video().and_then(|v| v.height)),
                device: request.viewer.device.clone(),
                kind: device.kind,
                attempt: after.as_ref().map_or(1, |n| n.attempt),
                remembered: after.as_ref().is_some_and(|n| n.remembered),
                ups: after.as_ref().map(|n| n.ups).unwrap_or_default(),
                given_up: after.as_ref().and_then(|n| n.given_up.clone()),
                failed: after.map(|n| n.failed).unwrap_or_default(),
                at: Instant::now(),
            },
        );
        let (chapters, marks) = self.chapters_and_marks(media_file_id, &facts);
        let master = self.master(media_file_id, &facts, &decision, &audio, &audio_plans);
        let session = Arc::new(Session {
            id: id.clone(),
            token: token.clone(),
            user_id,
            item_id,
            media_file_id,
            path,
            decision: decision.clone(),
            grid,
            start,
            start_time: facts.start_time,
            duration: facts.duration,
            master,
            subtitle_indexes: facts.subtitles().map(|s| s.index).collect(),
            fonts,
            video,
            audio,
            created: Instant::now(),
            last_seen: Mutex::new(Instant::now()),
            paused: Mutex::new(None),
            position: Mutex::new(start),
            watched_marked: Mutex::new(None),
            done: Default::default(),
            cost: self.cost(&facts, &decision, metadata),
            large_dovi: large,
            viewer: request.viewer.clone(),
            record: Mutex::default(),
            failure_logged: Default::default(),
            settled: Default::default(),
            marks: marks.clone(),
            meter: Default::default(),
            bits: match decision.video.as_ref().and_then(|v| v.bitrate) {
                Some(picture) => picture + 192_000,
                None => {
                    facts.bit_rate.unwrap_or_else(|| (stamp.0.max(0) as f64 * 8.0 / facts.duration.max(1.0)) as u64)
                }
            },
            leaving: Mutex::default(),
            replaces: Mutex::default(),
        });
        self.log_start(&session);
        {
            // Listed and given back in one step (same lock order as admission), so the work is
            // never counted twice.
            let mut reserved = self.inner.reserved.lock().unwrap_or_else(|p| p.into_inner());
            self.inner.sessions.lock().unwrap_or_else(|p| p.into_inner()).insert(token, session.clone());
            if let Some(r) = _reservation.as_mut() {
                *reserved -= r.units;
                r.units = 0.0;
            }
        }
        if to_try {
            self.try_large(&session).await?;
        }
        let next = self.next_item(item_id)?;
        let title_id = self.title_of(item_id)?.unwrap_or_default();
        Ok(Started {
            title_id,
            chapters,
            marks,
            previews: self.previews(media_file_id, &format!("/stream/{}", session.token), true),
            contract: CONTRACT,
            version_id: (-media_file_id).max(0),
            versions: chosen.versions,
            session_id: id,
            decision,
            duration: facts.duration,
            start,
            urls,
            tracks,
            next,
            choice: remembered.map(|(_, choice)| choice),
            retry: None,
            skip: self.skip_of(user_id),
        })
    }

    pub(crate) fn title_of(&self, item_id: i64) -> Result<Option<i64>> {
        let conn = self.inner.db.read()?;
        let found = conn.query_row("SELECT title_id FROM item WHERE id = ?1", [item_id], |r| r.get(0));
        Ok(found.optional().map_err(ar_db::DbError::from)?)
    }

    /// The request with the tracks the person chose, as the original numbers them, and which original that is.
    async fn remembered_tracks(
        &self,
        user_id: i64,
        request: &StartRequest,
        numbered: Option<i64>,
        file: Option<i64>,
    ) -> Result<(StartRequest, Option<(i64, chosen::Choice)>)> {
        let file = self.pick_file(request.item_id, file)?;
        let (path, _) = self.locate(file).ok_or(Error::NotFound)?;
        let (facts, _, _) = self.facts_for(file, &path).await?;
        let (audio_track, subtitle_track) = self.tracks_in(numbered, file, &facts, request);
        let named = StartRequest { audio_track, subtitle_track, ..request.clone() };
        let (request, choice) = self.with_chosen(user_id, &named, &facts)?;
        Ok((request, Some((file, choice))))
    }

    /// A real try with a film that may be too much for this machine at any size: the first pieces are
    /// made, and when they are clearly too slow the viewer is told now, not after a few pieces of film.
    /// What is made in a try that goes well is what the viewer sees first.
    async fn try_large(&self, session: &Arc<Session>) -> Result<()> {
        /// Ends the session when the viewer leaves before the answer.
        struct Leaves<'a>(&'a Streaming, Option<&'a str>);
        impl Drop for Leaves<'_> {
            fn drop(&mut self) {
                if let Some(id) = self.1 {
                    self.0.end_because(id, plays::Stop::Ended);
                }
            }
        }
        let Some(video) = &session.video else { return Ok(()) };
        let mut leaves = Leaves(self, Some(&session.id));
        let judged = async {
            // One that fails is not slow: the client asks for the same piece and is told why.
            video.segment_for(&session.id, session.grid.segment_at(session.start)).await.ok()?;
            while video.is_made_now() {
                if let Some(speed) = video.early_speed(KEEPS_UP) {
                    return Some(speed);
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            None
        };
        let speed = tokio::time::timeout(TRY, judged).await.ok().flatten();
        leaves.1 = None;
        match speed {
            Some(speed) if speed < KEEPS_UP => {
                self.was_too_slow(session, speed);
                self.end_because(&session.id, plays::Stop::Failed);
                Err(Error::NotPlayable(TOO_SLOW_DOVI))
            }
            Some(_) => {
                self.learn(session, true);
                Ok(())
            }
            // Somebody else watching the same was told already.
            None if video.gave_up() => {
                self.end_because(&session.id, plays::Stop::Failed);
                Err(Error::NotPlayable(TOO_SLOW_DOVI))
            }
            None => Ok(()),
        }
    }

    /// Whether a film with this many pixels keeps up here, from a try not long ago: a smaller one that
    /// was too slow, or a larger one that was not, says it.
    fn learned(&self, pixels: u64) -> Option<bool> {
        let learned = (*self.inner.learned.lock().unwrap_or_else(|p| p.into_inner()))?;
        let says = if learned.keeps_up { pixels <= learned.pixels } else { pixels >= learned.pixels };
        (says && learned.at.elapsed() < LEARNED).then_some(learned.keeps_up)
    }

    fn learn(&self, session: &Session, keeps_up: bool) {
        // Slow beside other conversions says nothing about the machine alone.
        let preparing =
            self.inner.preparing.lock().unwrap_or_else(|p| p.into_inner()).as_ref().is_some_and(|p| !p.paused);
        let working = self.inner.load.working.load(std::sync::atomic::Ordering::SeqCst);
        let own = session.video.as_ref().map_or(0, |v| v.spec().cost);
        if let Some(pixels) = session.large_dovi.filter(|_| keeps_up || (working <= own && !preparing)) {
            *self.inner.learned.lock().unwrap_or_else(|p| p.into_inner()) =
                Some(Learned { pixels, keeps_up, at: Instant::now() });
        }
    }

    fn master(
        &self,
        file: i64,
        facts: &MediaFacts,
        decision: &Decision,
        audio: &[Arc<Rendition>],
        plans: &HashMap<u32, plan::StreamPlan>,
    ) -> String {
        let (Some(source), Some(plan)) = (facts.video(), decision.video.as_ref()) else { return String::new() };
        let video = plan::video_out(&plan::shown_as(source, plan), plan);
        let chosen = decision.audio.as_ref().map(|a| a.index);
        let mut details = Vec::new();
        let mut entries: Vec<AudioEntry> = audio
            .iter()
            .filter_map(|r| {
                let Map::Audio { index, op, .. } = r.spec().map else { return None };
                let stream = facts.audio().find(|a| a.index == index)?;
                let (codec, channels) = match &op {
                    AudioOp::Encode { codec, channels, .. } => (codec.clone(), Some(*channels)),
                    AudioOp::Copy => (stream.codec.clone(), stream.channels),
                };
                let codecs = plan::codecs_name(&facts::Stream { codec: codec.clone(), ..Default::default() })
                    .unwrap_or_else(|| "mp4a.40.2".into());
                let mut name = labels::name(stream, "Track");
                details.push(format!("{}, {codec}", labels::channels(channels.unwrap_or(2))));
                if stream.atmos && !matches!(op, AudioOp::Copy) {
                    name.push_str(" (without Atmos)");
                }
                Some(AudioEntry {
                    index,
                    name,
                    language: stream.language.as_deref().and_then(labels::bcp47),
                    default: Some(index) == chosen,
                    atmos: stream.atmos
                        && codec == "eac3"
                        && matches!(op, AudioOp::Copy)
                        && plans.get(&index).is_some_and(|p| p.atmos),
                    codecs,
                    channels: channels.unwrap_or(2),
                })
            })
            .collect();
        let mut names: Vec<String> = entries.iter().map(|e| e.name.clone()).collect();
        labels::make_unique(&mut names, &details);
        entries.iter_mut().zip(names).for_each(|(e, n)| e.name = n);
        // Text subtitles as WebVTT renditions, for players that show only what the playlist has.
        let mut subtitles: Vec<SubtitleEntry> = facts
            .subtitles()
            .filter(|s| matches!(s.codec.as_str(), "subrip" | "webvtt" | "mov_text" | "text" | "ass" | "ssa"))
            .map(|s| SubtitleEntry {
                index: s.index,
                name: labels::name(s, "Subtitles"),
                language: s.language.as_deref().and_then(labels::bcp47),
                forced: s.forced,
                hearing_impaired: s.hearing_impaired,
            })
            .collect();
        let details: Vec<String> = subtitles
            .iter()
            .map(|s| {
                if s.forced {
                    "forced"
                } else if s.hearing_impaired {
                    "SDH"
                } else {
                    ""
                }
                .to_string()
            })
            .collect();
        let mut names: Vec<String> = subtitles.iter().map(|s| s.name.clone()).collect();
        labels::make_unique(&mut names, &details);
        subtitles.iter_mut().zip(names).for_each(|(s, n)| s.name = n);
        let bandwidth = plan.bitrate.or(facts.bit_rate).unwrap_or(8_000_000).max(500_000) + 384_000;
        let mut out = plan::master_playlist(&video, bandwidth, &entries, &subtitles);
        out.extend(self.preview_line(file));
        out
    }

    /// A subtitle of a session's file as a file: extracted once, kept in the cache.
    ///
    /// The whole file is read for it, which takes minutes for a large one on a slow disk. It is
    /// a task of its own: a player that gives up waiting finds it ready the next time.
    pub async fn subtitle(
        &self,
        session: &Session,
        index: u32,
        format: SubtitleFormat,
        for_hls: bool,
    ) -> Result<PathBuf> {
        let this = self.clone();
        let (path, media_file_id, start_time) = (session.path.clone(), session.media_file_id, session.start_time);
        tokio::spawn(
            async move { this.extract_subtitle(&path, media_file_id, start_time, index, format, for_hls).await },
        )
        .await
        .map_err(|e| Error::Io(e.to_string()))?
    }

    async fn extract_subtitle(
        &self,
        path: &Path,
        media_file_id: i64,
        start_time: f64,
        index: u32,
        format: SubtitleFormat,
        for_hls: bool,
    ) -> Result<PathBuf> {
        // Beside a kept version it is a file of its own.
        let side = self.side_file(media_file_id, index);
        let (path, stream) = side.as_deref().map_or((path, index), |side| (side, 0));
        let stamp = facts::file_stamp(path).map_err(|e| Error::Unreadable(e.to_string()))?;
        let dir = self.cache_dir().join("subs");
        let name = format!("{}-{}-{}-{index}", media_file_id, stamp.0, stamp.1);
        let plain = dir.join(format!("{name}.{}", format.extension()));
        let hls = dir.join(format!("{name}.hls.vtt"));
        let want_hls = for_hls && format == SubtitleFormat::WebVtt;
        if plain.exists() && (!want_hls || hls.exists()) {
            return Ok(if want_hls { hls } else { plain });
        }
        let _one = self.inner.extracting.lock().await;
        if !plain.exists() {
            std::fs::create_dir_all(&dir).map_err(|e| Error::Io(e.to_string()))?;
            let tmp = dir.join(format!(".{name}.{}.part.{}", std::process::id(), format.extension()));
            let fut = tokio::process::Command::new(self.ffmpeg())
                .args(command::subtitle_args(path, stream, format, &tmp))
                .stdin(std::process::Stdio::null())
                .kill_on_drop(true)
                .output();
            let out = match tokio::time::timeout(facts::time_to_read(stamp.0), fut).await {
                Ok(Ok(out)) => out,
                Ok(Err(e)) => {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(Error::Tool(format!("ffmpeg could not be started: {e}")));
                }
                Err(_) => {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(Error::Timeout);
                }
            };
            if let Some(how) = ar_db::ended::not_by_itself_or_told(&out.status) {
                let _ = std::fs::remove_file(&tmp);
                return Err(Error::ended("ffmpeg", &how));
            }
            if !out.status.success() {
                let _ = std::fs::remove_file(&tmp);
                let why = String::from_utf8_lossy(&out.stderr);
                return Err(Error::Ffmpeg(why.lines().last().unwrap_or("subtitle extraction failed").to_string()));
            }
            std::fs::rename(&tmp, &plain).map_err(|e| {
                let _ = std::fs::remove_file(&tmp);
                Error::Io(e.to_string())
            })?;
        }
        if !want_hls {
            return Ok(plain);
        }
        if !hls.exists() {
            let text = std::fs::read_to_string(&plain).map_err(|e| Error::Io(e.to_string()))?;
            let mpegts = ((session::TIMELINE_OFFSET + start_time.max(0.0)) * 90_000.0).round() as u64;
            let mapped = with_time_map(&text, mpegts);
            session::write_atomic(&hls, mapped.as_bytes())?;
        }
        Ok(hls)
    }

    /// An embedded MKV font attachment extracted once into `cache_dir()/fonts/...`.
    pub async fn font(&self, session: &Session, file: &str) -> Result<PathBuf> {
        let &(stream_index, ref safe_name) =
            session.fonts.iter().find(|(_, name)| name == file).ok_or(Error::NotFound)?;
        self.extract_font_from_path(&session.path, session.media_file_id, stream_index, safe_name).await
    }

    pub(crate) async fn extract_font_from_path(
        &self,
        path: &Path,
        media_file_id: i64,
        stream_index: u32,
        safe_name: &str,
    ) -> Result<PathBuf> {
        if let Some(side) = self.side_file(media_file_id, stream_index) {
            return Ok(side);
        }
        let stamp = facts::file_stamp(path).map_err(|e| Error::Unreadable(e.to_string()))?;
        let dir = self.cache_dir().join("fonts").join(format!("{}-{}-{}", media_file_id, stamp.0, stamp.1));
        let plain = dir.join(safe_name);
        if plain.exists() {
            return Ok(plain);
        }
        let _one = self.inner.extracting.lock().await;
        if plain.exists() {
            return Ok(plain);
        }
        std::fs::create_dir_all(&dir).map_err(|e| Error::Io(e.to_string()))?;
        let tmp = dir.join(format!(".{safe_name}.part"));
        let fut = tokio::process::Command::new(self.ffmpeg())
            .args(command::font_args(path, stream_index, &tmp))
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output();
        let res = tokio::time::timeout(Duration::from_secs(30), fut).await;
        match res {
            // What it wrote so far may be half a font.
            Ok(Ok(out)) if let Some(how) = ar_db::ended::not_by_itself_or_told(&out.status) => {
                let _ = std::fs::remove_file(&tmp);
                Err(Error::ended("ffmpeg", &how))
            }
            Ok(Ok(_)) if tmp.exists() => {
                std::fs::rename(&tmp, &plain).map_err(|e| {
                    let _ = std::fs::remove_file(&tmp);
                    Error::Io(e.to_string())
                })?;
                Ok(plain)
            }
            Ok(Ok(out)) => {
                let _ = std::fs::remove_file(&tmp);
                let why = String::from_utf8_lossy(&out.stderr);
                Err(Error::Ffmpeg(why.lines().last().unwrap_or("font extraction failed").to_string()))
            }
            Ok(Err(e)) => {
                let _ = std::fs::remove_file(&tmp);
                Err(Error::Tool(format!("ffmpeg could not be started: {e}")))
            }
            Err(_) => {
                let _ = std::fs::remove_file(&tmp);
                Err(Error::Timeout)
            }
        }
    }

    /// The session a media token belongs to; marks it as in use.
    pub fn by_token(&self, token: &str) -> Option<Arc<Session>> {
        let session = self.inner.sessions.lock().unwrap_or_else(|p| p.into_inner()).get(token).cloned()?;
        session.touch();
        Some(session)
    }

    pub fn by_id(&self, id: &str) -> Option<Arc<Session>> {
        self.inner.sessions.lock().unwrap_or_else(|p| p.into_inner()).values().find(|s| s.id == id).cloned()
    }

    /// True while anyone has an open play session or active offline preparation/transfer for `item_id`.
    pub fn has_active_session_for_item(&self, item_id: i64) -> bool {
        self.inner.sessions.lock().unwrap_or_else(|p| p.into_inner()).values().any(|s| s.item_id == item_id)
            || self.inner.active_offline.lock().unwrap_or_else(|p| p.into_inner()).get(&item_id).is_some_and(|c| *c > 0)
    }

    pub fn end(&self, id: &str) -> bool {
        self.end_because(id, plays::Stop::Ended)
    }

    fn end_because(&self, id: &str, why: plays::Stop) -> bool {
        let session = {
            let mut sessions = self.inner.sessions.lock().unwrap_or_else(|p| p.into_inner());
            let Some(token) = sessions.values().find(|s| s.id == id).map(|s| s.token.clone()) else { return false };
            sessions.remove(&token)
        };
        if let Some(session) = session {
            self.log_stop(&session, why);
            for r in session.renditions() {
                self.release(r, Some(&session.id));
            }
            // Its own picture had not arrived yet: nobody watches the one before it any more either.
            let before = session.replaces.lock().unwrap_or_else(|p| p.into_inner()).take();
            if let Some(before) = before {
                self.end_because(&before, plays::Stop::Larger);
            }
        }
        true
    }

    /// End what a larger picture took the place of, once that one has arrived.
    fn end_what_was_replaced(&self) {
        let sessions: Vec<Arc<Session>> =
            self.inner.sessions.lock().unwrap_or_else(|p| p.into_inner()).values().cloned().collect();
        for s in &sessions {
            if s.leaving_for().is_some_and(|time| time > LEAVING) {
                self.end_because(&s.id, plays::Stop::Larger);
            }
            if !s.has_arrived() {
                continue;
            }
            let before = s.replaces.lock().unwrap_or_else(|p| p.into_inner()).take();
            if let Some(before) = before {
                self.end_because(&before, plays::Stop::Larger);
            }
        }
    }

    /// What plays on devices that are signed in with their own token: the session and the device.
    pub fn on_devices(&self) -> Vec<(String, i64)> {
        let sessions = self.inner.sessions.lock().unwrap_or_else(|p| p.into_inner());
        sessions.values().filter_map(|s| Some((s.id.clone(), s.viewer.device_id?))).collect()
    }

    /// End every active session at once, releasing all running ffmpeg streams (for shutdown).
    pub fn end_all(&self) {
        let ids: Vec<String> =
            self.inner.sessions.lock().unwrap_or_else(|p| p.into_inner()).values().map(|s| s.id.clone()).collect();
        for id in ids {
            self.end_because(&id, plays::Stop::Shutdown);
        }
    }

    /// End sessions nobody has used for a while, and keep the cache under its cap. Called every
    /// few seconds.
    pub fn housekeeping(&self) {
        let idle: Vec<String> = self
            .inner
            .sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .values()
            .filter(|s| {
                s.idle_for() > if s.is_paused() { PAUSED_IDLE } else { IDLE }
                    || s.paused_for().is_some_and(|time| time > LONGEST_PAUSE)
            })
            .map(|s| s.id.clone())
            .collect();
        for id in idle {
            self.end_because(&id, plays::Stop::Silent);
        }
        self.end_what_was_replaced();
        self.rest_paused();
        self.end_what_does_not_keep_up();
        let cap = (self.inner.settings.get_int("streaming.cache_gb").max(1) as u64) * 1_000_000_000;
        self.keep_cache_under(cap);
        self.prune_offline_cache();
        self.drop_old_sheets();
    }

    /// A conversion that is slower than watching, and whose viewer has nearly caught up with it, ends
    /// with a sentence instead of stuttering without end. The next start makes a smaller picture.
    fn end_what_does_not_keep_up(&self) {
        let sessions: Vec<Arc<Session>> =
            self.inner.sessions.lock().unwrap_or_else(|p| p.into_inner()).values().cloned().collect();
        for s in sessions.iter().filter(|s| !s.is_paused() && !s.is_leaving()) {
            let Some(video) = &s.video else { continue };
            if !matches!(video.spec().map, Map::Video { op: VideoOp::Encode(_), .. }) {
                continue;
            }
            let at = *s.position.lock().unwrap_or_else(|p| p.into_inner());
            let Some(speed) = video.speed_now().filter(|speed| *speed < KEEPS_UP) else { continue };
            if video.ready_from(at) >= LAST_SECONDS {
                continue;
            }
            self.was_too_slow(s, speed);
        }
    }

    /// Stop a conversion that does not keep up, and remember it for the next start.
    fn was_too_slow(&self, s: &Session, speed: f64) {
        let Some(video) = &s.video else { return };
        let Map::Video { op: VideoOp::Encode(plan), source, .. } = video.spec().map else { return };
        let height = plan.max_height.or(source.height).unwrap_or(1080);
        self.trouble_was(s.media_file_id, |t| {
            let smallest = t.too_slow.filter(|(_, at)| at.elapsed() < TROUBLE).map_or(height, |(h, _)| h.min(height));
            t.too_slow = Some((smallest, Instant::now()));
        });
        if height <= TRY_HEIGHT {
            self.learn(s, false);
        }
        video.give_up();
        s.failure_logged.store(true, std::sync::atomic::Ordering::Relaxed);
        let error = format!("too slow to convert at {height}p: {speed:.2} times the speed of watching");
        self.log_failure(s.user_id, s.item_id, &s.viewer.device, &s.viewer.app_version, Some(&s.id), &error);
    }

    fn trouble_was(&self, media_file_id: i64, change: impl FnOnce(&mut Trouble)) {
        let mut all = self.inner.trouble.lock().unwrap_or_else(|p| p.into_inner());
        all.retain(|_, t| {
            t.failed.retain(|at| at.elapsed() < TROUBLE);
            !t.failed.is_empty() || t.too_slow.is_some_and(|(_, at)| at.elapsed() < TROUBLE)
        });
        change(all.entry(media_file_id).or_default());
    }

    /// The smallest height that was too slow a short while ago, and how often converting it failed.
    fn trouble_with(&self, media_file_id: i64) -> (Option<u32>, usize) {
        let all = self.inner.trouble.lock().unwrap_or_else(|p| p.into_inner());
        all.get(&media_file_id).map_or((None, 0), |t| {
            let slow = t.too_slow.filter(|(_, at)| at.elapsed() < TROUBLE).map(|(h, _)| h);
            (slow, t.failed.iter().filter(|at| at.elapsed() < TROUBLE).count())
        })
    }

    /// The server could not make a piece of this session's picture or sound: told once for a session.
    pub fn conversion_failed(&self, session: &Session) {
        if session.decision.method == Method::Transcode {
            self.trouble_was(session.media_file_id, |t| t.failed.push(Instant::now()));
        }
    }

    /// Stop making what only people who paused a while ago would watch.
    fn rest_paused(&self) {
        let sessions: Vec<Arc<Session>> =
            self.inner.sessions.lock().unwrap_or_else(|p| p.into_inner()).values().cloned().collect();
        let watched: std::collections::HashSet<*const Rendition> =
            sessions.iter().filter(|s| !s.is_resting()).flat_map(|s| s.renditions()).map(Arc::as_ptr).collect();
        for r in sessions.iter().filter(|s| s.is_resting()).flat_map(|s| s.renditions()) {
            if !watched.contains(&Arc::as_ptr(r)) {
                r.rest();
            }
        }
    }

    /// Remove what nobody uses, oldest first, then what lies far from the viewers, until the
    /// cache is under `cap` bytes. Returns the bytes in the cache afterwards.
    pub fn keep_cache_under(&self, cap: u64) -> u64 {
        let cache = self.cache_dir();
        let root = cache.join("r");
        let subs_root = cache.join("subs");
        let fonts_root = cache.join("fonts");
        let mut folders: Vec<(PathBuf, u64, std::time::SystemTime)> = std::fs::read_dir(&root)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| !e.file_name().to_string_lossy().starts_with(".evict-"))
            .map(|e| {
                let path = e.path();
                let modified = e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
                (path.clone(), folder_size(&path), modified)
            })
            .collect();
        let subs = folder_size(&subs_root);
        let fonts = folder_size(&fonts_root);
        let mut total: u64 = folders.iter().map(|f| f.1).sum::<u64>() + subs + fonts;
        if total <= cap {
            return total;
        }
        folders.sort_by_key(|f| f.2);
        for (idx, (path, size, _)) in folders.iter().enumerate() {
            if total <= cap {
                break;
            }
            // Verify under `renditions` lock that no newly started session just attached to `path`,
            // and rename it out of `r/` while holding the lock to prevent TOCTOU deletion races.
            let trash = {
                let map = self.inner.renditions.lock().unwrap_or_else(|p| p.into_inner());
                if map.values().any(|r| &r.dir == path) {
                    None
                } else {
                    let trash = root.join(format!(".evict-{}-{idx}", facts::now()));
                    std::fs::rename(path, &trash).ok().map(|()| trash)
                }
            };
            if let Some(trash) = trash
                && std::fs::remove_dir_all(&trash).is_ok()
            {
                total = total.saturating_sub(*size);
            }
        }
        if total > cap {
            let cutoff = std::time::SystemTime::now().checked_sub(Duration::from_secs(120));
            for extra_root in [&subs_root, &fonts_root] {
                let mut entries: Vec<(PathBuf, u64, std::time::SystemTime)> = std::fs::read_dir(extra_root)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
                    .map(|e| {
                        let p = e.path();
                        let m = e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
                        (p.clone(), folder_size(&p), m)
                    })
                    .filter(|(_, _, m)| cutoff.is_none_or(|c| *m < c))
                    .collect();
                entries.sort_by_key(|e| e.2);
                for (p, size, _) in entries {
                    if total <= cap {
                        break;
                    }
                    let removed =
                        if p.is_dir() { std::fs::remove_dir_all(&p).is_ok() } else { std::fs::remove_file(&p).is_ok() };
                    if removed {
                        total = total.saturating_sub(size);
                    }
                }
            }
        }
        // Still over: segments far behind or far ahead of the viewers go.
        let in_use: Vec<Arc<Rendition>> =
            self.inner.renditions.lock().unwrap_or_else(|p| p.into_inner()).values().cloned().collect();
        for r in &in_use {
            if total <= cap {
                break;
            }
            let ahead = r.spec().ahead;
            total = total.saturating_sub(r.prune(20, ahead * 2));
        }
        total
    }

    pub fn sessions(&self) -> Vec<SessionInfo> {
        let sessions = self.inner.sessions.lock().unwrap_or_else(|p| p.into_inner());
        sessions
            .values()
            .filter(|s| !s.is_leaving())
            .map(|s| SessionInfo {
                session_id: s.id.clone(),
                user_id: s.user_id,
                item_id: s.item_id,
                media_file_id: self.original_of(s.media_file_id).unwrap_or(0),
                version_id: (-s.media_file_id).max(0),
                method: s.decision.method,
                reasons: s.decision.reasons.clone(),
                hardware: s.video.as_ref().and_then(|v| match v.spec().map {
                    Map::Video { op: VideoOp::Encode(e), .. } => Some(e.hardware.name().to_string()),
                    _ => None,
                }),
                position: *s.position.lock().unwrap_or_else(|p| p.into_inner()),
                duration: s.duration,
                seconds: s.created.elapsed().as_secs(),
                counters: s.counters(),
            })
            .collect()
    }

    /// A progress report: keeps the session alive and stores the resume point. Returns true the
    /// first time the position passes the "watched" mark.
    pub fn progress(&self, session: &Session, position: f64, paused: bool, ended: bool) -> Result<bool> {
        session.set_paused(paused);
        session.touch();
        let already_done = session.done.fetch_or(ended, std::sync::atomic::Ordering::Relaxed);
        *session.position.lock().unwrap_or_else(|p| p.into_inner()) = position;
        let percent = self.inner.settings.get_int("streaming.watched_percent").clamp(50, 100) as f64 / 100.0;
        let finished = session.duration > 0.0 && position >= session.duration * percent;
        // Who goes on from the credits has seen it, however long they are.
        let finished = finished || (ended && skips::in_the_credits(&session.marks, position));
        let marked_at = *session.watched_marked.lock().unwrap_or_else(|p| p.into_inner());
        // A late report from the credits does not bring it back. Who went well back, after a jump to the
        // end by mistake or to see it again, finds the place next time.
        if finished || marked_at.is_some_and(|at| position + WELL_BACK > at) {
            self.clear_position(session.user_id, session.item_id)?;
        } else if !already_done {
            self.save_position(session.user_id, session.item_id, position, Some(session.duration))?;
        }
        let recorded = self.record_play(session, position, paused, finished);
        if let Err(e) = recorded.and_then(|played| self.it_plays(session, played)) {
            tracing::warn!(error = %e, item = session.item_id, "a play could not be recorded");
        }
        if finished {
            let mut marked = session.watched_marked.lock().unwrap_or_else(|p| p.into_inner());
            if marked.is_none() {
                *marked = Some(position);
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(crate) fn db(&self) -> &Db {
        &self.inner.db
    }

    /// Forget where a person stopped in an item: it leaves Continue watching.
    pub fn clear_position(&self, user_id: i64, item_id: i64) -> Result<()> {
        self.inner
            .db
            .write()
            .execute("DELETE FROM play_position WHERE user_id = ?1 AND item_id = ?2", params![user_id, item_id])
            .map_err(ar_db::DbError::from)?;
        Ok(())
    }

    pub fn save_position(&self, user_id: i64, item_id: i64, position: f64, duration: Option<f64>) -> Result<()> {
        self.inner
            .db
            .write()
            .execute(
                "INSERT INTO play_position (user_id, item_id, position, duration, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(user_id, item_id) DO UPDATE SET position = excluded.position, duration = excluded.duration,
                   updated_at = excluded.updated_at",
                params![user_id, item_id, position.max(0.0), duration, facts::now()],
            )
            .map_err(ar_db::DbError::from)?;
        Ok(())
    }

    /// Where a person stopped in an item. None when not started or finished.
    pub fn position(&self, user_id: i64, item_id: i64) -> Result<Option<Position>> {
        let conn = self.inner.db.read()?;
        let row = conn
            .query_row(
                "SELECT item_id, position, duration, updated_at FROM play_position WHERE user_id = ?1 AND item_id = ?2",
                [user_id, item_id],
                |r| {
                    Ok(Position { item_id: r.get(0)?, position: r.get(1)?, duration: r.get(2)?, updated_at: r.get(3)? })
                },
            )
            .optional()
            .map_err(ar_db::DbError::from)?;
        let percent = self.inner.settings.get_int("streaming.watched_percent").clamp(50, 100) as f64 / 100.0;
        Ok(row.filter(|p| p.position >= 1.0 && p.duration.is_none_or(|d| d <= 0.0 || p.position < d * percent)))
    }

    /// Items a person is in the middle of, most recent first.
    pub fn in_progress(&self, user_id: i64, limit: i64) -> Result<Vec<Position>> {
        let percent = self.inner.settings.get_int("streaming.watched_percent").clamp(50, 100) as f64 / 100.0;
        let conn = self.inner.db.read()?;
        let mut stmt = conn
            .prepare(
                "SELECT p.item_id, p.position, p.duration, p.updated_at FROM play_position p
                  WHERE p.user_id = ?1 AND p.position >= 1
                    AND (p.duration IS NULL OR p.duration <= 0 OR p.position < p.duration * ?2)
                    AND NOT EXISTS (SELECT 1 FROM watch_state w
                                     WHERE w.user_id = p.user_id AND w.item_id = p.item_id
                                       AND w.played_at >= p.updated_at)
                  ORDER BY p.updated_at DESC LIMIT ?3",
            )
            .map_err(ar_db::DbError::from)?;
        let rows = stmt
            .query_map(params![user_id, percent, limit], |r| {
                Ok(Position { item_id: r.get(0)?, position: r.get(1)?, duration: r.get(2)?, updated_at: r.get(3)? })
            })
            .map_err(ar_db::DbError::from)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(ar_db::DbError::from)?;
        Ok(rows)
    }
}

/// A WebVTT file with the line that ties its times to the stream's clock, for HLS. The header ends
/// with an empty line: without it a player takes the first cue for a part of the header.
fn with_time_map(text: &str, mpegts: u64) -> String {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let (header, rest) = match text.split_once('\n') {
        Some((first, rest)) if first.trim_start().starts_with("WEBVTT") => (first.trim_end_matches('\r'), rest),
        _ => ("WEBVTT", text),
    };
    let rest = rest.trim_start_matches(['\r', '\n']);
    format!("{header}\nX-TIMESTAMP-MAP=MPEGTS:{mpegts},LOCAL:00:00:00.000\n\n{rest}")
}

/// The choice itself (see `Streaming::tone_path`): `hardware` is what encodes this codec here.
fn tone_path_on(
    caps: &Capabilities,
    hardware: Hardware,
    source: &facts::Stream,
    codec: VideoCodec,
    metadata: bool,
) -> (Hardware, Option<ToneMap>) {
    let base = source.hdr_base().unwrap_or("hdr10");
    if base == "dovi" {
        let enc_hw = if hardware != Hardware::None && caps.encoder_works(codec.encoder(hardware)) {
            hardware
        } else {
            caps.tone_maps
                .iter()
                .map(|t| Hardware::from_name(&t.hardware))
                .find(|hw| *hw != Hardware::None && caps.encoder_works(codec.encoder(*hw)))
                .unwrap_or(Hardware::None)
        };
        return (enc_hw, Some(caps.software_tone_map()));
    }
    let tested = match base {
        "hlg" => "hlg",
        "hdr10" if !metadata => "hdr10-plain",
        _ => "hdr10",
    };
    let too_slow = caps
        .tone_maps
        .iter()
        .any(|t| t.source == tested && t.error.as_deref().is_some_and(|e| e.starts_with("too slow")));
    caps.tone_maps
        .iter()
        .filter(|t| t.works && t.source == tested)
        .map(|t| (Hardware::from_name(&t.hardware), t.method))
        .filter(|(hw, _)| caps.encoder_works(codec.encoder(*hw)))
        .map(|(hw, method)| (hw, Some(method)))
        .next()
        .unwrap_or(if too_slow && hardware != Hardware::None {
            (hardware, None)
        } else {
            let enc_hw = if hardware != Hardware::None && caps.encoder_works(codec.encoder(hardware)) {
                hardware
            } else {
                Hardware::None
            };
            (enc_hw, Some(caps.software_tone_map()))
        })
}

#[cfg(test)]
mod tone_path_tests {
    use super::*;
    use crate::caps::{EncoderTest, ToneMapTest};

    /// What a Celeron J4125 said: Quick Sync changes nothing, the same chip through VA-API does HDR10
    /// and not HLG, and the filter on the processor runs at a fifth of the speed.
    fn celeron(plain: bool) -> Capabilities {
        let way = |source: &str, hardware: &str, method, error: Option<&str>| ToneMapTest {
            source: source.into(),
            hardware: hardware.into(),
            method,
            speed: None,
            lift: None,
            brightness_off: None,
            works: error.is_none(),
            error: error.map(str::to_string),
        };
        let mut tone_maps = Vec::new();
        for source in ["hdr10", "hdr10-plain", "hlg"] {
            let vaapi = source == "hdr10" || (source == "hdr10-plain" && plain);
            tone_maps.push(way(source, "qsv", ToneMap::Hardware, Some("the colours were not changed")));
            tone_maps.push(way(source, "vaapi", ToneMap::Hardware, (!vaapi).then_some("no packets")));
            tone_maps.push(way(source, "vaapi", ToneMap::Tonemapx, Some("too slow: 4K at 0.2 times")));
            tone_maps.push(way(source, "qsv", ToneMap::Tonemapx, Some("too slow: 4K at 0.1 times")));
        }
        let encoders = ["h264_qsv", "h264_vaapi"].map(|e| EncoderTest {
            encoder: e.into(),
            hardware: None,
            works: true,
            fps: None,
            error: None,
        });
        Capabilities { tone_maps, encoders: encoders.to_vec(), hardware: Some("qsv".into()), ..Default::default() }
    }

    fn film(hdr: &str, profile: Option<u32>) -> facts::Stream {
        facts::Stream { hdr: Some(hdr.into()), dovi_profile: profile, ..Default::default() }
    }

    #[test]
    fn a_small_chip_uses_the_way_that_works_and_never_the_slow_one() {
        let path =
            |c: &Capabilities, f: &facts::Stream, light| tone_path_on(c, Hardware::Qsv, f, VideoCodec::H264, light);
        let (both, only) = (celeron(true), celeron(false));
        let on_chip = (Hardware::Vaapi, Some(ToneMap::Hardware));
        assert_eq!(path(&both, &film("hdr10", None), true), on_chip);
        assert_eq!(path(&both, &film("hdr10", None), false), on_chip);
        assert_eq!(
            path(&both, &film("dovi", Some(8)), true),
            (Hardware::Qsv, Some(ToneMap::Basic)),
            "no word of its base layer: reshape on processor, encode on GPU"
        );
        assert_eq!(path(&both, &film("dovi", Some(7)), true), on_chip);
        // Pale, but it plays.
        assert_eq!(path(&only, &film("hdr10", None), false), (Hardware::Qsv, None));
        assert_eq!(path(&both, &film("hlg", None), true), (Hardware::Qsv, None));
        // Its colours made stronger on the chip are near enough: HLG goes that way, and nothing else does.
        let mut hlg = celeron(true);
        let lift = Some(crate::command::Lift { contrast: 90, saturation: 150, ..crate::command::Lift::NONE });
        let way = ToneMapTest { method: ToneMap::Colours, lift, works: true, error: None, ..hlg.tone_maps[9].clone() };
        hlg.tone_maps.push(way);
        assert_eq!(path(&hlg, &film("hlg", None), true), (Hardware::Vaapi, Some(ToneMap::Colours)));
        assert_eq!((hlg.colours(Hardware::Vaapi), hlg.lift(Hardware::Vaapi, true)), (lift, None));
        assert_eq!(path(&hlg, &film("hdr10", None), true), on_chip);
        // Dolby Vision alone: always try converting on the processor with the GPU encoder.
        let mut with_tonemapx = both;
        with_tonemapx.filters.push(("tonemapx".into(), true));
        assert_eq!(path(&with_tonemapx, &film("dovi", Some(5)), true), (Hardware::Qsv, Some(ToneMap::Tonemapx)));
    }
}

#[cfg(test)]
mod trouble_tests {
    use super::*;

    /// A server with one film the client can only have converted: 1080p in a codec it does not know.
    fn server(hdr: Option<&str>) -> Streaming {
        server_with(hdr, (1920, 1080))
    }

    fn server_with(hdr: Option<&str>, size: (u32, u32)) -> Streaming {
        let db = Db::open_temp().unwrap();
        let settings = Settings::load(db.clone()).unwrap();
        settings.set("streaming.enabled", serde_json::json!(true)).unwrap();
        settings.set("streaming.max_conversions", serde_json::json!(4)).unwrap();
        // No encoder can be tested with it; nothing here runs one.
        settings.set("streaming.ffmpeg_path", serde_json::json!("/nowhere/ffmpeg")).unwrap();
        let dir = db.path().parent().unwrap().to_path_buf();
        let film = dir.join("film.mkv");
        std::fs::write(&film, "a film").unwrap();
        let stamp = facts::file_stamp(&film).unwrap();
        let video = facts::Stream {
            kind: "video".into(),
            codec: "vc1".into(),
            width: Some(size.0),
            height: Some(size.1),
            hdr: hdr.map(str::to_string),
            dovi_profile: hdr.map(|_| 5),
            ..Default::default()
        };
        let facts = MediaFacts {
            container: "matroska".into(),
            duration: 600.0,
            start_time: 0.0,
            bit_rate: Some(20_000_000),
            streams: vec![video],
            chapters: vec![],
            begin_in: None,
        };
        let conn = db.write();
        conn.execute_batch(
            "INSERT INTO user (id, username, password_hash, role, created_at) VALUES (1, 'sam', '', 'user', 0);
             INSERT INTO library (id, name, kind, folder, quality_profile_id, created_at)
               SELECT 1, 'Movies', 'movie', 'movies', id, 0 FROM quality_profile LIMIT 1;
             INSERT INTO title (id, kind, library_id, name, sort_name, added_at) VALUES (1, 'movie', 1, 'Film', 'film', 1);
             INSERT INTO item (id, title_id, kind, state, state_changed_at) VALUES (1, 1, 'movie', 'on_disk', 0);
             INSERT INTO media_file (id, item_id, library_id, path, size_bytes, added_at) VALUES (1, 1, 1, 'film.mkv', 6, 1);",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO media_facts (media_file_id, size_bytes, modified_at, read_at, facts, keyframes_from)
             VALUES (1, ?1, ?2, 1, ?3, 'none')",
            ar_db::rusqlite::params![stamp.0, stamp.1, serde_json::to_string(&facts).unwrap()],
        )
        .unwrap();
        drop(conn);
        Streaming::new(db, settings, dir, Arc::new(move |_| Some((film.clone(), 1))))
    }

    async fn start(streaming: &Streaming) -> Result<Started> {
        start_at(streaming, None).await
    }

    async fn start_at(streaming: &Streaming, quality: Option<&str>) -> Result<Started> {
        let profile = serde_json::json!({
            "containers": ["mp4"], "video": [{"codec": "h264", "bitDepth": [8]}],
            "audio": [{"codec": "aac", "maxChannels": 2}]
        });
        let request = StartRequest {
            item_id: 1,
            quality: quality.map(str::to_string),
            profile: serde_json::from_value(profile).unwrap(),
            ..Default::default()
        };
        streaming.start(1, request, 0).await
    }

    /// What the start-up test finds on a small NAS: tone mapping on the processor is too slow.
    fn is_a_small_nas(streaming: &Streaming) {
        let slow = caps::ToneMapTest {
            source: "hdr10".into(),
            hardware: "vaapi".into(),
            method: ToneMap::Tonemapx,
            speed: Some(0.4),
            lift: None,
            brightness_off: None,
            works: false,
            error: Some("too slow".into()),
        };
        *streaming.inner.caps.write().unwrap() = Some(Capabilities { tone_maps: vec![slow], ..Default::default() });
    }

    /// An ffmpeg that makes a small picture of any film at this many times the speed of watching.
    #[cfg(unix)]
    fn makes_at(streaming: &Streaming, speed: &str) {
        use std::os::unix::fs::PermissionsExt;
        let ffmpeg = streaming.inner.data_dir.join(format!("ffmpeg-{speed}"));
        let film = "testsrc=size=320x180:rate=10:duration=600";
        let text = format!(
            "#!/bin/sh
for a do shift
  case \"$before\" in
    -i) set -- \"$@\" \"{film}\";;
    -vf) set -- \"$@\" format=yuv420p;;
    *) if [ \"$a\" = -i ]; then set -- \"$@\" -readrate {speed} -readrate_initial_burst 0 -f lavfi; fi
       set -- \"$@\" \"$a\";;
  esac
  before=$a
done
exec ffmpeg \"$@\"
"
        );
        std::fs::write(&ffmpeg, text).unwrap();
        std::fs::set_permissions(&ffmpeg, std::fs::Permissions::from_mode(0o755)).unwrap();
        streaming.inner.settings.set("streaming.ffmpeg_path", serde_json::json!(ffmpeg.to_string_lossy())).unwrap();
    }

    #[tokio::test]
    async fn on_a_small_nas_dolby_vision_begins_at_the_size_its_source_allows() {
        for (size, height) in [((1920, 1080), 720), ((3840, 2160), 480), ((3840, 1600), 480)] {
            let streaming = server_with(Some("dovi"), size);
            is_a_small_nas(&streaming);
            for _ in 0..2 {
                let made = start(&streaming).await.unwrap();
                assert_eq!(made.decision.video.as_ref().unwrap().height, Some(height), "{size:?}");
                assert!(!made.decision.reasons.contains(&"quality_chosen"));
                assert_eq!(made.decision.reasons.contains(&"server_slow"), height == 480);
                streaming.end(&made.session_id);
            }
        }
        // A machine that is fast enough, and a film that is not Dolby Vision 5, keep their size.
        let fast = server_with(Some("dovi"), (3840, 2160));
        assert_ne!(start(&fast).await.unwrap().decision.video.unwrap().height, Some(480));
        let plain = server_with(None, (3840, 2160));
        is_a_small_nas(&plain);
        assert_ne!(start(&plain).await.unwrap().decision.video.unwrap().height, Some(480));
    }

    #[tokio::test]
    async fn what_a_try_taught_holds_for_films_as_large_and_not_for_good() {
        let streaming = server_with(Some("dovi"), (3840, 2160));
        is_a_small_nas(&streaming);
        let learned = |pixels: u64, keeps_up, at| {
            *streaming.inner.learned.lock().unwrap() = Some(Learned { pixels, keeps_up, at });
        };
        let now = Instant::now();
        learned(3840 * 1600, false, now);
        assert!(matches!(start(&streaming).await, Err(Error::NotPlayable(why)) if why == TOO_SLOW_DOVI));
        assert!(streaming.inner.sessions.lock().unwrap().is_empty());
        // A larger film that was too slow says nothing about this one, nor does one from a while ago.
        learned(7680 * 4320, false, now);
        assert!(start(&streaming).await.is_ok());
        learned(3840 * 2160, false, now - LEARNED);
        assert!(start(&streaming).await.is_ok());
        // The viewer's own size waits for a try that went well.
        *streaming.inner.learned.lock().unwrap() = None;
        let height = |s: Started| s.decision.video.unwrap().height;
        assert_eq!(height(start_at(&streaming, Some("1080p")).await.unwrap()), Some(480));
        learned(3840 * 2160, true, now);
        assert_eq!(height(start_at(&streaming, Some("1080p")).await.unwrap()), Some(1080));
        assert_eq!(height(start(&streaming).await.unwrap()), Some(480));
    }

    /// The speeds are those measured on the reference NAS, and one that is enough.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_film_too_large_for_the_machine_is_said_so_within_seconds() {
        if std::process::Command::new("ffmpeg").arg("-version").output().is_err() {
            eprintln!("ffmpeg is not installed; skipped");
            return;
        }
        let (slow, fast) = (server_with(Some("dovi"), (3840, 2160)), server_with(Some("dovi"), (3840, 2160)));
        for (streaming, speed) in [(&slow, "0.747"), (&fast, "1.5")] {
            is_a_small_nas(streaming);
            makes_at(streaming, speed);
        }
        // A viewer who leaves before the answer leaves nothing behind.
        assert!(tokio::time::timeout(Duration::from_secs(2), start(&slow)).await.is_err());
        assert!(slow.inner.sessions.lock().unwrap().is_empty());
        let begun = Instant::now();
        let (told, plays) = tokio::join!(start(&slow), start(&fast));
        let waited = begun.elapsed();
        assert!(matches!(told, Err(Error::NotPlayable(why)) if why == TOO_SLOW_DOVI), "{:?}", told.err());
        eprintln!("the sentence came after {:.1} s", waited.as_secs_f64());
        assert!(waited < TRY, "{waited:?}");
        assert!(slow.inner.sessions.lock().unwrap().is_empty(), "nothing goes on");
        assert_eq!(slow.learned(3840 * 2160), Some(false));
        let again = Instant::now();
        assert!(start(&slow).await.is_err());
        assert!(again.elapsed() < Duration::from_secs(1), "known now");
        let session = fast.by_id(&plays.unwrap().session_id).unwrap();
        assert!(session.video.as_ref().unwrap().ready_from(0.0) >= 3.0, "what the try made is there to watch");
        assert_eq!(fast.learned(3840 * 2160), Some(true));
        fast.end(&session.id);
    }

    #[tokio::test]
    async fn what_was_too_slow_is_made_smaller_and_then_the_viewer_is_told() {
        for (hdr, sentence) in [(None, TOO_SLOW), (Some("dovi"), TOO_SLOW_DOVI)] {
            let streaming = server(hdr);
            let first = start(&streaming).await.unwrap();
            assert!(!first.decision.reasons.contains(&"server_slow"));
            for (slow, smaller) in [(1080, 720), (720, 480)] {
                streaming.trouble_was(1, |t| t.too_slow = Some((slow, Instant::now())));
                let next = start(&streaming).await.unwrap();
                assert_eq!(next.decision.video.as_ref().unwrap().height, Some(smaller));
                assert!(next.decision.reasons.contains(&"server_slow"), "{:?}", next.decision.reasons);
                assert!(!next.decision.reasons.contains(&"quality_chosen"));
                streaming.end(&next.session_id);
            }
            streaming.trouble_was(1, |t| t.too_slow = Some((480, Instant::now())));
            assert!(matches!(start(&streaming).await, Err(Error::NotPlayable(why)) if why == sentence));
            // Never for good: a while later it is tried again.
            streaming.trouble_was(1, |t| t.too_slow = Some((480, Instant::now() - TROUBLE)));
            assert!(start(&streaming).await.is_ok());
        }
    }

    #[tokio::test]
    async fn a_conversion_that_fails_twice_is_said_to_be_impossible() {
        let streaming = server(None);
        for _ in 0..2 {
            let id = start(&streaming).await.unwrap().session_id;
            let session = streaming.by_id(&id).unwrap();
            streaming.conversion_failed(&session);
            streaming.end(&id);
        }
        assert!(matches!(start(&streaming).await, Err(Error::NotPlayable(why)) if why == CANNOT_CONVERT));
    }

    #[tokio::test]
    async fn a_stream_that_was_given_up_keeps_nobody_out() {
        let streaming = server(None);
        streaming.inner.settings.set("streaming.max_conversions", serde_json::json!(1)).unwrap();
        let id = start(&streaming).await.unwrap().session_id;
        assert!(streaming.units_in_use() > 0.0);
        streaming.by_id(&id).unwrap().video.as_ref().unwrap().give_up();
        assert_eq!(streaming.units_in_use(), 0.0);
    }
}

#[cfg(test)]
mod time_map_tests {
    #[test]
    fn the_first_cue_is_apart_from_the_header() {
        let wanted = "WEBVTT\nX-TIMESTAMP-MAP=MPEGTS:900000,LOCAL:00:00:00.000\n\n00:01.000 --> 00:03.000\nHello\n";
        for text in [
            "WEBVTT\n\n00:01.000 --> 00:03.000\nHello\n",
            "\u{feff}WEBVTT\r\n\r\n00:01.000 --> 00:03.000\nHello\n",
            "00:01.000 --> 00:03.000\nHello\n",
        ] {
            assert_eq!(super::with_time_map(text, 900_000), wanted);
        }
    }
}

fn folder_size(path: &Path) -> u64 {
    let Ok(meta) = std::fs::metadata(path) else { return 0 };
    if meta.is_file() {
        return meta.len();
    }
    std::fs::read_dir(path).into_iter().flatten().flatten().map(|e| folder_size(&e.path())).sum()
}

/// What a session costs the machine, in 1080p conversions: nothing for a remux; a conversion by
/// the size it makes, plus a little for decoding a larger source and tone mapping. Measured in
/// Docker on 12 cores (docs/streaming/measurements.md): the encoder is most of the work, and
/// 6 conversions of a 4K HDR file to 1080p (7 is the edge) cost about what 9 of a 1080p HDR file do.
pub fn cost(facts: &MediaFacts, decision: &Decision) -> f64 {
    cost_on(facts, decision, false)
}

/// The same on an Intel GPU (Quick Sync, VA-API), where decoding a large source and tone mapping
/// run on the same engine as the encoder and weigh more. Measured on a Celeron J4125 (section 15):
/// 1080p HEVC to H.264 127 frames a second, 4K HDR10 to 1080p SDR with tone mapping 55, so a 4K
/// HDR conversion costs 127 / 55 = 2.3: 1 for the picture made, 0.3 for each 1080p of source past
/// the first, 0.1 for each 1080p of source tone mapped.
pub fn cost_on(facts: &MediaFacts, decision: &Decision, intel_gpu: bool) -> f64 {
    if decision.method != Method::Transcode {
        return 0.0;
    }
    let pixels = |h: u32| (h as f64 / 1080.0).powi(2);
    let out = decision.video.as_ref().and_then(|v| v.height).unwrap_or(1080);
    let source = facts.video().and_then(|v| v.height).unwrap_or(1080);
    let tone_map = decision.video.as_ref().is_some_and(|v| v.tone_map);
    if intel_gpu {
        let mut units = pixels(out).max(0.3) + 0.3 * (pixels(source) - 1.0).max(0.0);
        if tone_map {
            units += 0.1 * pixels(source);
        }
        return units;
    }
    let mut units = pixels(out).max(0.3) + 0.1 * pixels(source);
    if tone_map {
        units += 0.1 * pixels(source);
    }
    units
}

impl Streaming {
    /// 1080p conversions this machine keeps up with: the setting when set, else from the
    /// encoder test (24 frames a second each, half of the machine kept for decoding and the rest).
    pub fn budget(&self) -> usize {
        let set = self.inner.settings.get_int("streaming.max_conversions");
        if set > 0 {
            return set as usize;
        }
        self.measured_budget()
    }

    /// Whether conversions run on an Intel GPU (Quick Sync or VA-API): decoding, scaling, tone
    /// mapping and encoding all on the GPU.
    fn intel_gpu(&self) -> bool {
        self.capabilities().and_then(|c| c.hardware).is_some_and(|h| h == "qsv" || h == "vaapi")
    }

    /// What a session costs here (see `cost` and `cost_on`).
    fn cost(&self, facts: &MediaFacts, decision: &Decision, metadata: bool) -> f64 {
        let mut units = cost_on(facts, decision, self.intel_gpu());
        // Tone mapping on the processor beside the GPU: counted as one conversion of that size more.
        if let (Some(plan), Some(source)) = (decision.video.as_ref().filter(|v| v.tone_map), facts.video()) {
            let codec = if plan.codec == "hevc" { VideoCodec::Hevc } else { VideoCodec::H264 };
            let (hardware, how) = self.tone_path(source, codec, metadata);
            if hardware != Hardware::None && how.is_some_and(|h| !h.on_the_chip()) {
                units += (plan.height.unwrap_or(1080) as f64 / 1080.0).powi(2);
            }
        }
        units
    }

    /// 1080p conversions this machine keeps up with, from the encoder test.
    ///
    /// On an Intel GPU, from what the real path does: a real 1080p HEVC conversion ran at 0.92 of
    /// the test's frames a second on a J4125 (127 against 138), and each conversion needs 24
    /// frames a second with a fifth to spare, so it keeps ahead of the viewer. Elsewhere, 24 frames
    /// a second each with half of the machine kept for decoding and the rest (measured in Docker).
    pub fn measured_budget(&self) -> usize {
        let fps = self.capabilities().and_then(|c| c.fps_1080).unwrap_or(48.0);
        let budget = if self.intel_gpu() { fps * 0.92 / (24.0 * 1.2) } else { fps / 24.0 / 2.0 };
        (budget.floor() as usize).max(1)
    }

    /// Whether the very same conversion of the file runs for someone now.
    fn is_made(&self, media_file_id: i64, decision: &Decision) -> bool {
        let burned = |d: &Decision| d.subtitle.as_ref().filter(|s| s.action == "burn").map(|s| s.index);
        let sessions = self.inner.sessions.lock().unwrap_or_else(|p| p.into_inner());
        sessions.values().any(|s| {
            s.media_file_id == media_file_id
                && !s.is_resting()
                && s.decision.method == decision.method
                && s.decision.video == decision.video
                && burned(&s.decision) == burned(decision)
        })
    }

    /// The conversion work of the unique video renditions now playing, in 1080p conversions.
    /// Someone who paused a while ago is not counted.
    fn units_in_use(&self) -> f64 {
        let sessions = self.inner.sessions.lock().unwrap_or_else(|p| p.into_inner());
        let mut seen = std::collections::HashSet::new();
        let mut sum = 0.0;
        for s in sessions.values().filter(|s| !s.is_resting()) {
            match &s.video {
                // Nothing is made for it any more.
                Some(v) if v.gave_up() => {}
                Some(v) => {
                    if seen.insert(Arc::as_ptr(v) as usize) {
                        sum += s.cost;
                    }
                }
                None => sum += s.cost,
            }
        }
        sum
    }

    /// For Now playing and the harness, in 1080p conversions: the budget, what the sessions playing
    /// cost, and what the runs working right now cost, a download being prepared among them.
    pub fn load(&self) -> (f64, f64, f64) {
        let preparing = self.preparing().filter(|p| !p.paused).map_or(0.0, |p| p.cost);
        (
            self.inner.load.budget.load(std::sync::atomic::Ordering::SeqCst) as f64 / 100.0,
            self.units_in_use(),
            self.working_for_viewers() + preparing,
        )
    }

    /// What is being converted for people who watch, at this moment, in 1080p conversions.
    fn working_for_viewers(&self) -> f64 {
        self.inner.load.working.load(std::sync::atomic::Ordering::SeqCst) as f64 / 100.0
    }

    /// Whether preparing a download that costs this much has to step aside: people watch, and what is
    /// converted for them now (or about to start) leaves no room for it in the budget. A stream made
    /// far enough ahead of its viewer rests and leaves room. The other way round it never counts:
    /// nobody is told the server is busy because of a download.
    pub fn viewers_need_the_machine(&self, cost: f64) -> bool {
        let live = self.working_for_viewers() + *self.inner.reserved.lock().unwrap_or_else(|p| p.into_inner());
        live > 0.0 && live + cost > self.budget() as f64 + 0.01
    }
}

/// The episode after another, for Up next.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NextItem {
    pub item_id: i64,
    pub name: Option<String>,
    pub season_number: Option<i64>,
    pub episode_number: Option<i64>,
}

impl Streaming {
    /// The next episode of the same series that has a file, after `item_id`; None for a movie
    /// or the last episode. Specials (season 0) are left out.
    pub fn next_item(&self, item_id: i64) -> Result<Option<NextItem>> {
        let conn = self.inner.db.read()?;
        let next = conn
            .query_row(
                "SELECT n.id, n.name, n.season_number, n.episode_number
                   FROM item i JOIN item n ON n.title_id = i.title_id AND n.kind = 'episode'
                  WHERE i.id = ?1 AND i.kind = 'episode' AND n.season_number > 0
                    AND (n.season_number, n.episode_number) > (i.season_number, i.episode_number)
                    AND EXISTS (SELECT 1 FROM media_file f WHERE f.item_id = n.id AND f.deleted_at IS NULL)
                  ORDER BY n.season_number, n.episode_number LIMIT 1",
                [item_id],
                |r| {
                    Ok(NextItem {
                        item_id: r.get(0)?,
                        name: r.get(1)?,
                        season_number: r.get(2)?,
                        episode_number: r.get(3)?,
                    })
                },
            )
            .optional()
            .map_err(ar_db::DbError::from)?;
        Ok(next)
    }
}

#[cfg(test)]
mod cost_tests {
    use super::*;
    use crate::facts::Stream;
    use crate::plan::{Choice, devices};

    fn film(height: u32, hdr: bool) -> MediaFacts {
        let v = Stream {
            kind: "video".into(),
            codec: "hevc".into(),
            height: Some(height),
            width: Some(height * 16 / 9),
            bit_depth: Some(10),
            hdr: hdr.then(|| "hdr10".to_string()),
            ..Default::default()
        };
        MediaFacts { container: "matroska,webm".into(), duration: 60.0, streams: vec![v], ..Default::default() }
    }

    /// The costs on an Intel GPU, against what a J4125 measured (section 15).
    #[test]
    fn intel_gpu_costs() {
        let mut browser = devices::browser();
        browser.display_height = Some(2160);
        let at = |facts: &MediaFacts, height: Option<u32>| {
            let d = plan::decide(facts, &browser, &Choice { max_height: height, ..Default::default() });
            (d.video.as_ref().and_then(|v| v.height), (cost_on(facts, &d, true) * 100.0).round() / 100.0)
        };
        let hdr4k = film(2160, true);
        assert_eq!(at(&hdr4k, None), (Some(2160), 5.3));
        assert_eq!(at(&hdr4k, Some(1440)), (Some(1440), 3.08));
        // 127 / 55 frames a second, measured.
        assert_eq!(at(&hdr4k, Some(1080)), (Some(1080), 2.3));
        assert_eq!(at(&hdr4k, Some(720)), (Some(720), 1.74));
        // The unit: 1080p HEVC to 1080p H.264.
        assert_eq!(at(&film(1080, false), None), (Some(1080), 1.0));
    }
}
