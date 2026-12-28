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
use serde::Serialize;

use crate::command::{self, Container, Hardware, Job, Map, Output, SubtitleFormat, VideoCodec, VideoEncode, VideoOp};
use crate::conversion::{self, Picture, Work};
use crate::facts::{self, MediaFacts, Stream};
use crate::plan::{self, Choice, Decision, Method};
use crate::{Error, Next, Result, StartRequest, Streaming, Way, keyframes, offline, offline_queue, plain};

/// The folder inside a library that holds the versions: hidden, so that Plex and Jellyfin pass it over.
pub const FOLDER: &str = ".alphareign-versions";
const FILM: &str = "film.mp4";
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
/// `only_smaller`: at most this much of the original's size.
const SMALLER: f64 = 0.75;
/// A film that would take longer is left alone.
const TOO_LONG_HOURS: f64 = 24.0;
/// A deleted original may come back (a disk that was away): its versions stay for a day.
const GRACE: i64 = 86_400;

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
    pub height: Option<u32>,
    pub copied: bool,
    /// A device could not play it, so it is not sent any more.
    pub play_failed: bool,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Estimate {
    /// Files without a version of this profile.
    pub files: i64,
    /// Of these: probably made, probably left alone after a sample, and fine as they are.
    pub make: i64,
    pub sample_only: i64,
    pub native: i64,
    /// Not read yet: nothing can be said about them.
    pub unread: i64,
    pub seconds: i64,
    pub bytes: i64,
    pub free_bytes: Option<i64>,
}

struct Row {
    id: i64,
    media_file_id: i64,
    library_id: i64,
    profile_id: Option<i64>,
}

/// The original (its id) or a version (minus its id), as something to play.
pub(crate) struct Candidate {
    pub file: i64,
    pub info: VersionInfo,
    pub facts: MediaFacts,
    /// Its keyframes are known: it can be repackaged without encoding.
    pub indexed: bool,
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

struct Sampled {
    way: usize,
    quality: u32,
    bits: f64,
    speed: f64,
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
        *self.making_now() = Some(Making { id, step, progress: 0.0, speed: None, seconds_left: None });
    }

    /// What making versions waits for now: `paused` (by the owner), `playback` (somebody watches),
    /// `download` (one is prepared for a device), or nothing.
    pub fn versions_wait_for(&self) -> Option<&'static str> {
        if self.inner.settings.get_bool("streaming.versions_paused") {
            return Some("paused");
        }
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

    /// The versions of a file that are ready and that no device failed to play, by id.
    pub(crate) fn ready_versions(&self, media_file_id: i64) -> Result<Vec<(i64, String)>> {
        let conn = self.db().read()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, name FROM media_version
                  WHERE media_file_id = ?1 AND state = 'ready' AND play_failed_at IS NULL ORDER BY id",
            )
            .map_err(DbError::from)?;
        let rows = stmt.query_map([media_file_id], |r| Ok((r.get(0)?, r.get(1)?))).map_err(DbError::from)?;
        Ok(rows.collect::<rusqlite::Result<_>>().map_err(DbError::from)?)
    }

    /// A device could not play a version: from now on it is not chosen by itself.
    pub(crate) fn version_failed_to_play(&self, id: i64) -> Result<()> {
        tracing::warn!(version = id, "a kept version did not play; the original is sent instead");
        let sql = "UPDATE media_version SET play_failed_at = ?1 WHERE id = ?2";
        self.db().write().execute(sql, params![facts::now(), id]).map_err(DbError::from)?;
        Ok(())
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
    pub(crate) async fn all_versions(&self, media_file_id: i64) -> Result<Vec<Candidate>> {
        let mut out = Vec::new();
        let mut add = |file: i64, name: Option<String>, facts: MediaFacts, keys: &[f64], bytes: i64| {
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
            out.push(Candidate { file, info, facts, indexed: !keys.is_empty() });
        };
        let (path, _) = self.locate(media_file_id).ok_or(Error::NotFound)?;
        let (facts, keys, stamp) = self.facts_for(media_file_id, &path).await?;
        add(media_file_id, None, facts, &keys, stamp.0);
        for (id, name) in self.ready_versions(media_file_id)? {
            let Some((path, _)) = self.version_file(id) else { continue };
            if let Ok((facts, keys, stamp)) = self.version_facts(id, &path) {
                add(-id, Some(name), facts, &keys, stamp.0);
            }
        }
        Ok(out)
    }

    /// What an app may offer for an item: the original and its versions.
    pub async fn versions_of_item(&self, item_id: i64) -> Result<Vec<VersionInfo>> {
        let file = self.pick_file(item_id, None)?;
        Ok(self.all_versions(file).await?.into_iter().map(|c| c.info).collect())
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
        let decided: Vec<_> = files.iter().map(|c| (c, plan::decide(&c.facts, profile, &choice))).collect();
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

    /// What a device downloads when the person did not choose: a version it plays as it is, in the
    /// quality asked for, or the original.
    pub(crate) async fn version_to_download(
        &self,
        original: i64,
        quality: &str,
        profile: &plan::Profile,
    ) -> Result<i64> {
        if self.ready_versions(original)?.is_empty() {
            return Ok(original);
        }
        let mut files = self.all_versions(original).await?;
        let lines = |c: &Candidate| c.facts.video().map_or(0, |v| v.width.unwrap_or(0).max(v.height.unwrap_or(0)));
        let of_original = lines(&files[0]);
        let max_height = crate::quality_height(Some(quality));
        let profile = plan::Profile { max_bitrate: 0, ..profile.clone() };
        let choice = Choice { max_height, ..Default::default() };
        // The original quality is the whole picture of the original.
        files.retain(|c| c.file == original || max_height.is_some() || lines(c) * 50 >= of_original * 49);
        files.retain(|c| plan::decide(&c.facts, &profile, &choice).method == Method::Direct);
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

    /// What a start plays: after a failure what comes next; the version the person chose; else the best
    /// for the device (see `best_version`).
    pub(crate) async fn choose_version(
        &self,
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
        let files = self.all_versions(original).await?;
        let there = |file: i64| files.iter().any(|c| c.file == file);
        let choice = Choice {
            max_height: crate::quality_height(request.quality.as_deref()),
            max_bitrate: limit,
            ..Default::default()
        };
        let mut file = match (first, request.version_id) {
            (Some(file), _) if there(file) => file,
            (Some(_), _) | (None, Some(0)) => original,
            (None, Some(version)) if version > 0 && there(-version) => -version,
            _ => Self::best_version(&files, &request.profile, &choice).unwrap_or(original),
        };
        // Too much for the line: a smaller version first, before anything is encoded.
        let stalled = request.previous.as_ref().is_some_and(|p| p.failed == "stalled");
        if let Some(next) = after.as_mut().filter(|n| stalled && n.at_least >= Way::Transcode) {
            let rate = |c: &Candidate| c.facts.bit_rate.unwrap_or(0);
            let now = files.iter().find(|c| c.file == file).map_or(0, rate);
            let smaller = files
                .iter()
                .filter(|c| c.file < 0 && c.file != file && rate(c) > 0 && (rate(c) as f64) < now as f64 * 0.75)
                .filter(|c| !next.failed.iter().any(|(f, _)| *f == c.file))
                .filter(|c| plan::decide(&c.facts, &request.profile, &choice).method != Method::Transcode)
                .max_by_key(|c| rate(c));
            if let Some(smaller) = smaller {
                file = smaller.file;
                (next.file, next.at_least, next.max_height) = (file, Way::Direct, None);
            }
        }
        // A subtitle that lies beside a version cannot be drawn into its picture.
        if let Some(version) = files.iter().find(|c| c.file == file && file < 0) {
            let (_, subtitle) = self.tracks_in(numbered, file, &version.facts, request);
            let decision = plan::decide(&version.facts, &request.profile, &Choice { subtitle, ..choice });
            let lost = request.subtitle_track.is_some() && subtitle.is_none();
            if lost || decision.subtitle.is_some_and(|s| s.action == "burn") {
                file = original;
            }
        }
        Ok(Chosen { file, after, versions: files.into_iter().map(|c| c.info).collect() })
    }

    // ----- the list of what is to be made ------------------------------------------------------

    /// After a start of the server: what was being made begins anew, and its half-made files go.
    pub fn recover_versions(&self) -> Result<()> {
        let libraries: Vec<i64> = {
            let conn = self.db().write();
            conn.execute("UPDATE media_version SET state = 'waiting' WHERE state = 'making'", [])
                .map_err(DbError::from)?;
            let mut stmt = conn.prepare("SELECT id FROM library").map_err(DbError::from)?;
            let rows = stmt.query_map([], |r| r.get(0)).map_err(DbError::from)?;
            rows.collect::<rusqlite::Result<_>>().map_err(DbError::from)?
        };
        for root in libraries.into_iter().filter_map(|id| self.library_root(id)) {
            for entry in std::fs::read_dir(root.join(FOLDER)).into_iter().flatten().flatten() {
                if entry.file_name().to_string_lossy().starts_with(".making-") {
                    let _ = std::fs::remove_dir_all(entry.path());
                }
            }
        }
        Ok(())
    }

    /// New files get their place in the list; versions whose original is gone for a day go too, and
    /// those whose original was replaced are made anew.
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
                  WHERE f.deleted_at IS NULL AND i.kind IN ('movie', 'episode') AND f.added_at >= e.since",
                [now],
            )
            .map_err(DbError::from)?;
        // The files of a library that was removed stay where they are, as its films do.
        self.db()
            .write()
            .execute("DELETE FROM media_version WHERE library_id NOT IN (SELECT id FROM library)", [])
            .map_err(DbError::from)?;
        let gone = "SELECT v.id, v.library_id, v.folder FROM media_version v
                      LEFT JOIN media_file f ON f.id = v.media_file_id AND f.item_id = v.item_id
                     WHERE v.state != 'making' AND (f.id IS NULL OR f.deleted_at < ?1)";
        for (id, library, folder) in self.folders(gone, now - GRACE)? {
            if self.remove_folder(library, folder.as_deref()) {
                let conn = self.db().write();
                conn.execute("DELETE FROM media_version WHERE id = ?1", [id]).map_err(DbError::from)?;
            }
        }
        let changed = "SELECT v.id, v.library_id, v.folder FROM media_version v
                         JOIN media_file f ON f.id = v.media_file_id AND f.deleted_at IS NULL
                        WHERE v.state NOT IN ('making', 'waiting') AND v.source_bytes != f.size_bytes AND ?1 > 0";
        for (id, library, folder) in self.folders(changed, now)? {
            if self.remove_folder(library, folder.as_deref()) {
                self.set_state(id, "waiting", None)?;
            }
        }
        Ok(())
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
        self.db()
            .write()
            .execute(
                "DELETE FROM media_version WHERE state = 'waiting' AND folder IS NULL AND NOT EXISTS (
                    SELECT 1 FROM title_profile e JOIN item i ON i.title_id = e.title_id
                     WHERE i.id = media_version.item_id AND e.profile_id = media_version.profile_id)",
                [],
            )
            .map_err(DbError::from)?;
        Ok(())
    }

    /// The files of a library or title that have no version of a profile yet, or whose last try failed.
    fn without_version(&self, library: Option<i64>, title: Option<i64>, profile_id: i64) -> Result<Vec<i64>> {
        let conn = self.db().read()?;
        let mut stmt = conn
            .prepare(
                "SELECT f.id FROM media_file f JOIN item i ON i.id = f.item_id JOIN title t ON t.id = i.title_id
                   JOIN title_profile e ON e.title_id = t.id AND e.profile_id = ?3
                  WHERE f.deleted_at IS NULL AND i.kind IN ('movie', 'episode')
                    AND (?1 IS NULL OR t.library_id = ?1) AND (?2 IS NULL OR t.id = ?2)
                    AND NOT EXISTS (SELECT 1 FROM media_version v
                                     WHERE v.media_file_id = f.id AND v.profile_id = ?3 AND v.state != 'failed')
                  ORDER BY t.sort_name, i.season_number, i.episode_number, f.id",
            )
            .map_err(DbError::from)?;
        let rows = stmt.query_map(params![library, title, profile_id], |r| r.get(0)).map_err(DbError::from)?;
        Ok(rows.collect::<rusqlite::Result<_>>().map_err(DbError::from)?)
    }

    /// What making the versions of existing files would take. Changes nothing.
    pub async fn estimate_existing(
        &self,
        library: Option<i64>,
        title: Option<i64>,
        profile_id: i64,
    ) -> Result<Estimate> {
        let settings = self.conversion_profile(profile_id)?.settings;
        self.ensure_capabilities().await;
        let speeds = self.measured_speeds()?;
        let mut out = Estimate::default();
        let mut root = None;
        for file in self.without_version(library, title, profile_id)? {
            out.files += 1;
            let stored = facts::load(self.db(), file)?;
            let Some((bytes, facts)) = stored.and_then(|s| Some((s.size_bytes, s.facts?))) else {
                out.unread += 1;
                continue;
            };
            if root.is_none() {
                root = self.locate(file).and_then(|(path, _)| path.parent().map(Path::to_path_buf));
            }
            match conversion::work_on(&facts, &settings, bytes) {
                Work::Nothing(_) => out.native += 1,
                Work::Make { picture: Picture::Copy, .. } => {
                    out.make += 1;
                    out.seconds += 60;
                    out.bytes += bytes;
                }
                Work::Make { picture: Picture::Encode { height }, audio } => {
                    // The sample.
                    out.seconds += 60;
                    let bits =
                        usual_bits(&facts, height, settings.quality) + conversion::sound_bits(&facts, &audio) as f64;
                    let size = bits / 8.0 * facts.duration;
                    if settings.only_smaller && size > bytes as f64 * SMALLER {
                        out.sample_only += 1;
                        continue;
                    }
                    out.make += 1;
                    out.bytes += size as i64;
                    out.seconds += (facts.duration / self.usual_speed(&facts, speeds)) as i64;
                }
            }
        }
        out.free_bytes = root.and_then(|r| fs4::available_space(r).ok()).map(|b| b as i64);
        Ok(out)
    }

    /// Times the speed of watching that encoding took here: for sources larger than 1080p, and others.
    fn measured_speeds(&self) -> Result<(Option<f64>, Option<f64>)> {
        let conn = self.db().read()?;
        let speed = |large: bool| {
            conn.query_row(
                "SELECT sum(seconds) / sum(work_seconds) FROM media_version
                  WHERE state = 'ready' AND copied = 0 AND work_seconds > 0 AND (source_height > 1200) = ?1
                 HAVING count(*) >= 3",
                [large],
                |r| r.get::<_, Option<f64>>(0),
            )
            .optional()
            .map(Option::flatten)
            .map_err(DbError::from)
        };
        Ok((speed(true)?, speed(false)?))
    }

    fn usual_speed(&self, facts: &MediaFacts, measured: (Option<f64>, Option<f64>)) -> f64 {
        let video = facts.video();
        let large = video.and_then(|v| v.height).unwrap_or(0) > 1200;
        if let Some(speed) = if large { measured.0 } else { measured.1 } {
            return speed.max(0.01);
        }
        if self.hevc_hardware() == Hardware::None {
            // The slower way of the processor, against the quick one of the start-up test.
            let quick = self.capabilities().and_then(|c| c.fps_1080).unwrap_or(48.0) / 24.0;
            return (quick * if large { 0.12 } else { 0.2 }).max(0.01);
        }
        // As measured on a Celeron J4125 (docs/streaming/file-rules.md).
        let by_processor =
            video.is_some_and(|v| v.codec == "av1" || (v.codec == "h264" && v.bit_depth.unwrap_or(8) > 8));
        match (by_processor, large) {
            (true, true) => 0.6,
            (true, false) => 1.6,
            (false, true) => 2.4,
            (false, false) => 3.5,
        }
    }

    /// Put the existing files of a library or title in the list. Returns how many.
    pub fn make_existing(&self, library: Option<i64>, title: Option<i64>, profile_id: i64) -> Result<usize> {
        let name = self.conversion_profile(profile_id)?.name;
        let files = self.without_version(library, title, profile_id)?;
        let mut conn = self.db().write();
        let tx = conn.transaction().map_err(DbError::from)?;
        for file in &files {
            tx.execute(
                "INSERT INTO media_version
                        (media_file_id, item_id, library_id, profile_id, name, state, existing, created_at, updated_at)
                 SELECT id, item_id, library_id, ?2, ?3, 'waiting', 1, ?4, ?4 FROM media_file WHERE id = ?1
                 ON CONFLICT(media_file_id, profile_id) DO UPDATE SET state = 'waiting', reason = NULL, updated_at = ?4",
                params![file, profile_id, name, facts::now()],
            )
            .map_err(DbError::from)?;
        }
        tx.commit().map_err(DbError::from)?;
        Ok(files.len())
    }

    /// Take what still waits of the existing files off the list.
    pub fn cancel_existing(&self, profile_id: i64) -> Result<usize> {
        let sql =
            "DELETE FROM media_version WHERE state = 'waiting' AND existing = 1 AND folder IS NULL AND profile_id = ?1";
        Ok(self.db().write().execute(sql, [profile_id]).map_err(DbError::from)?)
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
            .prepare(
                "SELECT p.id, p.name, count(*) FROM conversion_profile p JOIN media_version v ON v.profile_id = p.id
                  WHERE p.go_on = 0 AND v.state = 'waiting' AND v.existing = 1
                    AND (SELECT count(*) FROM media_version r
                          WHERE r.profile_id = p.id AND r.existing = 1 AND r.state = 'ready') >= ?1
                  GROUP BY p.id ORDER BY p.id",
            )
            .map_err(DbError::from)?;
        let rows = stmt.query_map([FIRST], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(DbError::from)?;
        Ok(rows.collect::<rusqlite::Result<_>>().map_err(DbError::from)?)
    }

    /// Remove a version by hand; it is not made again by itself. The original stays.
    pub fn remove_version(&self, id: i64) -> Result<()> {
        let conn = self.db().read()?;
        let row: Option<(String, i64, Option<String>)> = conn
            .query_row("SELECT state, library_id, folder FROM media_version WHERE id = ?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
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
        let conn = self.db().write();
        let played = "UPDATE media_version SET play_failed_at = NULL WHERE id = ?1 AND state = 'ready'";
        let made = "UPDATE media_version SET state = 'waiting', reason = NULL, updated_at = ?2
                     WHERE id = ?1 AND state IN ('failed', 'left') AND profile_id IS NOT NULL";
        let changed = conn.execute(played, [id]).map_err(DbError::from)?
            + conn.execute(made, params![id, facts::now()]).map_err(DbError::from)?;
        if changed == 0 { Err(Error::NotFound) } else { Ok(()) }
    }

    fn set_state(&self, id: i64, state: &str, reason: Option<&str>) -> Result<()> {
        self.db()
            .write()
            .execute(
                "UPDATE media_version SET state = ?1, reason = ?2, updated_at = ?3,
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
                        v.play_failed_at IS NOT NULL
                   FROM media_version v LEFT JOIN item i ON i.id = v.item_id LEFT JOIN title t ON t.id = i.title_id
                   LEFT JOIN media_file f ON f.id = v.media_file_id
                  WHERE (?1 IS NULL OR t.id = ?1) AND (?2 IS NULL OR v.state = ?2)
                  ORDER BY CASE WHEN ?2 = 'waiting' THEN v.existing END, CASE WHEN ?2 = 'waiting' THEN v.id END,
                           CASE WHEN ?1 IS NOT NULL THEN i.season_number END,
                           CASE WHEN ?1 IS NOT NULL THEN i.episode_number END, v.updated_at DESC, v.id DESC LIMIT ?3",
            )
            .map_err(DbError::from)?;
        let rows = stmt
            .query_map(params![title, state, limit], |r| {
                let facts: Option<MediaFacts> =
                    r.get::<_, Option<String>>(15)?.and_then(|f| serde_json::from_str(&f).ok());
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
                    height: facts.and_then(|f| f.video().and_then(|v| v.height)),
                    copied: r.get(13)?,
                    play_failed: r.get(16)?,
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
                   FROM media_version GROUP BY state",
            )
            .map_err(DbError::from)?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(DbError::from)?;
        Ok(rows.collect::<rusqlite::Result<_>>().map_err(DbError::from)?)
    }

    // ----- making one --------------------------------------------------------------------------

    /// Make the next version of the list, if there is one and nothing holds it back. Returns whether
    /// something was done, so that the next can follow at once.
    pub async fn make_next_version(&self) -> Result<bool> {
        if self.versions_wait_for().is_some() {
            return Ok(false);
        }
        let row: Option<Row> = {
            let conn = self.db().read()?;
            conn.query_row(
                "SELECT v.id, v.media_file_id, v.library_id, v.profile_id
                   FROM media_version v JOIN conversion_profile p ON p.id = v.profile_id
                   JOIN media_file f ON f.id = v.media_file_id AND f.deleted_at IS NULL
                  WHERE v.state = 'waiting' AND (v.existing = 0 OR p.go_on = 1 OR
                        (SELECT count(*) FROM media_version r
                          WHERE r.profile_id = p.id AND r.existing = 1 AND r.state = 'ready') < ?1)
                  ORDER BY v.existing, v.id LIMIT 1",
                [FIRST],
                |r| Ok(Row { id: r.get(0)?, media_file_id: r.get(1)?, library_id: r.get(2)?, profile_id: r.get(3)? }),
            )
            .optional()
            .map_err(DbError::from)?
        };
        let Some(row) = row else {
            self.inner.versions_need_room.store(false, Ordering::Relaxed);
            return Ok(false);
        };
        // An empty folder is a disk that is not there now.
        let is_there = |root: &PathBuf| std::fs::read_dir(root).is_ok_and(|mut entries| entries.next().is_some());
        let Some(root) = self.library_root(row.library_id).filter(is_there) else { return Ok(false) };
        self.set_state(row.id, "making", None)?;
        let working = root.join(FOLDER).join(format!(".making-{}", row.id));
        let _guard = MakingGuard(self);
        self.step(row.id, "sample");
        let made = self.make_version(&row, &root, &working).await;
        let _ = std::fs::remove_dir_all(&working);
        let no_room = matches!(made, Err(Error::NoRoom | Error::DiskFull));
        self.inner.versions_need_room.store(no_room, Ordering::Relaxed);
        match made {
            Ok(Outcome::Ready) => {}
            Ok(Outcome::Left(why)) => self.set_state(row.id, "left", Some(&why))?,
            Ok(Outcome::Later) | Err(Error::NoRoom | Error::DiskFull) => {
                self.set_state(row.id, "waiting", None)?;
                return Ok(false);
            }
            // ffmpeg itself does not start: that says nothing about the film.
            Err(e @ Error::Tool(_)) => {
                self.set_state(row.id, "waiting", None)?;
                return Err(e);
            }
            Err(e) => {
                tracing::warn!(version = row.id, "a version could not be made: {e}");
                self.set_state(row.id, "failed", Some(&offline_queue::reason(&e)))?;
            }
        }
        Ok(true)
    }

    fn hevc_hardware(&self) -> Hardware {
        let hardware = self.hardware_for(VideoCodec::Hevc);
        let works = self.capabilities().is_some_and(|c| c.encoder_works(VideoCodec::Hevc.encoder(hardware)));
        if works { hardware } else { Hardware::None }
    }

    /// The ways to make the picture of a film, the quickest first.
    fn ways(&self, source: &Stream, picture: Picture, quality: u32) -> Ways {
        let Picture::Encode { height } = picture else { return vec![None] };
        // Dolby Vision without a base layer has no colours other devices show: it becomes SDR.
        let tone_map = (source.hdr_base() == Some("dovi")).then(|| self.software_tone_map());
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
        let profile = self.conversion_profile(row.profile_id.unwrap_or(0))?;
        let (path, item_id) = self.locate(row.media_file_id).ok_or(Error::NotFound)?;
        let _held = self.hold_offline_item(item_id);
        let (facts, _, stamp) = self.facts_for(row.media_file_id, &path).await?;
        let (picture, audio) = match conversion::work_on(&facts, &profile.settings, stamp.0) {
            Work::Nothing(why) => return Ok(Outcome::Left(why.into())),
            Work::Make { picture, audio } => (picture, audio),
        };
        let source = facts.video().ok_or(Error::NotFound)?;
        std::fs::create_dir_all(working).map_err(io)?;
        let mut ways = self.ways(source, picture, profile.settings.quality);
        let mut bytes = stamp.0 as f64;
        if picture != Picture::Copy {
            self.ensure_capabilities().await;
            ways = self.ways(source, picture, profile.settings.quality);
            let Some(sample) = self.sample(row.id, &path, &facts, source, &ways, working).await? else {
                return Ok(Outcome::Later);
            };
            bytes = (sample.bits + conversion::sound_bits(&facts, &audio) as f64) / 8.0 * facts.duration;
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
            ways = self.ways(source, picture, sample.quality).split_off(sample.way);
        }
        let reserve = self.reserve();
        let free = || fs4::available_space(root).unwrap_or(u64::MAX);
        if free().saturating_sub(bytes as u64) < reserve {
            return Err(Error::NoRoom);
        }

        self.step(row.id, "convert");
        let begun = Instant::now();
        let mut maps: Vec<Map> = audio
            .iter()
            .enumerate()
            .map(|(n, (index, op))| Map::Audio { index: *index, op: op.clone(), default: n == 0 })
            .collect();
        let (texts, beside, notes) = self.subtitles_of(row.media_file_id, &path, &facts, working).await?;
        maps.extend(texts);
        let film = working.join(FILM);
        // It ends when the disk is full, whatever the sample said.
        let disk_is_full = async {
            while free() >= reserve {
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        };
        let work = async {
            let mut result = Err(Error::Ffmpeg("there was nothing to make".into()));
            for way in &ways {
                let op = way.clone().map_or(VideoOp::Copy, |e| VideoOp::Encode(Box::new(e)));
                let video = Map::Video { index: source.index, source: Box::new(shown(source, &op)), op };
                let job = Job {
                    input: path.clone(),
                    start: None,
                    length: None,
                    maps: std::iter::once(video).chain(maps.iter().cloned()).collect(),
                    output: Output::File { path: film.clone(), container: Container::Mp4 },
                };
                result = self.run_step(&command::args(&job), facts.duration, (0.0, 1.0)).await;
                match &result {
                    Ok(_) | Err(Error::Tool(_) | Error::TooLong(_)) => break,
                    Err(e) => tracing::info!(version = row.id, "one way to make a version failed: {e}"),
                }
            }
            result
        };
        let worked = tokio::select! {
            worked = work => worked?,
            () = disk_is_full => return Err(Error::DiskFull),
        };

        self.step(row.id, "check");
        let copied = picture == Picture::Copy;
        let made = self.check(&film, &facts, copied, audio.len()).await?;
        // The original was replaced meanwhile: this is a version of something that is gone.
        let same = self
            .locate(row.media_file_id)
            .and_then(|(path, _)| facts::file_stamp(&path).ok())
            .is_some_and(|now| now == stamp);
        if !same {
            return Ok(Outcome::Later);
        }
        for entry in std::fs::read_dir(working).map_err(io)?.flatten() {
            if entry.file_name().to_string_lossy().starts_with(".plain-") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        let made = with_what_lies_beside(made, &facts, &audio, beside);
        let film_stamp = facts::file_stamp(&film).map_err(io)?;
        let keys = {
            let film = film.clone();
            let index = tokio::task::spawn_blocking(move || keyframes::read_index(&film)).await.ok().flatten();
            keyframes::to_blob(&index.map(|i| i.times).unwrap_or_default())
        };
        let folder = format!("{FOLDER}/{}-{}", row.media_file_id, profile.id);
        let target = root.join(&folder);
        if target.exists() {
            std::fs::remove_dir_all(&target).map_err(io)?;
        }
        std::fs::rename(working, &target).map_err(io)?;
        let notes = (!notes.is_empty()).then(|| notes.join(" "));
        self.db()
            .write()
            .execute(
                "UPDATE media_version SET state = 'ready', reason = ?1, folder = ?2,
                        source_bytes = coalesce((SELECT size_bytes FROM media_file WHERE id = media_file_id), ?3), size_bytes = ?4,
                        modified_at = ?5, facts = ?6, keyframes = ?7, copied = ?8, work_seconds = ?9, seconds = ?10,
                        source_height = ?11, play_failed_at = NULL, updated_at = ?12 WHERE id = ?13",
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
                    row.id
                ],
            )
            .map_err(DbError::from)?;
        tracing::info!(
            version = row.id,
            profile = profile.name,
            copied,
            bytes = film_stamp.0,
            of = stamp.0,
            seconds = begun.elapsed().as_secs(),
            "a version was made"
        );
        Ok(Outcome::Ready)
    }

    /// Run ffmpeg for a version, standing still while somebody watches. `length`: seconds of film in it;
    /// `part`: where in the step it begins, and how much of the step it is. Returns the time it worked.
    async fn run_step(&self, args: &[String], length: f64, part: (f64, f64)) -> Result<Duration> {
        let limit = Duration::from_secs_f64((length * 30.0).clamp(3600.0, 36.0 * 3600.0));
        let mut left = limit;
        let done = Arc::new(AtomicU64::new(0));
        let worked = std::sync::Mutex::new((Instant::now(), Duration::ZERO));
        let look = || {
            let still = self.versions_wait_for().is_some();
            let mut worked = worked.lock().unwrap_or_else(|p| p.into_inner());
            let since = std::mem::replace(&mut worked.0, Instant::now()).elapsed();
            if !still {
                worked.1 += since;
            }
            if let Some(m) = self.making_now().as_mut() {
                let made = done.load(Ordering::Relaxed) as f64 / 1e6;
                m.progress = part.0 + part.1 * (made / length.max(0.1)).clamp(0.0, 1.0);
                let speed = made / worked.1.as_secs_f64().max(0.1);
                m.speed = (made > 0.0 && worked.1.as_secs() >= 2).then_some(speed);
                m.seconds_left = m.speed.map(|s| ((length - made).max(0.0) / s.max(0.001)) as i64);
            }
            still
        };
        match offline::run_ffmpeg(&self.ffmpeg(), args, &mut left, &look, &done).await {
            Ok(_) => Ok(limit.saturating_sub(left)),
            Err(Error::Timeout) => Err(Error::TooLong(limit)),
            Err(e) => Err(e),
        }
    }

    /// Make pieces of a film to learn how large and how quickly it is made, and which way works.
    async fn sample(
        &self,
        id: i64,
        path: &Path,
        facts: &MediaFacts,
        source: &Stream,
        ways: &Ways,
        working: &Path,
    ) -> Result<Option<Sampled>> {
        let pieces = ((facts.duration / PIECE / 2.0) as usize).clamp(1, PIECES);
        let length = PIECE.min(facts.duration.max(0.5));
        let mut last = Error::Ffmpeg("there was no way to make it".into());
        for (n, way) in ways.iter().enumerate() {
            let Some(mut encode) = way.clone() else { continue };
            let mut tried = Err(Error::NotFound);
            for _ in 0..2 {
                tried = self.sample_once(path, facts, source, &encode, working, pieces, length).await;
                let quality = encode.quality.unwrap_or(0);
                match &tried {
                    Ok((bits, _))
                        if bits / 1e6 > TOO_MANY_MBPS && way.as_ref().and_then(|w| w.quality) == Some(quality) =>
                    {
                        encode.quality = Some(quality + NEXT_QUALITY);
                    }
                    _ => break,
                }
            }
            match tried {
                Ok((bits, speed)) => {
                    return Ok(Some(Sampled { way: n, quality: encode.quality.unwrap_or(0), bits, speed }));
                }
                Err(e @ (Error::Tool(_) | Error::Io(_) | Error::DiskFull)) => return Err(e),
                Err(e) => {
                    tracing::info!(version = id, "a sample failed, the next way is tried: {e}");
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
            work += self.run_step(&command::args(&job), length, (n as f64 * share, share)).await?;
            let made = facts::probe(&self.ffprobe(), &out).await?;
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
    ) -> Result<(Vec<Map>, Vec<Stream>, Vec<String>)> {
        let (mut maps, mut beside, mut notes) = (Vec::new(), Vec::new(), Vec::new());
        let mut wanted = Vec::new();
        for s in facts.subtitles() {
            let format = match s.codec.as_str() {
                "subrip" | "webvtt" | "mov_text" | "text" => {
                    maps.push(Map::Subtitle { index: s.index, mov_text: true });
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
        let mut together = !all.is_empty();
        if together
            && let Err(e) = self.run_step(&command::subtitles_args(path, &all), facts.duration, (0.0, 0.0)).await
        {
            if matches!(e, Error::Tool(_)) {
                return Err(e);
            }
            together = false;
        }
        for one in wanted {
            if !together {
                let read =
                    self.run_step(&command::subtitles_args(path, &[out(&one)]), facts.duration, (0.0, 0.0)).await;
                if let Err(e) = read {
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
                Err(_) => None,
            };
            match kept {
                Some(stream) => beside.push(stream),
                None => notes.push(format!("The font {name} could not be read and is only in the original.")),
            }
        }
        Ok((maps, beside, notes))
    }

    /// Whether what was made is whole: as long as the original, every sound track in it, the right kind
    /// of HDR, and (when the picture was made anew) readable to its last picture.
    async fn check(&self, film: &Path, original: &MediaFacts, copied: bool, sounds: usize) -> Result<MediaFacts> {
        let made = facts::probe(&self.ffprobe(), film).await?;
        let wrong = |why: String| Err(Error::Ffmpeg(format!("the version is not right: {why}")));
        // A text or sound track of the original may go on a little after the picture.
        if made.duration < original.duration - (original.duration * 0.002).max(2.0) {
            return wrong(format!("{:.0} of {:.0} seconds", made.duration, original.duration));
        }
        if made.audio().count() != sounds {
            return wrong(format!("{} of {sounds} sound tracks", made.audio().count()));
        }
        let Some(video) = made.video() else { return wrong("no picture".into()) };
        let wanted = original.video().and_then(|v| v.hdr_base()).filter(|b| !matches!(*b, "sdr" | "dovi"));
        let dolby = copied && original.video().is_some_and(|v| v.hdr_base() == Some("dovi"));
        if !dolby && video.hdr_base().filter(|b| *b != "sdr") != wanted {
            return wrong(format!("its colours are {:?} and not {wanted:?}", video.hdr));
        }
        if copied {
            return Ok(made);
        }
        let hardware = self.hevc_hardware();
        let mut hardwares = vec![hardware];
        if hardware != Hardware::None {
            // A complaint of the chip may be about the chip: the processor has the last word.
            hardwares.push(Hardware::None);
        }
        let mut why = String::new();
        for hardware in hardwares {
            let args = command::read_through_args(film, hardware);
            let mut left = Duration::from_secs_f64((original.duration * 10.0).clamp(600.0, 12.0 * 3600.0));
            let done = Arc::new(AtomicU64::new(0));
            let wait = || {
                if let Some(m) = self.making_now().as_mut() {
                    m.progress = (done.load(Ordering::Relaxed) as f64 / 1e6 / made.duration.max(0.1)).min(1.0);
                }
                self.versions_wait_for().is_some()
            };
            match offline::run_ffmpeg(&self.ffmpeg(), &args, &mut left, &wait, &done).await {
                Ok(errors) if errors.trim().is_empty() => return Ok(made),
                Ok(errors) => why = errors.lines().next().unwrap_or_default().to_string(),
                Err(e @ Error::Tool(_)) => return Err(e),
                Err(e) => why = e.to_string(),
            }
        }
        wrong(why)
    }
}

/// Bits a second HEVC usually needs, as measured on films and series in 1080p, by the size of the
/// picture made; never more than the original has.
fn usual_bits(facts: &MediaFacts, height: Option<u32>, quality: u32) -> f64 {
    let at_1080 = match quality {
        0..=18 => 4.5e6,
        19..=21 => 2.7e6,
        _ => 1.6e6,
    };
    let video = facts.video();
    let (w, h) = (video.and_then(|v| v.width).unwrap_or(1920), video.and_then(|v| v.height).unwrap_or(1080));
    let scale = height.map_or(1.0, |to| f64::from(to) / f64::from(h.max(1)));
    let pixels = f64::from(w) * f64::from(h) * scale * scale / (1920.0 * 1080.0);
    at_1080 * pixels.powf(0.75)
}

/// The facts of a version: what the probe says, the names of the sound tracks (which MP4 does not keep),
/// and what lies beside it. Plain lines whose styled original is there are not listed twice.
fn with_what_lies_beside(
    mut made: MediaFacts,
    original: &MediaFacts,
    audio: &[(u32, command::AudioOp)],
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
    let texts: Vec<Stream> = original
        .subtitles()
        .filter(|s| matches!(s.codec.as_str(), "subrip" | "webvtt" | "mov_text" | "text"))
        .cloned()
        .collect();
    // In the file the texts stand in the original's order, among the plain lines of the styled ones.
    let styled = beside.iter().filter(|s| matches!(s.codec.as_str(), "ass" | "ssa")).map(|s| s.index - SIDE);
    let mut order: Vec<u32> = texts.iter().map(|s| s.index).chain(styled).collect();
    order.sort_unstable();
    let in_file: Vec<u32> = made.subtitles().map(|s| s.index).collect();
    if in_file.len() == order.len() {
        for (track, index) in in_file.iter().zip(&order) {
            let from = texts.iter().find(|s| s.index == *index);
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
        Candidate { file, info, facts, indexed: true }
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
