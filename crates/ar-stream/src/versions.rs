//! Versions of a film kept beside the original: what a conversion profile made. They lie in a hidden
//! folder of the library; the original is never changed, moved or deleted here.
//!
//! One is made at a time, while nobody watches. A version is played and downloaded like any other
//! file: everywhere in this crate that takes the id of a media file, minus the id of a version stands
//! for that version.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use ar_db::DbError;
use ar_db::rusqlite::{self, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::command::{self, Container, Hardware, Job, Map, Output, SubtitleFormat, VideoCodec, VideoEncode, VideoOp};
use crate::conversion::{self, Picture, Work};
use crate::facts::{self, MediaFacts, Stream};
use crate::look::{self, Seen};
use crate::pieces::{self, Original, Plan};
use crate::plan::{self, Choice, Decision, Method};
use crate::reading::{Pace, ReadTo};
use crate::recovery::{Next, Way};
use crate::{Error, Result, StartRequest, Streaming, keyframes, offline, offline_queue, plain};

/// The folder inside a library that holds the versions: hidden, so that Plex and Jellyfin pass it over.
pub const FOLDER: &str = ".alphareign-versions";
const FILM: &str = "film.mp4";
/// The folder of a half-made version, before its id.
const MAKING: &str = ".making-";
/// The subtitles that lie beside a film are read.
const SUBTITLES_READ: &str = ".subtitles-read";
/// What lies beside the film (styled and picture subtitles, fonts) is numbered from here on, in the
/// original's order.
pub const SIDE: u32 = 1000;

/// So many versions of existing files a profile makes before somebody has to look at them.
pub const FIRST: i64 = 5;

/// The sample before a film is made: so many pieces of so many seconds.
const PIECES: usize = 8;
const PIECE: f64 = 10.0;
/// A sample with more megabits a second is made again at the next lower quality.
const TOO_MANY_MBPS: f64 = 10.0;
const NEXT_QUALITY: u32 = 3;
/// It never goes below this one: a picture that is clearly worse helps nobody.
const LAST_QUALITY: u32 = 30;
/// A version is to be at most this much of its original's size.
const AS_LARGE: f64 = 1.05;
/// `only_smaller`: at most this much of the original's size.
pub(crate) const SMALLER: f64 = 0.75;
/// The picture of a version is compared with the original's at so many places.
const PLACES: usize = 20;
/// A film that would take longer is left alone.
const TOO_LONG_HOURS: f64 = 24.0;
/// An original that was replaced and is kept may be put back: its versions stay for a day.
const GRACE: i64 = 86_400;
/// One that did not fit is tried again when there is so much more room.
const MORE_ROOM: u64 = 128 << 20;
/// The same for one that filled the disk while it was made.
const MORE_AFTER_FULL: u64 = 1 << 30;

/// How many versions of existing files the profile `p` made as it is now.
const FIRST_MADE: &str = "(SELECT count(*) FROM media_version r WHERE r.profile_id = p.id AND r.existing = 1
      AND r.state = 'ready' AND r.again = 0 AND r.settings = p.settings)";

/// The folder of a library, by its id.
pub type LibraryRoot = Arc<dyn Fn(i64) -> Option<PathBuf> + Send + Sync>;

/// The version being made now.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Making {
    pub id: i64,
    /// sample, convert or check.
    pub step: &'static str,
    /// 0 to 1, of this step.
    pub progress: f64,
    /// Times the speed of watching, when it is known.
    pub speed: Option<f64>,
    pub seconds_left: Option<i64>,
    /// Of all steps, without the time it stood still.
    #[serde(skip)]
    worked: Duration,
    /// Seconds of film that this step has after the run of now.
    #[serde(skip)]
    after: f64,
}

/// What a client may choose from: the original (id 0) and its versions.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionInfo {
    pub version_id: i64,
    /// The name of the profile; null for the original.
    pub name: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub codec: Option<String>,
    pub hdr: Option<String>,
    pub size_bytes: i64,
    /// Bits a second, all together.
    pub bitrate: Option<u64>,
}

/// One line of the lists for the owner.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionRow {
    pub id: i64,
    pub item_id: i64,
    pub title_id: Option<i64>,
    pub title_name: Option<String>,
    pub season_number: Option<i64>,
    pub episode_number: Option<i64>,
    pub item_name: Option<String>,
    pub profile_id: Option<i64>,
    pub name: String,
    pub state: String,
    pub reason: Option<String>,
    pub size_bytes: Option<i64>,
    pub source_bytes: Option<i64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub copied: bool,
    /// It is made anew, and in use until then.
    pub again: bool,
    /// Devices of different kinds could not play it, so it is not sent any more.
    pub play_failed: bool,
    /// The devices that could not play it. Others get it.
    pub failed_on: Vec<String>,
    pub updated_at: i64,
}

struct Row {
    id: i64,
    media_file_id: i64,
    library_id: i64,
    profile_id: Option<i64>,
    /// One is there and stays in use until this one is made.
    again: bool,
    /// A file rule asked for it: the original is not wanted as it is.
    for_rule: bool,
}

/// A device, for what it could not play.
#[derive(Debug, Clone)]
pub(crate) struct Device {
    pub key: String,
    /// What it says it plays: devices that say the same are of one kind.
    pub kind: String,
}

impl Device {
    pub fn new(user_id: i64, viewer: &crate::plays::Viewer, profile: &plan::Profile) -> Device {
        Device { key: Self::key_of(user_id, viewer), kind: kind_of(profile) }
    }

    pub fn key_of(user_id: i64, viewer: &crate::plays::Viewer) -> String {
        device_key(user_id, viewer.device_id, &viewer.device)
    }
}

/// The one name of a device for everything kept about it: what it could not play, and its downloads. A
/// browser has no number, so it is the person's browser of that name.
pub fn device_key(user_id: i64, device_id: Option<i64>, name: &str) -> String {
    device_id.map_or_else(|| format!("u:{user_id}:{name}"), |id| format!("d:{id}"))
}

pub(crate) fn kind_of(profile: &plan::Profile) -> String {
    serde_json::to_string(&(&profile.containers, &profile.video, &profile.audio)).unwrap_or_default()
}

/// The original (its id) or a version (minus its id), as something to play.
pub(crate) struct Candidate {
    pub file: i64,
    pub info: VersionInfo,
    pub facts: MediaFacts,
    /// Its keyframes are known: it can be repackaged without encoding.
    pub indexed: bool,
    /// This device could not play it: it is sent only when somebody chooses it.
    pub left_out: bool,
}

/// What a start plays.
pub(crate) struct Chosen {
    pub file: i64,
    pub after: Option<Next>,
    pub versions: Vec<VersionInfo>,
}

enum Outcome {
    Ready,
    Left(String),
    /// Not now: it waits again.
    Later,
}

/// One way to make the picture, from the quickest to the surest.
type Ways = Vec<Option<VideoEncode>>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Sampled {
    way: usize,
    quality: u32,
    /// Of the picture, a second.
    pub bits: f64,
    /// Times the speed of watching.
    pub speed: f64,
    /// Its quality was lowered, or should have been even more, to stay within the original's size.
    held: Held,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Held {
    No,
    Lowered,
    /// Even the lowest quality is larger.
    InVain,
}

/// Bits a second the picture of a version may have, so that the version is about as large as its original
/// at most. None: the profile takes only what becomes smaller anyway.
pub(crate) fn most_bits(settings: &conversion::Settings, bytes: i64, duration: f64, sound: f64) -> Option<f64> {
    let whole = bytes as f64 * AS_LARGE * 8.0 / duration.max(0.1);
    (!settings.only_smaller).then(|| (whole - sound).max(1.0))
}

/// What came of the look at a version.
struct Checked {
    facts: MediaFacts,
    places: usize,
    likeness: f64,
    detail: f64,
}

struct MakingGuard<'a>(&'a Streaming);

impl Drop for MakingGuard<'_> {
    fn drop(&mut self) {
        *self.0.making_now() = None;
    }
}

fn io(e: std::io::Error) -> Error {
    if e.kind() == std::io::ErrorKind::StorageFull { Error::DiskFull } else { Error::Io(e.to_string()) }
}

/// The stream as ffmpeg has to know it for this work, and as the version's own facts name it.
fn shown(source: &Stream, op: &VideoOp) -> Stream {
    let mut out = source.clone();
    let keeps_dolby = match op {
        VideoOp::Copy => matches!(source.dovi_profile, Some(5 | 8)),
        VideoOp::Encode(e) => e.tone_map.is_some(),
    };
    if out.hdr.as_deref() == Some("dovi") && !keeps_dolby {
        out.hdr = source.hdr_base().filter(|b| *b != "sdr" && *b != "dovi").map(str::to_string);
        (out.dovi_profile, out.dovi_compat) = (None, None);
    }
    out
}

/// Whether a folder of the table is one of ours: nothing else is ever deleted.
fn is_ours(folder: &str) -> bool {
    let parts: Vec<&str> = folder.split('/').collect();
    matches!(parts[..], [root, one] if root == FOLDER && !one.is_empty() && !one.starts_with('.') && !one.contains('\\'))
}

impl Streaming {
    /// Where the library folders are. Without it no versions are made or found.
    pub fn set_library_root(&self, root: LibraryRoot) {
        let _ = self.inner.library_root.set(root);
    }

    fn library_root(&self, library_id: i64) -> Option<PathBuf> {
        self.inner.library_root.get().and_then(|root| root(library_id))
    }

    fn making_now(&self) -> std::sync::MutexGuard<'_, Option<Making>> {
        self.inner.making.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn making(&self) -> Option<Making> {
        self.making_now().clone()
    }

    fn step(&self, id: i64, step: &'static str) {
        let worked = self.making().filter(|m| m.id == id).map_or(Duration::ZERO, |m| m.worked);
        *self.making_now() =
            Some(Making { id, step, progress: 0.0, speed: None, seconds_left: None, worked, after: 0.0 });
    }

    /// So many seconds of film are left in this step after the next run.
    pub(crate) fn still_to_make(&self, seconds: f64) {
        if let Some(m) = self.making_now().as_mut() {
            m.after = seconds;
        }
    }

    /// What making versions waits for now: `paused` (by the owner), `playback` (somebody watches),
    /// `download` (one is prepared for a device), `night` (the small work of the night comes first), or nothing.
    pub fn versions_wait_for(&self) -> Option<&'static str> {
        if self.inner.settings.get_bool("streaming.versions_paused") {
            return Some("paused");
        }
        let night = || (self.is_night_now() && self.inner.night_work.load(Ordering::Relaxed)).then_some("night");
        self.watched_or_preparing().or_else(night)
    }

    /// Somebody watches, or a download is prepared for a device.
    pub(crate) fn watched_or_preparing(&self) -> Option<&'static str> {
        let watched = self.inner.sessions.lock().unwrap_or_else(|p| p.into_inner()).values().any(|s| !s.is_resting());
        if watched || *self.inner.reserved.lock().unwrap_or_else(|p| p.into_inner()) > 0.0 {
            return Some("playback");
        }
        self.preparing().is_some().then_some("download")
    }

    /// Whether the next version found no room on its disk at the last look.
    pub fn versions_need_room(&self) -> bool {
        self.inner.versions_need_room.load(Ordering::Relaxed)
    }

    // ----- the versions there are ------------------------------------------------------------

    /// The file of a version and its item, while its original is the one it was made from.
    pub(crate) fn version_file(&self, id: i64) -> Option<(PathBuf, i64)> {
        let row: (i64, String, i64) = self
            .db()
            .read()
            .ok()?
            .query_row(
                "SELECT v.library_id, v.folder, v.item_id FROM media_version v
                   JOIN media_file f ON f.id = v.media_file_id AND f.item_id = v.item_id
                  WHERE v.id = ?1 AND v.state = 'ready' AND v.folder IS NOT NULL AND f.deleted_at IS NULL
                    AND f.size_bytes = v.source_bytes",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .ok()??;
        Some((self.library_root(row.0)?.join(row.1).join(FILM), row.2))
    }

    /// The original a file stands for: itself, or the one a version was made from.
    pub fn original_of(&self, file: i64) -> Option<i64> {
        if file >= 0 {
            return Some(file);
        }
        let conn = self.db().read().ok()?;
        conn.query_row("SELECT media_file_id FROM media_version WHERE id = ?1", [-file], |r| r.get(0)).ok()
    }

    pub(crate) fn version_facts(&self, id: i64, path: &Path) -> Result<(MediaFacts, Vec<f64>, (i64, i64))> {
        let stamp = facts::file_stamp(path).map_err(|e| Error::Unreadable(e.to_string()))?;
        let conn = self.db().read()?;
        let (facts, keys): (Option<String>, Option<Vec<u8>>) = conn
            .query_row(
                "SELECT facts, keyframes FROM media_version WHERE id = ?1 AND size_bytes = ?2",
                params![id, stamp.0],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(DbError::from)?
            .ok_or(Error::NotFound)?;
        let facts = facts.and_then(|f| serde_json::from_str(&f).ok()).ok_or(Error::NotFound)?;
        Ok((facts, keys.map(|k| keyframes::from_blob(&k)).unwrap_or_default(), stamp))
    }

    /// The versions of a file that are ready, by id, and whether they are left out for this device: it, or
    /// two others of its kind, could not play them.
    pub(crate) fn ready_versions(
        &self,
        media_file_id: i64,
        device: Option<&Device>,
    ) -> Result<Vec<(i64, String, bool)>> {
        let (key, kind) = device.map(|d| (&d.key, &d.kind)).unzip();
        let conn = self.db().read()?;
        let mut stmt = conn
            .prepare(
                "SELECT v.id, v.name,
                        EXISTS (SELECT 1 FROM version_failure x WHERE x.version_id = v.id AND x.device_key = ?2)
                        OR (SELECT count(*) FROM version_failure x WHERE x.version_id = v.id AND x.kind = ?3) >= 2
                   FROM media_version v
                  WHERE v.media_file_id = ?1 AND v.state = 'ready' AND v.play_failed_at IS NULL ORDER BY v.id",
            )
            .map_err(DbError::from)?;
        let rows = stmt
            .query_map(params![media_file_id, key, kind], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(DbError::from)?;
        Ok(rows.collect::<rusqlite::Result<_>>().map_err(DbError::from)?)
    }

    /// A device could not play a version: from now on it is not chosen by itself for it, for its kind
    /// when a second one of that kind fails, and for nobody when one of another kind does.
    pub(crate) fn version_failed_to_play(&self, id: i64, device: &Device, name: &str) -> Result<()> {
        tracing::warn!(version = id, device = name, "a kept version did not play; the original is sent instead");
        let conn = self.db().write();
        conn.execute(
            "INSERT OR REPLACE INTO version_failure (version_id, device_key, device, kind, at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, device.key, name, device.kind, facts::now()],
        )
        .map_err(DbError::from)?;
        conn.execute(
            "UPDATE media_version SET play_failed_at = ?1 WHERE id = ?2
                AND (SELECT count(DISTINCT kind) FROM version_failure WHERE version_id = ?2) >= 2",
            params![facts::now(), id],
        )
        .map_err(DbError::from)?;
        Ok(())
    }

    fn forget_failures(&self, id: i64) -> Result<usize> {
        let sql = "DELETE FROM version_failure WHERE version_id = ?1";
        Ok(self.db().write().execute(sql, [id]).map_err(DbError::from)?)
    }

    /// A subtitle or font that lies beside a version, by its number.
    pub(crate) fn side_file(&self, file: i64, index: u32) -> Option<PathBuf> {
        if file >= 0 || index < SIDE {
            return None;
        }
        let (film, _) = self.version_file(-file)?;
        let (facts, _, _) = self.version_facts(-file, &film).ok()?;
        let folder = film.parent()?;
        if let Some((_, font)) = facts.font_attachments().into_iter().find(|(i, _)| *i == index) {
            return Some(folder.join("fonts").join(font));
        }
        let name = facts.subtitles().find(|s| s.index == index)?.filename.clone()?;
        Some(folder.join(name))
    }

    /// The original and its versions with their facts, the original first: what playing chooses from.
    pub(crate) async fn all_versions(&self, media_file_id: i64, device: Option<&Device>) -> Result<Vec<Candidate>> {
        let mut out = Vec::new();
        let mut add = |file: i64, name: Option<String>, facts: MediaFacts, keys: &[f64], bytes: i64, left_out: bool| {
            let video = facts.video();
            let info = VersionInfo {
                version_id: (-file).max(0),
                name,
                width: video.and_then(|v| v.width),
                height: video.and_then(|v| v.height),
                codec: video.map(|v| v.codec.clone()),
                hdr: video.and_then(|v| v.hdr.clone()),
                size_bytes: bytes,
                bitrate: facts.bit_rate,
            };
            out.push(Candidate { file, info, facts, indexed: !keys.is_empty(), left_out });
        };
        let (path, _) = self.locate(media_file_id).ok_or(Error::NotFound)?;
        let (facts, keys, stamp) = self.facts_for(media_file_id, &path).await?;
        add(media_file_id, None, facts, &keys, stamp.0, false);
        for (id, name, left_out) in self.ready_versions(media_file_id, device)? {
            let Some((path, _)) = self.version_file(id) else { continue };
            if let Ok((facts, keys, stamp)) = self.version_facts(id, &path) {
                add(-id, Some(name), facts, &keys, stamp.0, left_out);
            }
        }
        Ok(out)
    }

    /// What an app may offer for an item: the original and its versions.
    pub async fn versions_of_item(&self, item_id: i64) -> Result<Vec<VersionInfo>> {
        let file = self.pick_file(item_id, None)?;
        Ok(self.all_versions(file, None).await?.into_iter().map(|c| c.info).collect())
    }

    /// The file to play for a client: one that needs no encoding, with the best picture for its screen;
    /// of two that look the same the one whose sound is played as it is, and else the original. When all need encoding, the one that is least work.
    pub(crate) fn best_version(files: &[Candidate], profile: &plan::Profile, choice: &Choice) -> Option<i64> {
        let screen = profile.display_height.map_or(u32::MAX, plan::screen_rung);
        let looks = |c: &Candidate| {
            let video = c.facts.video();
            // By the width, as a wide film has fewer lines.
            let lines = video.map_or(0, |v| (v.width.unwrap_or(0) * 9 / 16).max(v.height.unwrap_or(0)));
            let hdr = match video.and_then(|v| v.hdr.as_deref()) {
                None => 0,
                Some("dovi") => 2,
                Some(_) => 1,
            };
            (lines.min(screen), hdr)
        };
        // Which tracks are wanted is told in the numbers of one file, and says nothing about the others.
        let choice = Choice { audio: None, subtitle: None, ..choice.clone() };
        let decided: Vec<_> =
            files.iter().filter(|c| !c.left_out).map(|c| (c, plan::decide(&c.facts, profile, &choice))).collect();
        let encodes = |c: &Candidate, d: &Decision| match d.method {
            Method::Direct => false,
            Method::Remux => !c.indexed,
            Method::Transcode => true,
        };
        let mut best = None;
        for (c, d) in decided.iter().filter(|(c, d)| !encodes(c, d)) {
            // Of two that look the same, the one whose sound needs no work either.
            let looks = (looks(c), d.audio.as_ref().is_none_or(|a| a.action == "copy"));
            if best.is_none_or(|(_, b)| looks > b) {
                best = Some((c.file, looks));
            }
        }
        if let Some((file, _)) = best {
            return Some(file);
        }
        let mut least: Option<(i64, f64)> = None;
        for (c, d) in &decided {
            // 10-bit H.264, AV1 and Dolby Vision 5 are read by the processor.
            let hard = c.facts.video().is_some_and(|v| {
                v.codec == "av1" || (v.codec == "h264" && v.bit_depth.unwrap_or(8) > 8) || v.hdr_base() == Some("dovi")
            });
            let cost = crate::cost(&c.facts, d) + if hard { 1.0 } else { 0.0 };
            if least.is_none_or(|(_, l)| cost < l - 0.001) {
                least = Some((c.file, cost));
            }
        }
        least.map(|(file, _)| file)
    }

    /// What a device downloads when the person did not choose: a version it plays as it is, also when that is
    /// smaller than the original (it was made to be kept on devices), within the quality asked for. Without
    /// one, the original.
    pub(crate) async fn version_to_download(
        &self,
        original: i64,
        quality: &str,
        profile: &plan::Profile,
        device: Option<&str>,
    ) -> Result<i64> {
        let device = device.map(|key| Device { key: key.into(), kind: kind_of(profile) });
        if self.ready_versions(original, None)?.is_empty() {
            return Ok(original);
        }
        let mut files = self.all_versions(original, device.as_ref()).await?;
        let max_height = crate::quality_height(Some(quality));
        let profile = plan::Profile { max_bitrate: 0, ..profile.clone() };
        let choice = Choice { max_height, ..Default::default() };
        // A version made for screens without HDR is not for a device that shows the original's.
        let hlg = |f: &MediaFacts| f.video().is_some_and(|v| v.hdr_base() == Some("hlg"));
        let shows_hlg = files.iter().any(|c| {
            let shown = |c: &Candidate| plan::decide(&c.facts, &profile, &choice).video.is_none_or(|v| !v.tone_map);
            c.file >= 0 && hlg(&c.facts) && shown(c)
        });
        files.retain(|c| {
            c.file < 0
                && !(shows_hlg && !hlg(&c.facts))
                && plan::decide(&c.facts, &profile, &choice).method == Method::Direct
        });
        Ok(Self::best_version(&files, &profile, &choice).unwrap_or(original))
    }

    /// The file whose track numbers a start speaks in: of the session it follows, or of the last one
    /// of the same person, item and device. None: the original's.
    pub(crate) fn numbered_by(&self, user_id: i64, request: &StartRequest) -> Option<i64> {
        let tried = self.inner.tried.lock().unwrap_or_else(|p| p.into_inner());
        let of = |t: &&crate::Tried| t.user_id == user_id && t.item_id == request.item_id;
        if let Some(p) = &request.previous
            && let Some(t) = tried.get(&p.session_id).filter(of)
        {
            return Some(t.file);
        }
        tried.values().filter(of).filter(|t| t.device == request.viewer.device).max_by_key(|t| t.at).map(|t| t.file)
    }

    /// The tracks asked for, as `file` numbers them.
    pub(crate) fn tracks_in(
        &self,
        numbered: Option<i64>,
        file: i64,
        facts: &MediaFacts,
        request: &StartRequest,
    ) -> (Option<u32>, Option<u32>) {
        let from = numbered.unwrap_or(0);
        if from == file
            || (from >= 0 && file >= 0)
            || (request.audio_track.is_none() && request.subtitle_track.is_none())
        {
            return (request.audio_track, request.subtitle_track);
        }
        let same_film = from >= 0 || self.original_of(from) == self.original_of(file);
        let source = if from < 0 {
            let read = self.version_file(-from).and_then(|(path, _)| self.version_facts(-from, &path).ok());
            read.map(|(facts, _, _)| facts)
        } else {
            None
        };
        if !same_film || (from < 0 && source.is_none()) {
            return (None, None);
        }
        let translate = |wanted: Option<u32>, kind: &str| {
            let wanted = wanted?;
            let original = match &source {
                Some(facts) => facts.streams.iter().find(|s| s.index == wanted && s.kind == kind)?.source_index?,
                None => wanted,
            };
            if file >= 0 {
                return Some(original);
            }
            let plays = |s: &&Stream| kind != "audio" || request.profile.audio.iter().any(|a| a.codec == s.codec);
            let made = || facts.streams.iter().filter(|s| s.kind == kind && s.source_index == Some(original));
            made().find(plays).or_else(|| made().next()).map(|s| s.index)
        };
        (translate(request.audio_track, "audio"), translate(request.subtitle_track, "subtitle"))
    }

    /// Whether a version cannot show the subtitle asked for: what lies beside it cannot be drawn into its
    /// picture.
    pub(crate) fn loses_subtitle(request: &StartRequest, subtitle: Option<u32>, decision: &Decision) -> bool {
        (request.subtitle_track.is_some() && subtitle.is_none())
            || decision.subtitle.as_ref().is_some_and(|s| s.action == "burn")
    }

    /// What a start plays: after a failure what comes next; the version the person chose; else the best
    /// for the device (see `best_version`).
    pub(crate) async fn choose_version(
        &self,
        device: &Device,
        request: &StartRequest,
        numbered: Option<i64>,
        mut after: Option<Next>,
        limit: u64,
    ) -> Result<Chosen> {
        let first = after.as_ref().map(|n| n.file);
        let original = match first.filter(|f| *f < 0).and_then(|f| self.original_of(f)) {
            Some(original) => self.pick_file(request.item_id, Some(original))?,
            None => self.pick_file(request.item_id, first.or(request.media_file_id.filter(|f| *f >= 0)))?,
        };
        let files = self.all_versions(original, Some(device)).await?;
        let there = |file: i64| files.iter().any(|c| c.file == file);
        let choice = Choice {
            max_height: crate::quality_height(request.quality.as_deref()),
            max_bitrate: limit,
            ..Default::default()
        };
        if after.is_none() && request.version_id.is_none() && request.quality.as_deref() != Some("original") {
            // What played on this device when this file did not. A version made since then comes before converting.
            let known = self.remembered_way(device, &request.viewer.app_version, original)?;
            after = known.filter(|n| {
                let made_since = |file: i64| file < 0 && !n.failed.iter().any(|g| g.file == file);
                let best = Self::best_version(&files, &request.profile, &choice);
                let there = n.file >= 0 && self.locate(n.file).is_some_and(|(_, item)| item == request.item_id);
                (there || files.iter().any(|c| c.file == n.file))
                    && !(n.at_least >= Way::Transcode && best.is_some_and(made_since))
            });
            if let Some(n) = after.as_ref().filter(|n| n.file >= 0 && n.file != original) {
                // It was another file of the same item.
                let versions = self.all_versions(n.file, Some(device)).await?.into_iter().map(|c| c.info).collect();
                return Ok(Chosen { file: n.file, after, versions });
            }
        }
        let first = after.as_ref().map(|n| n.file);
        let mut file = match (first, request.version_id) {
            (Some(file), _) if there(file) => file,
            (Some(_), _) | (None, Some(0)) => original,
            (None, Some(version)) if version > 0 && there(-version) => -version,
            _ => Self::best_version(&files, &request.profile, &choice).unwrap_or(original),
        };
        // A subtitle that lies beside a version cannot be drawn into its picture.
        if let Some(version) = files.iter().find(|c| c.file == file && file < 0) {
            let (_, subtitle) = self.tracks_in(numbered, file, &version.facts, request);
            let decision = plan::decide(&version.facts, &request.profile, &Choice { subtitle, ..choice });
            if Self::loses_subtitle(request, subtitle, &decision) {
                file = original;
            }
        }
        Ok(Chosen { file, after, versions: files.into_iter().map(|c| c.info).collect() })
    }

    // ----- the list of what is to be made ------------------------------------------------------

    /// After a start of the server: what was being made goes on with the pieces that are done. Half-made files
    /// of what is not made any more go.
    pub fn recover_versions(&self) -> Result<()> {
        let libraries: Vec<i64> = {
            let conn = self.db().write();
            conn.execute_batch(
                "UPDATE media_version SET state = 'waiting' WHERE state = 'making';
                 UPDATE media_version SET again = 1 WHERE again = 2;",
            )
            .map_err(DbError::from)?;
            let mut stmt = conn.prepare("SELECT id FROM library").map_err(DbError::from)?;
            let rows = stmt.query_map([], |r| r.get(0)).map_err(DbError::from)?;
            rows.collect::<rusqlite::Result<_>>().map_err(DbError::from)?
        };
        for root in libraries.into_iter().filter_map(|id| self.library_root(id)) {
            ar_db::hide_folder(&root.join(FOLDER));
        }
        self.sweep_half_made()?;
        // Stopped between taking the older one away and putting the new one there.
        let ready = "SELECT id, library_id, folder FROM media_version WHERE state = 'ready' AND again = 1 AND ?1 = 0";
        for (id, library, folder) in self.folders(ready, 0)? {
            let versions = self.library_root(library).map(|root| (root.join(FOLDER).is_dir(), root));
            if let (Some((true, root)), Some(folder)) = (versions, folder)
                && !root.join(folder).exists()
            {
                self.set_state(id, "waiting", None)?;
            }
        }
        Ok(())
    }

    /// Remove what is half made of versions that do not wait any more.
    fn sweep_half_made(&self) -> Result<()> {
        let (libraries, waiting): (Vec<i64>, Vec<i64>) = {
            let conn = self.db().read()?;
            let ids = |sql: &str| -> Result<Vec<i64>> {
                let mut stmt = conn.prepare(sql).map_err(DbError::from)?;
                let rows = stmt.query_map([], |r| r.get(0)).map_err(DbError::from)?;
                Ok(rows.collect::<rusqlite::Result<_>>().map_err(DbError::from)?)
            };
            (
                ids("SELECT id FROM library")?,
                ids("SELECT id FROM media_version WHERE state IN ('waiting', 'making') OR again > 0")?,
            )
        };
        for root in libraries.into_iter().filter_map(|id| self.library_root(id)) {
            for entry in std::fs::read_dir(root.join(FOLDER)).into_iter().flatten().flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                let Some(id) = name.strip_prefix(MAKING) else { continue };
                if !id.parse().is_ok_and(|id: i64| waiting.contains(&id)) {
                    let _ = std::fs::remove_dir_all(entry.path());
                }
            }
        }
        Ok(())
    }

    /// The versions of an original that is gone go at once, so that their room is free: a file that comes back
    /// gets a new row, and a version is never played without its original. Only when the original lies beside
    /// its library and may be put back do they stay, for a day; and as long as somebody still watches one.
    pub fn drop_versions_of_deleted(&self) -> Result<usize> {
        let gone = "SELECT v.id, v.library_id, v.folder FROM media_version v
                      LEFT JOIN media_file f ON f.id = v.media_file_id AND f.item_id = v.item_id
                     WHERE v.state != 'making' AND v.again != 2
                       AND (f.id IS NULL OR (f.deleted_at IS NOT NULL AND (f.kept_path IS NULL OR f.deleted_at < ?1)))";
        let mut dropped = 0;
        for (id, library, folder) in self.folders(gone, facts::now() - GRACE)? {
            let sessions = self.inner.sessions.lock().unwrap_or_else(|p| p.into_inner());
            let watched = sessions.values().any(|s| s.media_file_id == -id);
            drop(sessions);
            if !watched && self.remove_folder(library, folder.as_deref()) {
                let conn = self.db().write();
                conn.execute("DELETE FROM media_version WHERE id = ?1", [id]).map_err(DbError::from)?;
                dropped += 1;
            }
        }
        Ok(dropped)
    }

    /// New files get their place in the list; versions whose original is gone go, and those whose
    /// original was replaced are made anew.
    pub fn look_at_versions(&self) -> Result<()> {
        let now = facts::now();
        self.db()
            .write()
            .execute(
                "INSERT OR IGNORE INTO media_version
                        (media_file_id, item_id, library_id, profile_id, name, state, created_at, updated_at)
                 SELECT f.id, f.item_id, f.library_id, p.id, p.name, 'waiting', ?1, ?1
                   FROM media_file f JOIN item i ON i.id = f.item_id
                   JOIN title_profile e ON e.title_id = i.title_id
                   JOIN conversion_profile p ON p.id = e.profile_id
                  WHERE f.deleted_at IS NULL AND i.kind IN ('movie', 'episode') AND f.added_at >= e.since
                    AND NOT EXISTS (SELECT 1 FROM hands_off h WHERE h.item_id = i.id)",
                [now],
            )
            .map_err(DbError::from)?;
        // The files of a library that was removed stay where they are, as its films do.
        self.db()
            .write()
            .execute("DELETE FROM media_version WHERE library_id NOT IN (SELECT id FROM library)", [])
            .map_err(DbError::from)?;
        self.drop_versions_of_deleted()?;
        let changed = "SELECT v.id, v.library_id, v.folder FROM media_version v
                         JOIN media_file f ON f.id = v.media_file_id AND f.deleted_at IS NULL
                        WHERE v.state NOT IN ('making', 'waiting') AND v.again != 2 AND v.source_bytes != f.size_bytes AND ?1 > 0";
        for (id, library, folder) in self.folders(changed, now)? {
            if self.remove_folder(library, folder.as_deref()) {
                self.set_state(id, "waiting", None)?;
            }
        }
        self.sweep_half_made()
    }

    fn folders(&self, sql: &str, at: i64) -> Result<Vec<(i64, i64, Option<String>)>> {
        let conn = self.db().read()?;
        let mut stmt = conn.prepare(sql).map_err(DbError::from)?;
        let rows = stmt.query_map([at], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(DbError::from)?;
        Ok(rows.collect::<rusqlite::Result<_>>().map_err(DbError::from)?)
    }

    /// Remove a version's own folder. False when its library is not there now.
    fn remove_folder(&self, library_id: i64, folder: Option<&str>) -> bool {
        let Some(folder) = folder else { return true };
        let Some(root) = self.library_root(library_id).filter(|root| root.is_dir()) else { return false };
        if !is_ours(folder) {
            tracing::error!(folder, "this is not the folder of a version: it is left alone");
            return false;
        }
        match std::fs::remove_dir_all(root.join(folder)) {
            Ok(()) => true,
            Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        }
    }

    /// What waits for a profile its title no longer has does not wait any more.
    pub(crate) fn drop_unwanted(&self) -> Result<()> {
        let unwanted = "NOT EXISTS (SELECT 1 FROM title_profile e JOIN item i ON i.title_id = e.title_id
                                     WHERE i.id = media_version.item_id AND e.profile_id = media_version.profile_id)";
        self.db()
            .write()
            .execute_batch(&format!(
                "DELETE FROM media_version WHERE state = 'waiting' AND folder IS NULL AND for_rule = 0 AND {unwanted};
                 UPDATE media_version SET again = 0 WHERE again = 1 AND for_rule = 0 AND {unwanted};"
            ))
            .map_err(DbError::from)?;
        Ok(())
    }

    /// A file rule wants a version of this file, whatever its title's profiles are. It goes before those
    /// of files that were there already. One that was made with a copied picture is made anew when that
    /// picture is Dolby Vision without a base layer: few devices show it.
    pub fn make_for_rule(&self, media_file_id: i64, profile_id: i64) -> Result<()> {
        self.conversion_profile(profile_id)?;
        let made = self
            .db()
            .write()
            .execute(
                "INSERT INTO media_version
                        (media_file_id, item_id, library_id, profile_id, name, state, for_rule, created_at, updated_at)
                 SELECT f.id, f.item_id, f.library_id, p.id, p.name, 'waiting', 1, ?3, ?3
                   FROM media_file f JOIN item i ON i.id = f.item_id JOIN conversion_profile p ON p.id = ?2
                  WHERE f.id = ?1 AND f.deleted_at IS NULL AND i.kind IN ('movie', 'episode')
                    AND NOT EXISTS (SELECT 1 FROM hands_off h WHERE h.item_id = i.id)
                 ON CONFLICT (media_file_id, profile_id) DO UPDATE SET for_rule = 1, existing = 0,
                        state = iif(state IN ('left', 'failed') AND for_rule = 0, 'waiting', state),
                        again = iif(state = 'ready' AND for_rule = 0 AND copied = 1 AND again = 0, 1, again)",
                params![media_file_id, profile_id, facts::now()],
            )
            .map_err(DbError::from)?;
        if made == 0 { Err(Error::NotFound) } else { Ok(()) }
    }

    /// HLG was sent as it is, pale, because this server has no quick way to make SDR of it: a version in SDR
    /// is made ahead, once, when nobody watches. The next time it is there.
    pub fn want_in_sdr(&self, media_file_id: i64) -> Result<()> {
        if media_file_id <= 0 || !self.inner.settings.get_bool("streaming.sdr_versions") {
            return Ok(());
        }
        let profile = match self.conversion_profiles()?.into_iter().find(|p| p.settings.sdr) {
            Some(profile) => profile.id,
            None => {
                let name = "For screens without HDR".to_string();
                let settings = conversion::Settings { sdr: true, ..Default::default() };
                self.save_conversion_profile(None, &conversion::ProfileInput { name, settings })?.id
            }
        };
        let made = self
            .db()
            .write()
            .execute(
                // 2: not a file rule, and yet not asked for by the title's profiles.
                "INSERT OR IGNORE INTO media_version
                        (media_file_id, item_id, library_id, profile_id, name, state, for_rule, created_at, updated_at)
                 SELECT f.id, f.item_id, f.library_id, p.id, p.name, 'waiting', 2, ?3, ?3
                   FROM media_file f JOIN conversion_profile p ON p.id = ?2 WHERE f.id = ?1 AND f.deleted_at IS NULL
                    AND NOT EXISTS (SELECT 1 FROM hands_off h WHERE h.item_id = f.item_id)",
                params![media_file_id, profile, facts::now()],
            )
            .map_err(DbError::from)?;
        if made > 0 {
            tracing::info!(file = media_file_id, "HLG is shown pale on this screen; a version in SDR will be made");
        }
        Ok(())
    }

    /// The rule does not ask for it any more: what still waits is not made, what was made stays.
    pub fn drop_for_rule(&self, media_file_id: i64) -> Result<()> {
        let sql = "UPDATE media_version SET for_rule = 0 WHERE media_file_id = ?1 AND for_rule = 1";
        self.db().write().execute(sql, [media_file_id]).map_err(DbError::from)?;
        self.drop_unwanted()
    }

    /// What is in a file that is in no library yet.
    pub async fn probe_file(&self, path: &Path) -> Result<MediaFacts> {
        facts::probe(&self.ffprobe(), path).await
    }

    /// Somebody looked at the first versions of a profile: the rest may be made.
    pub fn versions_go_on(&self, profile_id: i64) -> Result<()> {
        self.conversion_profile(profile_id)?;
        let sql = "UPDATE conversion_profile SET go_on = 1 WHERE id = ?1";
        self.db().write().execute(sql, [profile_id]).map_err(DbError::from)?;
        Ok(())
    }

    /// Profiles that wait for somebody to look at their first versions: (id, name, how many wait).
    pub fn profiles_to_look_at(&self) -> Result<Vec<(i64, String, i64)>> {
        let conn = self.db().read()?;
        let mut stmt = conn
            .prepare(&format!(
                "SELECT p.id, p.name, count(*) FROM conversion_profile p JOIN media_version v ON v.profile_id = p.id
                  WHERE p.go_on = 0 AND ((v.state = 'waiting' AND v.existing = 1) OR v.again = 1)
                    AND {FIRST_MADE} >= ?1
                  GROUP BY p.id ORDER BY p.id"
            ))
            .map_err(DbError::from)?;
        let rows = stmt.query_map([FIRST], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(DbError::from)?;
        Ok(rows.collect::<rusqlite::Result<_>>().map_err(DbError::from)?)
    }

    /// Remove a version by hand; it is not made again by itself. The original stays.
    pub fn remove_version(&self, id: i64) -> Result<()> {
        let conn = self.db().read()?;
        let row: Option<(String, i64, Option<String>)> = conn
            .query_row(
                "SELECT iif(again = 2, 'making', state), library_id, folder FROM media_version WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(DbError::from)?;
        drop(conn);
        let (state, library, folder) = row.ok_or(Error::NotFound)?;
        if state == "making" {
            return Err(Error::Invalid("It is being made now. Wait until it is done.".into()));
        }
        let watched = self.inner.sessions.lock().unwrap_or_else(|p| p.into_inner());
        if watched.values().any(|s| s.media_file_id == -id) {
            return Err(Error::Invalid("Somebody watches it now.".into()));
        }
        drop(watched);
        if !self.remove_folder(library, folder.as_deref()) {
            return Err(Error::Invalid("The folder of the library is not there now.".into()));
        }
        self.set_state(id, "left", Some("Removed by hand."))
    }

    /// Make one anew that failed or was left alone; use one again that a device could not play.
    pub fn retry_version(&self, id: i64) -> Result<()> {
        let failures = self.forget_failures(id)?;
        let conn = self.db().write();
        let played = "UPDATE media_version SET play_failed_at = NULL WHERE id = ?1 AND play_failed_at IS NOT NULL";
        let made = "UPDATE media_version SET state = 'waiting', reason = NULL, updated_at = ?2
                     WHERE id = ?1 AND state IN ('failed', 'left') AND profile_id IS NOT NULL";
        let changed = conn.execute(played, [id]).map_err(DbError::from)?
            + conn.execute(made, params![id, facts::now()]).map_err(DbError::from)?;
        if changed + failures == 0 { Err(Error::NotFound) } else { Ok(()) }
    }

    fn set_state(&self, id: i64, state: &str, reason: Option<&str>) -> Result<()> {
        self.db()
            .write()
            .execute(
                "UPDATE media_version SET state = ?1, reason = ?2, updated_at = ?3, again = 0, settings = NULL,
                        folder = CASE WHEN ?1 = 'ready' THEN folder END,
                        source_bytes = coalesce((SELECT size_bytes FROM media_file WHERE id = media_file_id), source_bytes)
                  WHERE id = ?4",
                params![state, reason, facts::now(), id],
            )
            .map_err(DbError::from)?;
        Ok(())
    }

    /// Versions for the owner's lists: of a title, or of all in a state, the newest first (what waits in
    /// its order).
    pub fn version_rows(&self, title: Option<i64>, state: Option<&str>, limit: i64) -> Result<Vec<VersionRow>> {
        let conn = self.db().read()?;
        let mut stmt = conn
            .prepare(
                "SELECT v.id, v.item_id, t.id, t.name, coalesce(i.alt_season, i.season_number),
                        coalesce(i.alt_episode, i.episode_number), i.name, v.profile_id, v.name, v.state, v.reason,
                        v.size_bytes, coalesce(v.source_bytes, f.size_bytes), v.copied, v.updated_at, v.facts,
                        v.play_failed_at IS NOT NULL, v.again,
                        (SELECT json_group_array(x.device) FROM version_failure x WHERE x.version_id = v.id)
                   FROM media_version v LEFT JOIN item i ON i.id = v.item_id LEFT JOIN title t ON t.id = i.title_id
                   LEFT JOIN media_file f ON f.id = v.media_file_id
                  WHERE (?1 IS NULL OR t.id = ?1) AND CASE ?2 WHEN 'waiting' THEN v.state = 'waiting' OR v.again = 1
                                                  WHEN 'making' THEN v.state = 'making' OR v.again = 2
                                                  ELSE ?2 IS NULL OR v.state = ?2 END
                  ORDER BY CASE WHEN ?2 = 'waiting' THEN v.existing OR v.again END, CASE WHEN ?2 = 'waiting' THEN v.id END,
                           CASE WHEN ?1 IS NOT NULL THEN i.season_number END,
                           CASE WHEN ?1 IS NOT NULL THEN i.episode_number END, v.updated_at DESC, v.id DESC LIMIT ?3",
            )
            .map_err(DbError::from)?;
        let rows = stmt
            .query_map(params![title, state, limit], |r| {
                let facts: Option<MediaFacts> =
                    r.get::<_, Option<String>>(15)?.and_then(|f| serde_json::from_str(&f).ok());
                let video = facts.as_ref().and_then(|f| f.video());
                Ok(VersionRow {
                    id: r.get(0)?,
                    item_id: r.get(1)?,
                    title_id: r.get(2)?,
                    title_name: r.get(3)?,
                    season_number: r.get(4)?,
                    episode_number: r.get(5)?,
                    item_name: r.get(6)?,
                    profile_id: r.get(7)?,
                    name: r.get(8)?,
                    state: r.get(9)?,
                    reason: r.get(10)?,
                    size_bytes: r.get(11)?,
                    source_bytes: r.get(12)?,
                    width: video.and_then(|v| v.width),
                    height: video.and_then(|v| v.height),
                    copied: r.get(13)?,
                    again: r.get::<_, i64>(17)? > 0,
                    play_failed: r.get(16)?,
                    failed_on: serde_json::from_str(&r.get::<_, String>(18)?).unwrap_or_default(),
                    updated_at: r.get(14)?,
                })
            })
            .map_err(DbError::from)?;
        Ok(rows.collect::<rusqlite::Result<_>>().map_err(DbError::from)?)
    }

    /// How many versions are in each state, and the bytes of those that are ready.
    pub fn version_counts(&self) -> Result<Vec<(String, i64, i64)>> {
        let conn = self.db().read()?;
        let mut stmt = conn
            .prepare(
                "SELECT state, count(*), sum(CASE WHEN state = 'ready' THEN coalesce(size_bytes, 0) ELSE 0 END)
                   FROM media_version GROUP BY state
                 UNION ALL SELECT 'again', count(*), 0 FROM media_version WHERE again = 1 HAVING count(*) > 0",
            )
            .map_err(DbError::from)?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(DbError::from)?;
        Ok(rows.collect::<rusqlite::Result<_>>().map_err(DbError::from)?)
    }

    // ----- making one --------------------------------------------------------------------------

    /// Make the next version of the list, if there is one and nothing holds it back. Returns whether
    /// something was done, so that the next can follow at once.
    pub async fn make_next_version(&self) -> Result<bool> {
        if self.is_stopping() || self.versions_wait_for().is_some() || self.is_testing() {
            return Ok(false);
        }
        let rows: Vec<Row> = {
            let conn = self.db().read()?;
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT v.id, v.media_file_id, v.library_id, v.profile_id, v.again, v.for_rule
                   FROM media_version v JOIN conversion_profile p ON p.id = v.profile_id
                   JOIN media_file f ON f.id = v.media_file_id AND f.deleted_at IS NULL
                  WHERE (v.state = 'waiting' OR v.again = 1)
                    AND ((v.existing = 0 AND v.again = 0) OR p.go_on = 1 OR {FIRST_MADE} < ?1)
                  ORDER BY v.existing OR v.again, v.id"
                ))
                .map_err(DbError::from)?;
            let mapped = stmt
                .query_map([FIRST], |r| {
                    Ok(Row {
                        id: r.get(0)?,
                        media_file_id: r.get(1)?,
                        library_id: r.get(2)?,
                        profile_id: r.get(3)?,
                        again: r.get(4)?,
                        for_rule: r.get(5)?,
                    })
                })
                .map_err(DbError::from)?;
            mapped.collect::<rusqlite::Result<_>>().map_err(DbError::from)?
        };
        if rows.is_empty() {
            self.versions_without_room().clear();
            self.inner.versions_need_room.store(false, Ordering::Relaxed);
            return Ok(false);
        }
        self.versions_without_room().retain(|id, _| rows.iter().any(|r| r.id == *id));
        // An empty folder is a disk that is not there now. Skip offline libraries and versions that
        // already did not fit on disk until free space grows so smaller versions are never starved.
        let is_there = |root: &PathBuf| std::fs::read_dir(root).is_ok_and(|mut entries| entries.next().is_some());
        let reserve = self.reserve();
        let mut chosen: Option<(Row, PathBuf)> = None;
        let mut skipped_for_room = false;
        for candidate in rows {
            let Some(root) = self.library_root(candidate.library_id).filter(is_there) else { continue };
            let headroom = fs4::available_space(&root).unwrap_or(u64::MAX).saturating_sub(reserve);
            if self.versions_without_room().get(&candidate.id).is_some_and(|enough| headroom < *enough) {
                skipped_for_room = true;
                continue;
            }
            chosen = Some((candidate, root));
            break;
        }
        let Some((row, root)) = chosen else {
            self.inner.versions_need_room.store(skipped_for_room, Ordering::Relaxed);
            return Ok(false);
        };
        self.begin(&row, true)?;
        let working = root.join(FOLDER).join(format!("{MAKING}{}", row.id));
        let _guard = MakingGuard(self);
        self.step(row.id, "sample");
        let mut made = self.make_version(&row, &root, &working).await;
        // Its title went to another library meanwhile, and the files with it: that says nothing about the film.
        if matches!(
            made,
            Err(Error::NotFound | Error::Io(_) | Error::Ffmpeg(_) | Error::Crashed(_) | Error::Unreadable(_))
        ) && self.library_of_version(row.id)? != Some(row.library_id)
        {
            made = Ok(Outcome::Later);
        }
        // Ended from outside again and again, as by a system without memory: that is how this one goes.
        if matches!(&made, Err(e @ Error::Killed(_)) if !self.passes("version", row.id, e)) {
            made = Err(Error::NotRight(offline_queue::reason(&Error::Killed(String::new()))));
        }
        if !matches!(made, Err(Error::Killed(_))) {
            self.inner.broke_off.lock().unwrap_or_else(|p| p.into_inner()).remove(&("version", row.id));
        }
        match made {
            // Told to stop, ended from outside, or no ffmpeg now: what is done is used the next time.
            Err(Error::Stopped | Error::Tool(_) | Error::Killed(_)) => {}
            // The pieces of a film are as large as the film. Left on a full disk, they would have originals
            // deleted to make room.
            Err(Error::NoRoom | Error::DiskFull) => pieces::drop_pieces(&working),
            _ => {
                let _ = std::fs::remove_dir_all(&working);
            }
        }
        // Not before: a library that cannot be written to is told of by the making itself.
        ar_db::hide_folder(&root.join(FOLDER));
        let no_room = matches!(made, Err(Error::NoRoom | Error::DiskFull));
        if no_room {
            let headroom = fs4::available_space(&root).unwrap_or(0).saturating_sub(self.reserve());
            // A disk is never quite still. One that filled up while it was made cost hours: it waits for more.
            let more = if matches!(made, Err(Error::DiskFull)) { MORE_AFTER_FULL } else { MORE_ROOM };
            self.versions_without_room().insert(row.id, headroom.saturating_add(more));
        } else {
            self.versions_without_room().remove(&row.id);
        }
        let any_no_room = !self.versions_without_room().is_empty();
        self.inner.versions_need_room.store(any_no_room, Ordering::Relaxed);
        match made {
            Ok(Outcome::Ready) => {}
            Ok(Outcome::Left(why)) => self.not_made(&row, "left", &why)?,
            Ok(Outcome::Later) | Err(Error::NoRoom | Error::DiskFull | Error::Stopped) => {
                self.begin(&row, false)?;
                return Ok(false);
            }
            // ffmpeg itself does not start, or was ended from outside: that says nothing about the film.
            Err(e @ (Error::Tool(_) | Error::Killed(_))) => {
                self.begin(&row, false)?;
                return Err(e);
            }
            Err(e) => {
                tracing::warn!(version = row.id, "a version could not be made: {e}");
                let why = if let Error::NotRight(why) = e { why } else { offline_queue::reason(&e) };
                self.not_made(&row, "failed", &why)?;
            }
        }
        Ok(true)
    }

    fn versions_without_room(&self) -> std::sync::MutexGuard<'_, std::collections::HashMap<i64, u64>> {
        self.inner.versions_no_room.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn library_of_version(&self, id: i64) -> Result<Option<i64>> {
        let conn = self.db().read()?;
        let library = conn.query_row("SELECT library_id FROM media_version WHERE id = ?1", [id], |r| r.get(0));
        Ok(library.optional().map_err(DbError::from)?)
    }

    /// It is being made now, or it waits again.
    fn begin(&self, row: &Row, now: bool) -> Result<()> {
        if !row.again {
            return self.set_state(row.id, if now { "making" } else { "waiting" }, None);
        }
        let sql = "UPDATE media_version SET again = ?1, updated_at = ?2 WHERE id = ?3 AND again > 0";
        self.db()
            .write()
            .execute(sql, params![if now { 2 } else { 1 }, facts::now(), row.id])
            .map_err(DbError::from)?;
        Ok(())
    }

    /// Nothing came of it, and why. An older version that is there stays.
    fn not_made(&self, row: &Row, state: &str, why: &str) -> Result<()> {
        let left = state == "left";
        if !row.again {
            self.set_state(row.id, state, Some(why))?;
        }
        // Left alone under these settings: it is not offered again until they change.
        self.db()
            .write()
            .execute(
                "UPDATE media_version SET again = 0, updated_at = ?1, reason = iif(?2, ?3, reason),
                        settings = iif(?4, (SELECT p.settings FROM conversion_profile p WHERE p.id = profile_id), settings)
                  WHERE id = ?5",
                params![facts::now(), row.again, format!("Not made anew, the older one stays: {why}"), left, row.id],
            )
            .map_err(DbError::from)?;
        Ok(())
    }

    pub(crate) fn hevc_hardware(&self) -> Hardware {
        let hardware = self.hardware_for(VideoCodec::Hevc);
        let works = self.capabilities().is_some_and(|c| c.encoder_works(VideoCodec::Hevc.encoder(hardware)));
        if works { hardware } else { Hardware::None }
    }

    /// The ways to make the picture of a film, the quickest first.
    pub(crate) fn ways(&self, source: &Stream, picture: Picture, quality: u32, sdr: bool) -> Ways {
        let Picture::Encode { height } = picture else { return vec![None] };
        // Dolby Vision without a base layer has no colours other devices show: it becomes SDR.
        // So does everything a profile wants in SDR. On the processor, whose picture is the right one.
        let becomes_sdr = source.hdr_base() == Some("dovi") || (sdr && source.hdr.is_some());
        let tone_map = becomes_sdr.then(|| self.software_tone_map());
        let on_processor = VideoEncode {
            codec: VideoCodec::Hevc,
            max_height: height,
            quality: Some(quality),
            tone_map,
            ten_bit: tone_map.is_none(),
            slow: true,
            ..Default::default()
        };
        let hardware = self.hevc_hardware();
        let mut ways = Vec::new();
        if hardware != Hardware::None {
            ways.push(Some(VideoEncode { hardware, ..on_processor.clone() }));
            ways.push(Some(VideoEncode { hardware, decode_on_processor: true, ..on_processor.clone() }));
        }
        ways.push(Some(on_processor));
        ways
    }

    async fn make_version(&self, row: &Row, root: &Path, working: &Path) -> Result<Outcome> {
        let mut profile = self.conversion_profile(row.profile_id.unwrap_or(0))?;
        let made_with = serde_json::to_string(&profile.settings).unwrap_or_default();
        let (path, item_id) = self.locate(row.media_file_id).ok_or(Error::NotFound)?;
        let _held = self.hold_offline_item(item_id);
        let (facts, keys, stamp) = self.facts_for(row.media_file_id, &path).await?;
        if row.for_rule {
            // It is not made to save room, and a copy of colours few devices show would help nobody.
            profile.settings.only_smaller = false;
            if facts.video().and_then(|v| v.hdr_base()) == Some("dovi") {
                profile.settings.copy_picture = false;
            }
        }
        let (mut picture, audio) = match conversion::work_on(&facts, &profile.settings, stamp.0) {
            Work::Nothing(why) => return Ok(Outcome::Left(why.into())),
            Work::Make { picture, audio } => (picture, audio),
        };
        let source = facts.video().ok_or(Error::NotFound)?;
        if picture != Picture::Copy {
            self.ensure_capabilities().await;
        }
        let tools = self.capabilities().map(|c| format!("{:?} {:?}", c.ffmpeg, c.hardware)).unwrap_or_default();
        let mut plan = Plan::open(working, stamp, &made_with, &tools).map_err(io)?;
        let mut ways = self.ways(source, picture, profile.settings.quality, profile.settings.sdr);
        let mut bytes = stamp.0 as f64;
        let mut lowered = None;
        if picture != Picture::Copy {
            let sound = conversion::sound_bits(&facts, &audio) as f64;
            let most = most_bits(&profile.settings, stamp.0, facts.duration, sound);
            let sample = match plan.sample.clone() {
                Some(sample) => sample,
                None => self.sample(Some(row.id), &path, &facts, source, &ways, working, PIECES, most).await?,
            };
            plan.sample = Some(sample.clone());
            plan.save(working).map_err(io)?;
            if let Picture::Encode { height } = picture {
                let file = (row.media_file_id, row.library_id, stamp.0);
                let measured = (sample.bits, sample.speed);
                self.keep_sample(file, &facts, height, profile.settings.quality, measured, None)?;
            }
            bytes = (sample.bits + sound) / 8.0 * facts.duration;
            let hours = facts.duration / 3600.0 / sample.speed.max(0.001);
            if hours > TOO_LONG_HOURS {
                return Ok(Outcome::Left(format!("It would take this server about {hours:.0} hours.")));
            }
            if profile.settings.only_smaller && bytes > stamp.0 as f64 * SMALLER {
                let part = bytes / stamp.0.max(1) as f64;
                return Ok(Outcome::Left(if part >= 1.0 {
                    "It would become larger, not smaller.".into()
                } else {
                    format!("It would become only {:.0} percent smaller.", (1.0 - part) * 100.0)
                }));
            }
            ways = self.ways(source, picture, sample.quality, profile.settings.sdr).split_off(sample.way);
            lowered = (sample.held == Held::Lowered).then_some(sample.quality);
            if sample.held == Held::InVain && conversion::can_be_copied(&facts, &profile.settings) {
                // Only its bitrate spoke against taking it over, and converting makes it no smaller.
                (picture, ways, bytes) = (Picture::Copy, vec![None], stamp.0 as f64);
            }
        }
        let reserve = self.reserve();
        let free = || fs4::available_space(root).unwrap_or(u64::MAX);
        // What is there already needs no room any more; the pieces and the film they become need it twice.
        let there = pieces::size_of_pieces(working) + std::fs::metadata(working.join(FILM)).map_or(0, |m| m.len());
        let room = free().saturating_add(there).saturating_sub(reserve);
        if room < bytes as u64 {
            return Err(Error::NoRoom);
        }
        let in_pieces = room / 2 >= bytes as u64;

        self.step(row.id, "convert");
        let begun = Instant::now();
        let mut maps: Vec<Map> = audio
            .iter()
            .enumerate()
            .map(|(n, (index, op))| Map::Audio { index: *index, op: op.clone(), default: n == 0 })
            .collect();
        let (texts, sub_sources, beside, mut notes) =
            self.subtitles_of(row.media_file_id, &path, &facts, working).await?;
        maps.extend(texts);
        let film = working.join(FILM);
        // It ends when the disk is full, whatever the sample said.
        let disk_is_full = async {
            while free() >= reserve {
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        };
        let work = async {
            if plan.made && film.exists() {
                return Ok(());
            }
            let mut result = Err(Error::Ffmpeg("there was nothing to make".into()));
            for way in &ways {
                if let Some(encode) = way.as_ref().filter(|_| in_pieces) {
                    let op = VideoOp::Encode(Box::new(encode.clone()));
                    let original = Original { path: &path, facts: &facts, picture: shown(source, &op), keys: &keys };
                    match self.make_in_pieces(&original, encode, &maps, working, &film, &mut plan).await {
                        Ok(false) => {}
                        Ok(true) => return Ok(()),
                        Err(e @ (Error::Tool(_) | Error::TooLong(_) | Error::Stopped | Error::Killed(_))) => {
                            return Err(e);
                        }
                        Err(e) => {
                            tracing::info!(version = row.id, "one way to make a version failed: {e}");
                            result = Err(e);
                            continue;
                        }
                    }
                }
                let op = way.clone().map_or(VideoOp::Copy, |e| VideoOp::Encode(Box::new(e)));
                let video = Map::Video { index: source.index, source: Box::new(shown(source, &op)), op };
                let job = Job {
                    input: path.clone(),
                    start: None,
                    length: None,
                    maps: std::iter::once(video).chain(maps.iter().cloned()).collect(),
                    output: Output::File { path: film.clone(), container: Container::Mp4 },
                };
                self.still_to_make(0.0);
                let made = self.run_step(true, &command::args(&job), facts.duration, (0.0, 1.0)).await;
                result = made.map(|(worked, _)| plan.worked = worked.as_secs_f64());
                match &result {
                    Ok(()) | Err(Error::Tool(_) | Error::TooLong(_) | Error::Stopped | Error::Killed(_)) => break,
                    Err(e) => tracing::info!(version = row.id, "one way to make a version failed: {e}"),
                }
            }
            result
        };
        tokio::select! {
            made = work => made?,
            () = disk_is_full => return Err(Error::DiskFull),
        };
        plan.made = true;
        plan.save(working).map_err(io)?;
        let worked = Duration::from_secs_f64(plan.worked);

        self.step(row.id, "check");
        let copied = picture == Picture::Copy;
        let checked =
            self.check(row.id, (&path, &facts, &keys), &film, copied, audio.len(), profile.settings.sdr, plan).await?;
        // The original was replaced meanwhile: this is a version of something that is gone.
        let same = self
            .locate(row.media_file_id)
            .and_then(|(path, _)| facts::file_stamp(&path).ok())
            .is_some_and(|now| now == stamp);
        // Or its title went to another library, and this folder is in the old one.
        if !same || self.library_of_version(row.id)? != Some(row.library_id) {
            return Ok(Outcome::Later);
        }
        pieces::tidy(working).map_err(io)?;
        let made = with_what_lies_beside(checked.facts, &facts, &audio, &sub_sources, beside);
        let film_stamp = facts::file_stamp(&film).map_err(io)?;
        let keys = {
            let film = film.clone();
            let index = tokio::task::spawn_blocking(move || keyframes::read_index(&film)).await.ok().flatten();
            keyframes::to_blob(&index.map(|i| i.times).unwrap_or_default())
        };
        let folder = format!("{FOLDER}/{}-{}", row.media_file_id, profile.id);
        let target = root.join(&folder);
        // Somebody may have begun to watch the older one.
        let in_use = || {
            let watched = self.inner.sessions.lock().unwrap_or_else(|p| p.into_inner());
            watched.values().any(|s| s.media_file_id == -row.id)
        };
        while row.again && in_use() {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        if target.exists() {
            std::fs::remove_dir_all(&target).map_err(io)?;
        }
        std::fs::rename(working, &target).map_err(io)?;
        if !profile.settings.only_smaller && film_stamp.0 as f64 > stamp.0 as f64 * AS_LARGE {
            notes.insert(0, "It is larger than the original: the file has to be converted for other devices, and a lower quality would look clearly worse.".into());
        } else if let Some(quality) = lowered {
            notes.insert(0, format!("Made with quality {quality}, so that it is not larger than the original."));
        }
        let notes = (!notes.is_empty()).then(|| notes.join(" "));
        self.db()
            .write()
            .execute(
                "UPDATE media_version SET state = 'ready', reason = ?1, folder = ?2,
                        source_bytes = coalesce((SELECT size_bytes FROM media_file WHERE id = media_file_id), ?3), size_bytes = ?4,
                        modified_at = ?5, facts = ?6, keyframes = ?7, copied = ?8, work_seconds = ?9, seconds = ?10,
                        source_height = ?11, play_failed_at = NULL, updated_at = ?12, settings = ?14, again = 0,
                        places = ?15, likeness = ?16, detail = ?17 WHERE id = ?13",
                params![
                    notes,
                    folder,
                    stamp.0,
                    film_stamp.0,
                    film_stamp.1,
                    serde_json::to_string(&made).unwrap_or_default(),
                    keys,
                    copied,
                    worked.as_secs_f64(),
                    facts.duration,
                    source.height,
                    facts::now(),
                    row.id,
                    made_with,
                    checked.places as i64,
                    checked.likeness,
                    checked.detail
                ],
            )
            .map_err(DbError::from)?;
        self.forget_failures(row.id)?;
        if let Picture::Encode { height } = picture {
            // What it took in truth, for the next estimate.
            let seconds = facts.duration.max(0.1);
            let sound = conversion::sound_bits(&facts, &audio) as f64;
            let bits = (film_stamp.0 as f64 * 8.0 / seconds - sound).max(1.0);
            let all = self.making().map_or(worked, |m| m.worked);
            let rest = all.saturating_sub(worked).as_secs_f64() / seconds;
            let measured = (bits, seconds / worked.as_secs_f64().max(0.001));
            let file = (row.media_file_id, row.library_id, stamp.0);
            self.keep_sample(file, &facts, height, profile.settings.quality, measured, Some(rest))?;
        }
        tracing::info!(
            version = row.id,
            profile = profile.name,
            copied,
            bytes = film_stamp.0,
            of = stamp.0,
            seconds = begun.elapsed().as_secs(),
            likeness = checked.likeness,
            detail = checked.detail,
            "a version was made"
        );
        Ok(Outcome::Ready)
    }

    /// Run ffmpeg for a version, or (`making` false) for a test before; it stands still while somebody
    /// watches. `length`: seconds of film in it;
    /// `part`: where in the step it begins, and how much of the step it is. Returns the time it worked, and what ffmpeg complained about.
    pub(crate) async fn run_step(
        &self,
        making: bool,
        args: &[String],
        length: f64,
        part: (f64, f64),
    ) -> Result<(Duration, String)> {
        let limit = Duration::from_secs_f64((length * 30.0).clamp(3600.0, 36.0 * 3600.0));
        let mut left = limit;
        let done = Arc::new(AtomicU64::new(0));
        let worked = std::sync::Mutex::new((Instant::now(), Duration::ZERO));
        let look = || {
            let still = self.stands_still(making);
            let mut worked = worked.lock().unwrap_or_else(|p| p.into_inner());
            let since = std::mem::replace(&mut worked.0, Instant::now()).elapsed();
            if !still {
                worked.1 += since;
            }
            if let Some(m) = self.making_now().as_mut().filter(|_| making) {
                if !still {
                    m.worked += since;
                }
                let made = done.load(Ordering::Relaxed) as f64 / 1e6;
                m.progress = part.0 + part.1 * (made / length.max(0.1)).clamp(0.0, 1.0);
                let speed = made / worked.1.as_secs_f64().max(0.1);
                m.speed = (made > 0.0 && worked.1.as_secs() >= 2).then_some(speed);
                m.seconds_left = m.speed.map(|s| (((length - made).max(0.0) + m.after) / s.max(0.001)) as i64);
            }
            still
        };
        match offline::run_ffmpeg(&self.ffmpeg(), args, &mut left, &look, &done, self.stop_flag()).await {
            Ok(errors) => Ok((limit.saturating_sub(left), errors)),
            Err(Error::Timeout) => Err(Error::TooLong(limit)),
            Err(e) => Err(e),
        }
    }

    /// Whether the work has to stand still now. A test before converting goes before the making itself,
    /// and is not held by its pause.
    fn stands_still(&self, making: bool) -> bool {
        if making {
            self.versions_wait_for().is_some() || self.is_testing()
        } else {
            self.watched_or_preparing().is_some()
        }
    }

    /// Make pieces of a film to learn how large and how quickly it is made, and which way works. `id`: the
    /// version it is for, or none for a test. `most`: the picture's quality goes down, step by step, until it
    /// has no more bits a second than this.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn sample(
        &self,
        id: Option<i64>,
        path: &Path,
        facts: &MediaFacts,
        source: &Stream,
        ways: &Ways,
        working: &Path,
        pieces: usize,
        most: Option<f64>,
    ) -> Result<Sampled> {
        let pieces = ((facts.duration / PIECE / 2.0) as usize).clamp(1, pieces);
        let length = PIECE.min(facts.duration.max(0.5));
        let mut last = Error::Ffmpeg("there was no way to make it".into());
        for (n, way) in ways.iter().enumerate() {
            let Some(mut encode) = way.clone() else { continue };
            let wanted = encode.quality.unwrap_or(0);
            let (mut quality, mut held) = (wanted, Held::No);
            let tried = loop {
                encode.quality = Some(quality);
                let tried = self.sample_once(id.is_some(), path, facts, source, &encode, working, pieces, length).await;
                let Ok((bits, _)) = &tried else { break tried };
                let too_large = most.is_some_and(|most| *bits > most);
                if !(too_large || (bits / 1e6 > TOO_MANY_MBPS && quality == wanted)) {
                    break tried;
                }
                if quality + NEXT_QUALITY > LAST_QUALITY {
                    held = if too_large { Held::InVain } else { held };
                    break tried;
                }
                quality += NEXT_QUALITY;
                held = if too_large { Held::Lowered } else { held };
            };
            match tried {
                Ok((bits, speed)) => return Ok(Sampled { way: n, quality, bits, speed, held }),
                // Ended from outside or told to stop: this way is as good as it was.
                Err(e @ (Error::Tool(_) | Error::Io(_) | Error::DiskFull | Error::Stopped | Error::Killed(_))) => {
                    return Err(e);
                }
                Err(e) => {
                    tracing::info!(version = ?id, "a sample failed, the next way is tried: {e}");
                    last = e;
                }
            }
        }
        Err(last)
    }

    /// Bits a second, and times the speed of watching.
    #[allow(clippy::too_many_arguments)]
    async fn sample_once(
        &self,
        making: bool,
        path: &Path,
        facts: &MediaFacts,
        source: &Stream,
        encode: &VideoEncode,
        working: &Path,
        pieces: usize,
        length: f64,
    ) -> Result<(f64, f64)> {
        let (mut bytes, mut seconds, mut work) = (0u64, 0.0, Duration::ZERO);
        let out = working.join("sample.mp4");
        for n in 0..pieces {
            let middle = facts.duration * (n as f64 + 0.5) / pieces as f64;
            let op = VideoOp::Encode(Box::new(encode.clone()));
            let job = Job {
                input: path.to_path_buf(),
                start: Some((middle - length / 2.0).max(0.0)),
                length: Some(length),
                maps: vec![Map::Video { index: source.index, source: Box::new(shown(source, &op)), op }],
                output: Output::File { path: out.clone(), container: Container::Mp4 },
            };
            let share = 1.0 / pieces as f64;
            work += self.run_step(making, &command::args(&job), length, (n as f64 * share, share)).await?.0;
            let made = facts::probe(&self.ffprobe(), &out).await?;
            // One look is enough to find a chip that makes another picture: then the next way is tried.
            if n == pieces / 2
                && let Some(video) = made.video()
            {
                let at = made.duration / 2.0;
                let original = look::Film { path, video: source, tone_map: encode.tone_map };
                let film = look::Film { path: &out, video, tone_map: None };
                let start = (middle - length / 2.0).max(0.0);
                if let Seen::Wrong(why) = look::compare(&self.ffmpeg(), &original, start + at, &film, at).await? {
                    return Err(Error::NotRight(format!("The picture of a sample is {why}.")));
                }
            }
            bytes += std::fs::metadata(&out).map_err(io)?.len();
            seconds += made.duration;
        }
        let _ = std::fs::remove_file(&out);
        if seconds < 0.1 {
            return Err(Error::Ffmpeg("the sample is empty".into()));
        }
        Ok((bytes as f64 * 8.0 / seconds, seconds / work.as_secs_f64().max(0.001)))
    }

    /// The text tracks for the MP4, and everything that is put beside it, in `working`: styled and
    /// picture subtitles, and fonts. What cannot be read is left out, with a note.
    async fn subtitles_of(
        &self,
        file: i64,
        path: &Path,
        facts: &MediaFacts,
        working: &Path,
    ) -> Result<(Vec<Map>, Vec<Option<u32>>, Vec<Stream>, Vec<String>)> {
        let (mut maps, mut sub_sources, mut beside, mut notes) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut wanted = Vec::new();
        for s in facts.subtitles() {
            let format = match s.codec.as_str() {
                "subrip" | "webvtt" | "mov_text" | "text" => {
                    maps.push(Map::Subtitle { index: s.index, mov_text: true });
                    sub_sources.push(Some(s.index));
                    continue;
                }
                "ass" | "ssa" => SubtitleFormat::Ass,
                "hdmv_pgs_subtitle" => SubtitleFormat::Sup,
                "dvd_subtitle" => SubtitleFormat::Mks,
                other => {
                    notes.push(format!("A subtitle of the kind {other} is only in the original."));
                    continue;
                }
            };
            wanted.push((s, format, format!("s{}.{}", s.index, format.extension())));
        }
        // All in one reading of the film; one by one when that fails, to leave out only the broken one.
        let out = |(s, format, name): &(&Stream, SubtitleFormat, String)| (s.index, *format, working.join(name));
        let all: Vec<_> = wanted.iter().map(out).collect();
        let read_before = working.join(SUBTITLES_READ).exists();
        let mut together = !all.is_empty();
        if together
            && !read_before
            && let Err(e) = self.run_step(true, &command::subtitles_args(path, &all), facts.duration, (0.0, 0.0)).await
        {
            if matches!(e, Error::Tool(_) | Error::Stopped | Error::Killed(_)) {
                return Err(e);
            }
            together = false;
        }
        if together {
            std::fs::write(working.join(SUBTITLES_READ), "").map_err(io)?;
        }
        for one in wanted {
            if !together {
                let read =
                    self.run_step(true, &command::subtitles_args(path, &[out(&one)]), facts.duration, (0.0, 0.0)).await;
                if let Err(e) = read {
                    if matches!(e, Error::Stopped | Error::Killed(_)) {
                        return Err(e);
                    }
                    let _ = std::fs::remove_file(working.join(&one.2));
                    tracing::warn!(file, index = one.0.index, "a subtitle could not be kept beside a version: {e}");
                    notes.push(format!("Subtitle {} could not be read and is only in the original.", one.0.index));
                    continue;
                }
            }
            let (s, format, name) = one;
            if format == SubtitleFormat::Ass {
                let styled = std::fs::read(working.join(&name)).map_err(io)?;
                let lines = plain::from_ass(&String::from_utf8_lossy(&styled));
                if !lines.is_empty() {
                    let text = working.join(format!(".plain-{}.srt", s.index));
                    std::fs::write(&text, lines).map_err(io)?;
                    maps.push(Map::SubtitleFile {
                        path: text,
                        language: s.language.clone(),
                        default: s.default,
                        forced: s.forced,
                    });
                    sub_sources.push(None);
                }
            }
            let from = Some(s.index);
            beside.push(Stream { index: SIDE + s.index, filename: Some(name), source_index: from, ..s.clone() });
        }
        for (index, name) in facts.font_attachments() {
            let kept = match self.extract_font_from_path(path, file, index, &name).await {
                Ok(from) => {
                    std::fs::create_dir_all(working.join("fonts")).map_err(io)?;
                    let stream = facts.streams.iter().find(|s| s.index == index).cloned().unwrap_or_default();
                    let stream = Stream { index: SIDE + index, ..stream };
                    // Under the name it is asked for by.
                    let probe = MediaFacts { streams: vec![stream.clone()], ..Default::default() };
                    let name = probe.font_attachments().pop().map_or(name.clone(), |(_, n)| n);
                    std::fs::copy(from, working.join("fonts").join(name)).map_err(io)?;
                    Some(stream)
                }
                Err(e @ Error::Killed(_)) => return Err(e),
                Err(_) => None,
            };
            match kept {
                Some(stream) => beside.push(stream),
                None => notes.push(format!("The font {name} could not be read and is only in the original.")),
            }
        }
        Ok((maps, sub_sources, beside, notes))
    }

    /// Whether what was made is whole: as long as the original, every sound track in it, the right kind
    /// of HDR, the same picture, and (when that was made anew) readable to its end.
    #[allow(clippy::too_many_arguments)]
    async fn check(
        &self,
        id: i64,
        (path, original, keys): (&Path, &MediaFacts, &[f64]),
        film: &Path,
        copied: bool,
        sounds: usize,
        sdr: bool,
        mut plan: Plan,
    ) -> Result<Checked> {
        let made = facts::probe(&self.ffprobe(), film).await?;
        let wrong = |why: String| Err(Error::NotRight(format!("The version is not right, so it is not used: {why}.")));
        // A text or sound track of the original may go on a little after the picture.
        if made.duration < original.duration - (original.duration * 0.002).max(2.0) {
            return wrong(format!("it has {:.0} of {:.0} seconds", made.duration, original.duration));
        }
        if made.audio().count() != sounds {
            return wrong(format!("it has {} of {sounds} sound tracks", made.audio().count()));
        }
        let (Some(video), Some(source)) = (made.video(), original.video()) else {
            return wrong("it has no picture".into());
        };
        let wanted = source.hdr_base().filter(|b| !sdr && !matches!(*b, "sdr" | "dovi"));
        let dovi_only = source.hdr_base() == Some("dovi");
        if !(copied && dovi_only) && video.hdr_base().filter(|b| *b != "sdr") != wanted {
            return wrong(format!("its colours are {:?} and not {wanted:?}", video.hdr));
        }
        // The looks at the picture are about a tenth of this step.
        let looks = if copied { 1.0 } else { 0.1 };
        let tone_map = ((dovi_only || (sdr && source.hdr.is_some())) && !copied).then(|| self.software_tone_map());
        let original_film = look::Film { path, video: source, tone_map };
        let made_film = look::Film { path: film, video, tone_map: None };
        let length = made.duration.min(original.duration);
        let (places, likeness, detail) =
            self.compare_pictures(id, &original_film, &made_film, length, keys, looks).await?;
        let checked = Checked { places, likeness, detail, facts: made.clone() };
        if copied {
            return Ok(checked);
        }
        if let Ok((size, modified)) = facts::file_stamp(film) {
            plan.read.of(size, modified);
        }
        let pace = std::sync::Mutex::new(Pace::new(plan.read.to));
        let look = |at: f64, _: bool| {
            let still = self.stands_still(true);
            let (since, speed) = pace.lock().unwrap_or_else(|p| p.into_inner()).look(still, at);
            if let Some(m) = self.making_now().as_mut() {
                m.worked += since;
                m.progress = looks + (1.0 - looks) * (at / made.duration.max(0.1)).clamp(0.0, 1.0);
                m.speed = speed;
                m.seconds_left = speed.map(|s| ((made.duration - at).max(0.0) / s.max(0.001)) as i64);
            }
            still
        };
        let working = film.parent().unwrap_or(film).to_path_buf();
        let mut state = std::mem::take(&mut plan.read);
        let plan = std::sync::Mutex::new(plan);
        let keep = |read: &ReadTo| {
            let mut plan = plan.lock().unwrap_or_else(|p| p.into_inner());
            plan.read = read.clone();
            let _ = plan.save(&working);
        };
        match self.read_pieces(film, &made, &mut state, &look, &keep).await? {
            None => Ok(checked),
            Some(why) => wrong(why),
        }
    }

    /// Compare the picture of a version with the original's at places all over the film. Returns at how
    /// many, how alike they are on average, and how much of the detail is left. `part`: how much of the
    /// step it is.
    async fn compare_pictures(
        &self,
        id: i64,
        original: &look::Film<'_>,
        made: &look::Film<'_>,
        length: f64,
        keys: &[f64],
        part: f64,
    ) -> Result<(usize, f64, f64)> {
        let wrong = |why: String| Err(Error::NotRight(why));
        let (mut same, mut likeness, mut detail) = (0usize, 0.0, 0.0);
        let places = places(length, keys);
        for (n, at) in places.iter().enumerate() {
            let mut seen = Seen::Nothing;
            // A second look a little later, before it is called wrong: a film may have a broken moment.
            for at in [*at, (at + 1.0).min((length - 0.2).max(0.0))] {
                while self.stands_still(true) {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                let since = Instant::now();
                seen = look::compare(&self.ffmpeg(), original, at, made, at).await?;
                if let Some(m) = self.making_now().as_mut() {
                    m.worked += since.elapsed();
                    m.progress = part * (n + 1) as f64 / places.len() as f64;
                }
                if matches!(seen, Seen::Same(..)) {
                    break;
                }
            }
            match seen {
                Seen::Same(like, kept) => {
                    (same, likeness, detail) = (same + 1, likeness + like, detail + kept);
                }
                Seen::Wrong(why) => {
                    let (h, m, s) = (*at as u64 / 3600, *at as u64 / 60 % 60, *at as u64 % 60);
                    return wrong(format!("Its picture is {why} (at {h}:{m:02}:{s:02}), so it is not used."));
                }
                Seen::Nothing => {}
            }
        }
        if same * 2 < places.len() || same == 0 {
            return wrong("Its picture could not be compared with the original, so it is not used.".into());
        }
        let (likeness, detail) = (likeness / same as f64, detail / same as f64);
        if !look::good_enough(likeness, detail) {
            tracing::warn!(version = id, likeness, detail, "a version looks worse than its original");
            return wrong("Its picture is clearly worse than the original's, so it is not used.".into());
        }
        Ok((same, likeness, detail))
    }
}

/// Moments all over a film, each just after a keyframe where they are known: from there a picture is read
/// quickly.
fn places(length: f64, keys: &[f64]) -> Vec<f64> {
    let count = ((length / 2.0) as usize).clamp(1, PLACES);
    let mut out: Vec<f64> = Vec::with_capacity(count);
    for n in 0..count {
        let middle = length * (n as f64 + 0.5) / count as f64;
        let key = keys.partition_point(|k| *k <= middle).checked_sub(1).map(|i| keys[i] + 0.15);
        let at = key.filter(|k| middle - k < length / count as f64 && *k < length - 0.2).unwrap_or(middle);
        if out.last().is_none_or(|last| at > last + 0.5) {
            out.push(at);
        }
    }
    out
}

/// The facts of a version: what the probe says, the names of the sound tracks (which MP4 does not keep),
/// and what lies beside it. Plain lines whose styled original is there are not listed twice.
fn with_what_lies_beside(
    mut made: MediaFacts,
    original: &MediaFacts,
    audio: &[(u32, command::AudioOp)],
    sub_sources: &[Option<u32>],
    beside: Vec<Stream>,
) -> MediaFacts {
    let named = |index: u32| original.streams.iter().find(|s| s.index == index);
    for (track, (index, _)) in made.streams.iter_mut().filter(|s| s.kind == "audio").zip(audio) {
        if let Some(from) = named(*index) {
            (track.title, track.language) = (from.title.clone(), from.language.clone());
            track.source_index = Some(*index);
            track.atmos |= from.atmos && track.codec == "eac3" && track.channels == from.channels;
        }
    }
    let in_file: Vec<u32> = made.subtitles().map(|s| s.index).collect();
    if in_file.len() == sub_sources.len() {
        for (track, source_idx) in in_file.iter().zip(sub_sources) {
            let from = source_idx.and_then(named);
            made.streams.retain_mut(|s| {
                if s.index != *track || s.kind != "subtitle" {
                    return true;
                }
                let Some(from) = from else { return false };
                (s.title, s.default, s.forced) = (from.title.clone(), from.default, from.forced);
                (s.hearing_impaired, s.source_index) = (from.hearing_impaired, Some(from.index));
                true
            });
        }
    }
    made.streams.retain(|s| s.kind != "data");
    made.streams.extend(beside);
    made
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(file: i64, codec: &str, height: u32, hdr: Option<&str>, sound: &str, mbps: u64) -> Candidate {
        let video = Stream {
            kind: "video".into(),
            codec: codec.into(),
            width: Some(height * 16 / 9),
            height: Some(height),
            bit_depth: Some(if hdr.is_some() { 10 } else { 8 }),
            hdr: hdr.map(str::to_string),
            ..Default::default()
        };
        let audio = Stream { index: 1, kind: "audio".into(), codec: sound.into(), ..Default::default() };
        let facts = MediaFacts {
            container: if file < 0 { "mov,mp4" } else { "matroska,webm" }.into(),
            duration: 6000.0,
            bit_rate: Some(mbps * 1_000_000),
            streams: vec![video, audio],
            ..Default::default()
        };
        let info = VersionInfo {
            version_id: (-file).max(0),
            name: None,
            width: None,
            height: None,
            codec: None,
            hdr: None,
            size_bytes: 0,
            bitrate: None,
        };
        Candidate { file, info, facts, indexed: true, left_out: false }
    }

    fn device(screen: Option<u32>) -> plan::Profile {
        serde_json::from_value(serde_json::json!({
            "containers": ["mp4"], "displayHeight": screen,
            "video": [{"codec": "h264"}, {"codec": "hevc", "bitDepth": [8, 10], "hdr": ["hdr10"]}],
            "audio": [{"codec": "aac"}, {"codec": "eac3"}]
        }))
        .unwrap()
    }

    #[test]
    fn a_device_gets_the_best_picture_it_plays_without_encoding() {
        let film = || {
            vec![
                candidate(1, "hevc", 2160, Some("hdr10"), "eac3", 60),
                candidate(-1, "hevc", 1080, Some("hdr10"), "eac3", 4),
            ]
        };
        let best = |files: &[Candidate], profile: &plan::Profile, max_height: Option<u32>, max_bitrate: u64| {
            Streaming::best_version(files, profile, &Choice { max_height, max_bitrate, ..Default::default() }).unwrap()
        };
        assert_eq!(best(&film(), &device(None), None, 0), 1);
        assert_eq!(best(&film(), &device(Some(2160)), None, 0), 1);
        assert_eq!(best(&film(), &device(Some(1179)), None, 0), 1, "a small screen shows no difference: the original");
        assert_eq!(best(&film(), &device(None), None, 20_000_000), -1, "too much for the line");
        assert_eq!(best(&film(), &device(None), Some(1080), 0), -1, "asked for as 1080p");
        let mut dts = film();
        dts[0].facts.streams[1].codec = "dts".into();
        assert_eq!(best(&dts, &device(Some(1179)), None, 0), -1, "its sound is ready");
        assert_eq!(best(&dts, &device(None), None, 0), 1, "but a better picture counts more");
        // Nothing plays as it is: the smaller one is less work.
        let mut old = device(None);
        old.video.pop();
        assert_eq!(best(&film(), &old, None, 0), -1);
        // A video that has to be converted, and one that is ready.
        let av1 = [candidate(1, "av1", 2160, None, "aac", 10), candidate(-1, "hevc", 1080, None, "aac", 3)];
        assert_eq!(best(&av1, &device(None), None, 0), -1);
        // Without its keyframes the original would be encoded.
        let mut unread = film();
        unread[0].indexed = false;
        assert_eq!(best(&unread, &device(None), None, 0), -1);
    }

    #[test]
    fn only_a_folder_of_a_version_is_ever_removed() {
        for (folder, ours) in [
            (".alphareign-versions/12-1", true),
            (".alphareign-versions", false),
            (".alphareign-versions/", false),
            (".alphareign-versions/..", false),
            (".alphareign-versions/12-1/fonts", false),
            ("Film (2020)/12-1", false),
            ("", false),
            ("/", false),
        ] {
            assert_eq!(is_ours(folder), ours, "{folder}");
        }
    }
}
