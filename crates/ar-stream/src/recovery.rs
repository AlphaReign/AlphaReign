//! Going on by itself when playing fails: which way comes next, what is told about it, and what a
//! device could not play. Every way is given at most once for one play, so it always comes to an end.

use std::time::{Duration, Instant};

use ar_db::DbError;
use ar_db::rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::plan::{self, Choice, Method};
use crate::versions::Device;
use crate::{Error, Previous, Result, StartRequest, Started, Streaming, facts, plays};

/// Ways to play a file, from the least work to the surest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Way {
    Direct,
    Remux,
    Transcode,
    /// H.264 made on the processor: what plays everywhere, made without the graphics hardware.
    Surest,
}

impl Way {
    fn words(self) -> &'static str {
        match self {
            Way::Direct => "as it is",
            Way::Remux => "repackaged",
            Way::Transcode => "converted",
            Way::Surest => "converted on the processor",
        }
    }
}

/// A way that was given and did not do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Given {
    pub file: i64,
    pub way: Way,
    /// The height of the picture.
    pub height: Option<u32>,
    /// It played, but the line or the server was too slow for it.
    pub stalled: bool,
}

/// How a session was played, kept a while after it, so that what failed is not tried again.
#[derive(Debug, Clone)]
pub(crate) struct Tried {
    pub user_id: i64,
    pub item_id: i64,
    pub file: i64,
    pub way: Way,
    pub height: Option<u32>,
    pub device: String,
    /// What the device said it plays (`versions::kind_of`).
    pub kind: String,
    /// What did not do before it, in the same play.
    pub failed: Vec<Given>,
    /// Its number among the ways of this play, from 1.
    pub attempt: u32,
    /// It began with the way remembered for this device.
    pub remembered: bool,
    pub at: Instant,
}

/// Where a start begins: after a failure, or with what is remembered.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Next {
    pub file: i64,
    pub at_least: Way,
    pub max_height: Option<u32>,
    pub failed: Vec<Given>,
    pub attempt: u32,
    /// Another way than before, not the same once more.
    pub changed: bool,
    pub remembered: bool,
}

/// A file the item can be played from: what the device takes of it without converting.
#[derive(Debug, Clone, Default)]
pub(crate) struct Source {
    /// An original, or minus the id of a kept version, which is never converted.
    pub file: i64,
    pub direct: bool,
    pub remux: bool,
    /// Bits a second; 0 when that is not known.
    pub bits: u64,
}

/// What a start says about the way before it.
#[derive(Debug, Clone, Serialize)]
pub struct Retry {
    /// The number of this way in the play, from 2.
    pub attempt: u32,
    /// One sentence for the person.
    pub message: String,
}

/// The next way: the files as they are first, repackaged too, a finished version, another file; then
/// converting. After a stall it is something smaller instead. `sources`: the file that was played first, then
/// its versions, then the other files. None: all were given.
pub(crate) fn next_way(tried: &Tried, failed: &str, sources: &[Source]) -> Option<Next> {
    let go = |file, at_least, max_height, failed: &Vec<Given>, attempt, changed| {
        Some(Next { file, at_least, max_height, failed: failed.clone(), attempt, changed, remembered: false })
    };
    if failed == "network" {
        // The way was fine: the same again, as small as it was.
        return go(tried.file, tried.way, tried.height, &tried.failed, tried.attempt, false);
    }
    let stalled = failed == "stalled";
    let mut given = tried.failed.clone();
    given.push(Given { file: tried.file, way: tried.way, height: tried.height, stalled });
    let attempt = tried.attempt + 1;
    let was = |file: i64, way: Way| given.iter().any(|g| g.file == file && g.way == way);
    let next = |file, way, height| go(file, way, height, &given, attempt, true);
    // The file this play began with; of a version, the original before it in the list.
    let first = given[0].file;
    let place = sources.iter().position(|s| s.file == first).map_or(sources.len(), |n| n + 1);
    let original = || sources[..place].iter().rev().chain(sources).find(|s| s.file >= 0).map_or(0, |s| s.file);
    let own = if first >= 0 { first } else { original() };
    let originals = || {
        let others = sources.iter().map(|s| s.file).filter(move |f| *f >= 0 && *f != own);
        std::iter::once(own).chain(others)
    };
    // The line was too slow for a picture of this height: nothing larger any more.
    let slow = given.iter().filter(|g| g.stalled).map(|g| (g.way, g.height)).min_by_key(|(way, height)| {
        // A file as it is has more bits than one converted at the same height.
        (height.unwrap_or(u32::MAX), *way < Way::Transcode)
    });
    let whole = |s: &&Source| (s.direct || s.remux) && !given.iter().any(|g| g.file == s.file);
    if let Some((way, height)) = slow {
        let bits = |file: i64| sources.iter().find(|s| s.file == file).map_or(0, |s| s.bits);
        let least = given.iter().filter(|g| g.stalled && g.way < Way::Transcode).map(|g| bits(g.file)).min();
        let smaller = sources
            .iter()
            .filter(whole)
            .filter(|s| way < Way::Transcode && s.bits > 0 && least.is_some_and(|b| (s.bits as f64) < b as f64 * 0.75))
            .max_by_key(|s| s.bits);
        if let Some(s) = smaller {
            return next(s.file, if s.direct { Way::Direct } else { Way::Remux }, None);
        }
        // A repackaged original first keeps its own size, also one between the usual ones, such as 800 or 576.
        let full = height.filter(|h| way < Way::Transcode && *h < 1080 && ![720, 480].contains(h));
        let mut sizes: Vec<u32> = vec![1080, 720, 480];
        sizes.extend(full);
        sizes.sort_unstable_by(|a, b| b.cmp(a));
        sizes.retain(|h| height.is_none_or(|was| *h < was || (*h == was && way < Way::Transcode)));
        // Of what broke, the converting: then the processor makes it, in the same size.
        let broke = |w: Way| given.iter().any(|g| g.file == own && g.way == w && !g.stalled);
        let how = if broke(Way::Transcode) { Way::Surest } else { Way::Transcode };
        if broke(Way::Surest) {
            return None;
        }
        let new = |h: &u32| !given.iter().any(|g| g.file == own && g.way >= how && g.height == Some(*h));
        return sizes.into_iter().find(new).and_then(|h| next(own, how, Some(h)));
    }
    // The own file repackaged, then every other one in the order given.
    let own_remux = sources.iter().find(|s| s.file == own && s.remux && !was(own, Way::Remux));
    if let Some(s) = own_remux.filter(|_| tried.file >= 0 || was(own, Way::Direct)) {
        return next(s.file, Way::Remux, None);
    }
    // Another player of the same device may take the very file that was repackaged for the one that failed.
    if let Some(s) = sources.iter().find(|s| s.file == own && s.direct && !was(own, Way::Direct)) {
        return next(s.file, Way::Direct, None);
    }
    if let Some(s) = sources.iter().find(whole) {
        return next(s.file, if s.direct { Way::Direct } else { Way::Remux }, None);
    }
    if let Some(s) = sources.iter().find(|s| s.file >= 0 && s.remux && !was(s.file, Way::Remux)) {
        return next(s.file, Way::Remux, None);
    }
    [Way::Transcode, Way::Surest].into_iter().find_map(|way| {
        let file = originals().find(|f| !given.iter().any(|g| g.file == *f && g.way >= way))?;
        next(file, way, None)
    })
}

/// "film" or "episode", and what an item is made of besides.
fn ending(kind: &str, stalled: bool, ways: u32) -> String {
    let ways = if ways == 1 { "1 way".to_string() } else { format!("{ways} ways") };
    if stalled {
        format!("The connection is too slow for this {kind}, also with a small picture. The server tried {ways}.")
    } else {
        format!("This {kind} does not play on this device. The server tried {ways}.")
    }
}

/// What the person is told: what did not play, and what is played now.
fn told(before: &Tried, failed: &str, now: (i64, Way), height: Option<u32>) -> String {
    let (file, way) = now;
    if failed == "stalled" {
        return if way < Way::Transcode {
            "It kept stopping, so a smaller file is played.".into()
        } else if before.way < Way::Transcode && height.is_some() && height == before.height {
            "It kept stopping, so the server converts it.".into()
        } else {
            "It kept stopping, so the picture is smaller now.".into()
        };
    }
    let what = match (before.file < 0, before.way) {
        (true, _) => "The finished version did not play",
        (_, Way::Direct) => "The file did not play as it is",
        (_, Way::Remux) => "The repackaged file did not play",
        (_, Way::Transcode | Way::Surest) => "The converted picture did not play",
    };
    let now = match way {
        _ if file < 0 => "a finished version is played",
        Way::Direct | Way::Remux if file != before.file => {
            if before.file < 0 {
                "the original is played"
            } else {
                "another file is played"
            }
        }
        Way::Direct => "it is played as it is",
        Way::Remux => "the server repackages it",
        Way::Transcode => "the server converts it",
        Way::Surest => "the server makes a simpler one",
    };
    format!("{what}, so {now}.")
}

/// A way that failed or played, as it is kept.
type Kept = (i64, Way);

/// It counts as played after so long.
const PLAYED: Duration = Duration::from_secs(60);

impl Streaming {
    /// The session that failed, when it was this person's and this item's; the session itself is ended, so
    /// its room is free. None when it is not known, as after a new start of the server.
    fn tried_before(&self, user_id: i64, request: &StartRequest, previous: &Previous) -> Result<Option<Tried>> {
        let item_id = request.item_id;
        let tried = self.inner.tried.lock().unwrap_or_else(|p| p.into_inner()).get(&previous.session_id).cloned();
        let Some(tried) = tried.filter(|t| t.user_id == user_id && t.item_id == item_id) else { return Ok(None) };
        self.end_because(&previous.session_id, plays::Stop::Failed);
        if matches!(previous.failed.as_str(), "stalled" | "network") {
            return Ok(Some(tried));
        }
        // The one that failed is the one it was sent to: a client may ask for less now.
        let mut on = Device::new(user_id, &request.viewer, &request.profile);
        on.kind.clone_from(&tried.kind);
        if tried.file < 0 {
            self.version_failed_to_play(-tried.file, &on, &request.viewer.device)?;
        }
        if tried.remembered {
            // What played once does not any more.
            self.forget_way(&on.key, self.original_of(tried.file).unwrap_or(tried.file))?;
        }
        Ok(Some(tried))
    }

    /// Start watching. `limit` is the most bits per second this person may get now (0: none). After a
    /// failure the next way is taken; one that cannot even begin counts as failed too.
    pub async fn start(&self, user_id: i64, request: StartRequest, limit: u64) -> Result<Started> {
        let (item, device) = (request.item_id, request.viewer.device.clone());
        let app = request.viewer.app_version.clone();
        let not_started = |e: &Error| {
            if !matches!(e, Error::Disabled) {
                self.log_failure(user_id, item, &device, &app, None, &format!("could not start: {e}"));
            }
        };
        if !self.inner.settings.get_bool("streaming.enabled") {
            return Err(Error::Disabled);
        }
        let before = match &request.previous {
            Some(previous) => self.tried_before(user_id, &request, previous)?.map(|t| (t, previous.clone())),
            None => None,
        };
        let Some((mut tried, previous)) = before else {
            let started = self.start_once(user_id, &request, limit, None).await;
            // Subtitles somebody chose once are no reason to refuse the film now.
            let started = match started {
                Err(Error::Busy | Error::NotPlayable(_)) if request.remembered && request.subtitle_track.is_none() => {
                    let plain = StartRequest { without_burning: true, ..request.clone() };
                    self.start_once(user_id, &plain, limit, None).await
                }
                other => other,
            };
            return started.inspect_err(not_started);
        };
        let mut failed = match previous.failed.as_str() {
            known @ ("stalled" | "network" | "decode") => known.to_string(),
            _ => "open".into(),
        };
        let detail: String = previous.detail.as_deref().unwrap_or("no details").chars().take(300).collect();
        let first = tried.clone();
        let begun_with = tried.failed.first().map_or(tried.file, |g| g.file);
        let picture = self.picture_words(&tried).map(|p| format!(", {p},")).unwrap_or_default();
        let mut line = format!("{failed}: {}{picture} did not play ({detail})", self.way_words(&tried));
        let log = |line: &str| {
            self.log_failure(user_id, item, &device, &app, Some(&previous.session_id), line);
        };
        loop {
            let sources = self.sources(user_id, &request, begun_with, limit).await?;
            let Some(next) = next_way(&tried, &failed, &sources) else {
                log(&format!("{line}; nothing is left after {} ways", tried.attempt));
                let kind = self.item_word(item);
                return Err(Error::NoWayLeft(ending(kind, failed == "stalled", tried.attempt)));
            };
            let way = Tried {
                file: next.file,
                way: next.at_least,
                height: next.max_height,
                failed: next.failed.clone(),
                attempt: next.attempt,
                remembered: false,
                ..tried.clone()
            };
            match self.start_once(user_id, &request, limit, Some(next)).await {
                Ok(mut started) => {
                    let now = self.inner.tried.lock().unwrap_or_else(|p| p.into_inner());
                    let now = now.get(&started.session_id).cloned().unwrap_or(way);
                    log(&format!("{line}; taken instead: {}", self.way_words(&now)));
                    if now.attempt > 1 {
                        let message = if failed == "network" {
                            "The connection was gone for a moment.".into()
                        } else {
                            told(&first, &previous.failed, (now.file, now.way), now.height)
                        };
                        started.retry = Some(Retry { attempt: now.attempt, message });
                    }
                    return Ok(started);
                }
                // This way cannot even begin: the next one.
                Err(e @ (Error::Unreadable(_) | Error::NotFound | Error::Ffmpeg(_) | Error::Io(_)))
                    if way.failed != tried.failed || failed == "network" =>
                {
                    line = format!("{line}; {} could not start ({e})", self.way_words(&way));
                    (tried, failed) = (way, "open".into());
                }
                Err(e) => {
                    log(&format!("{line}; {} could not start ({e})", self.way_words(&way)));
                    return Err(e);
                }
            }
        }
    }

    /// What was sent of a repackaged original, for the log: "hevc Main 10 1920x1080, level 186 sent as 150".
    fn picture_words(&self, tried: &Tried) -> Option<String> {
        if tried.file < 0 || tried.way != Way::Remux {
            return None;
        }
        let facts = facts::load(self.db(), tried.file).ok()??.facts?;
        let v = facts.video()?;
        let mut out = v.codec.clone();
        if let Some(profile) = &v.profile {
            out.push_str(&format!(" {profile}"));
        }
        if let (Some(w), Some(h)) = (v.width, v.height) {
            out.push_str(&format!(" {w}x{h}"));
        }
        if let Some(named) = v.level {
            out.push_str(&format!(", level {named}"));
        }
        if let Some(sent) = crate::level::lower(v) {
            out.push_str(&format!(" sent as {sent}"));
        }
        Some(out)
    }

    /// "file 12 converted, 720p" or "version 7 as it is".
    fn way_words(&self, tried: &Tried) -> String {
        let (what, id) = if tried.file < 0 { ("version", -tried.file) } else { ("file", tried.file) };
        let size = tried.height.filter(|_| tried.way >= Way::Transcode).map(|h| format!(", {h}p")).unwrap_or_default();
        format!("{what} {id} {}{size}", tried.way.words())
    }

    fn item_word(&self, item_id: i64) -> &'static str {
        let kind: Option<String> = self.db().read().ok().and_then(|conn| {
            conn.query_row("SELECT kind FROM item WHERE id = ?1", [item_id], |r| r.get(0)).optional().ok().flatten()
        });
        if kind.as_deref() == Some("episode") { "episode" } else { "film" }
    }

    /// The files the item can be played from now, and what this device takes of each without converting:
    /// the one of `file`, its versions, then the others with theirs.
    async fn sources(&self, user_id: i64, request: &StartRequest, file: i64, limit: u64) -> Result<Vec<Source>> {
        let own = self.original_of(file);
        let mut files: Vec<i64> = {
            let conn = self.db().read()?;
            let mut list = conn
                .prepare("SELECT id FROM media_file WHERE item_id = ?1 AND deleted_at IS NULL ORDER BY added_at DESC")
                .map_err(DbError::from)?;
            let rows = list.query_map([request.item_id], |r| r.get(0)).map_err(DbError::from)?;
            rows.collect::<std::result::Result<_, _>>().map_err(DbError::from)?
        };
        files.sort_by_key(|f| Some(*f) != own);
        let device = Device::new(user_id, &request.viewer, &request.profile);
        let numbered = self.numbered_by(user_id, request);
        let mut out = Vec::new();
        for original in files {
            // One that cannot be read now is left out.
            let Ok(all) = self.all_versions(original, Some(&device)).await else { continue };
            for c in all {
                let (audio, subtitle) = self.tracks_in(numbered, c.file, &c.facts, request);
                let choice = Choice {
                    audio,
                    subtitle,
                    max_height: crate::quality_height(request.quality.as_deref()),
                    max_bitrate: limit,
                    ..Default::default()
                };
                let first = plan::decide(&c.facts, &request.profile, &choice);
                if c.file < 0 && (c.left_out || Self::loses_subtitle(request, subtitle, &first)) {
                    continue;
                }
                let second = plan::decide(&c.facts, &request.profile, &Choice { no_direct: true, ..choice });
                out.push(Source {
                    file: c.file,
                    direct: first.method == Method::Direct,
                    remux: second.method == Method::Remux && c.indexed,
                    bits: c.facts.bit_rate.unwrap_or(0),
                });
            }
        }
        Ok(out)
    }

    // ----- what a device could not play --------------------------------------------------------

    /// The way that played on this device when others failed, while the file, the app and the server are the
    /// ones they were.
    pub(crate) fn remembered_way(&self, device: &Device, app: &str, original: i64) -> Result<Option<Next>> {
        let row: Option<(String, i64, String, String, String, i64, i64)> = {
            let conn = self.db().read()?;
            conn.query_row(
                "SELECT failed, file, way, app_version, server_version, size_bytes, modified_at
                   FROM way_that_played WHERE device_key = ?1 AND media_file_id = ?2",
                params![device.key, original],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
            )
            .optional()
            .map_err(DbError::from)?
        };
        let Some((failed, file, way, by_app, by_server, bytes, modified)) = row else { return Ok(None) };
        let stamp = self.locate(original).and_then(|(path, _)| facts::file_stamp(&path).ok());
        if by_app != app || by_server != env!("CARGO_PKG_VERSION") || stamp != Some((bytes, modified)) {
            self.forget_way(&device.key, original)?;
            return Ok(None);
        }
        let read = (serde_json::from_str::<Vec<Kept>>(&failed), serde_json::from_value(serde_json::json!(way)));
        let (Ok(failed), Ok(at_least)) = read else { return Ok(None) };
        let given = |(file, way)| Given { file, way, height: None, stalled: false };
        Ok(Some(Next {
            file,
            at_least,
            max_height: None,
            failed: failed.into_iter().map(given).collect(),
            attempt: 1,
            changed: false,
            remembered: true,
        }))
    }

    fn forget_way(&self, device_key: &str, original: i64) -> Result<()> {
        let sql = "DELETE FROM way_that_played WHERE device_key = ?1 AND media_file_id = ?2";
        self.db().write().execute(sql, params![device_key, original]).map_err(DbError::from)?;
        Ok(())
    }

    /// Called with every report: once a session has played for a minute, it is known what plays here. What
    /// failed before it is remembered; when nothing did, what was remembered is forgotten.
    #[doc(hidden)]
    pub fn it_plays(&self, session: &crate::session::Session, played: Duration) -> Result<()> {
        if played < PLAYED || session.settled.swap(true, std::sync::atomic::Ordering::Relaxed) {
            return Ok(());
        }
        let tried = self.inner.tried.lock().unwrap_or_else(|p| p.into_inner()).get(&session.id).cloned();
        let Some(tried) = tried else { return Ok(()) };
        let key = Device::key_of(tried.user_id, &session.viewer);
        let mut failed: Vec<Kept> = Vec::new();
        for g in tried.failed.iter().filter(|g| !g.stalled) {
            if !failed.contains(&(g.file, g.way)) {
                failed.push((g.file, g.way));
            }
        }
        let first = tried.failed.first().map_or(tried.file, |g| g.file);
        let original = self.original_of(first).unwrap_or(first);
        if failed.is_empty() {
            return if tried.failed.is_empty() { self.forget_way(&key, original) } else { Ok(()) };
        }
        let Some(stamp) = self.locate(original).and_then(|(path, _)| facts::file_stamp(&path).ok()) else {
            return Ok(());
        };
        self.db()
            .write()
            .execute(
                "INSERT OR REPLACE INTO way_that_played (device_key, media_file_id, app_version, server_version,
                        size_bytes, modified_at, failed, file, way, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    key,
                    original,
                    session.viewer.app_version,
                    env!("CARGO_PKG_VERSION"),
                    stamp.0,
                    stamp.1,
                    serde_json::to_string(&failed).unwrap_or_default(),
                    tried.file,
                    serde_json::to_value(tried.way).ok().and_then(|w| w.as_str().map(str::to_string)),
                    facts::now()
                ],
            )
            .map_err(DbError::from)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Way::*;

    fn tried(file: i64, way: Way, height: Option<u32>) -> Tried {
        Tried {
            user_id: 1,
            item_id: 1,
            file,
            way,
            height,
            device: String::new(),
            kind: String::new(),
            failed: Vec::new(),
            attempt: 1,
            remembered: false,
            at: Instant::now(),
        }
    }

    fn source(file: i64, bits: u64) -> Source {
        Source { file, direct: true, remux: true, bits }
    }

    /// Everything that is given one after another when each way fails like this.
    fn all(mut t: Tried, fails: impl Fn(&Tried) -> &'static str, sources: &[Source]) -> Vec<(i64, Way, Option<u32>)> {
        let mut seen = vec![(t.file, t.way, t.height)];
        while let Some(n) = next_way(&t, fails(&t), sources) {
            t = Tried {
                file: n.file,
                way: n.at_least,
                height: n.max_height,
                failed: n.failed,
                attempt: n.attempt,
                ..t
            };
            assert!(!seen.contains(&(t.file, t.way, t.height)), "twice: {t:?} after {seen:?}");
            assert_eq!(t.attempt as usize, seen.len() + 1);
            seen.push((t.file, t.way, t.height));
            assert!(seen.len() < 30);
        }
        seen
    }

    #[test]
    fn every_way_comes_once_the_cheap_ones_first_and_then_there_is_an_end() {
        let sources = [source(10, 9), source(-7, 3), source(11, 5)];
        let seen: Vec<_> = all(tried(10, Direct, None), |_| "decode", &sources).iter().map(|s| (s.0, s.1)).collect();
        let wanted = [(10, Direct), (10, Remux), (-7, Direct), (11, Direct), (11, Remux)];
        let converted = [(10, Transcode), (11, Transcode), (10, Surest), (11, Surest)];
        assert_eq!(seen, [&wanted[..], &converted].concat());
        // Begun with a finished version: its original comes next.
        let seen: Vec<_> = all(tried(-7, Direct, None), |_| "open", &sources).iter().map(|s| (s.0, s.1)).collect();
        assert_eq!(&seen[..4], &[(-7, Direct), (10, Direct), (10, Remux), (11, Direct)]);
        assert_eq!(seen.len(), 9);
        // A device that takes nothing as it is, and a server without another file.
        let none = [Source { file: 10, ..Default::default() }];
        let seen = all(tried(10, Transcode, Some(1080)), |_| "decode", &none);
        assert_eq!(seen, [(10, Transcode, Some(1080)), (10, Surest, None)]);
    }

    #[test]
    fn a_second_player_gets_the_file_as_it_is_after_the_first_failed_with_it_repackaged() {
        let sources = [source(10, 9), source(11, 5)];
        let seen: Vec<_> = all(tried(10, Remux, None), |_| "decode", &sources).iter().map(|s| (s.0, s.1)).collect();
        assert_eq!(&seen[..4], &[(10, Remux), (10, Direct), (11, Direct), (11, Remux)]);
        // One player only: its profile did not take the file as it is, and nothing changes.
        let one = [Source { file: 10, remux: true, ..Default::default() }];
        let seen: Vec<_> = all(tried(10, Remux, None), |_| "decode", &one).iter().map(|s| (s.0, s.1)).collect();
        assert_eq!(seen, [(10, Remux), (10, Transcode), (10, Surest)]);
        let words = told(&tried(10, Remux, None), "decode", (10, Direct), None);
        assert_eq!(words, "The repackaged file did not play, so it is played as it is.");
    }

    #[test]
    fn a_stall_gives_something_smaller_each_size_once() {
        let small = [source(10, 40_000_000), source(-7, 6_000_000), source(11, 39_000_000)];
        let seen = all(tried(10, Direct, Some(2160)), |_| "stalled", &small);
        let sizes = [1080, 720, 480].map(|h| (10, Transcode, Some(h)));
        assert_eq!(seen, [&[(10, Direct, Some(2160)), (-7, Direct, None)], &sizes[..]].concat());
        // Converted already: smaller, and never what is larger.
        let seen = all(tried(10, Transcode, Some(720)), |_| "stalled", &small);
        assert_eq!(seen, [(10, Transcode, Some(720)), (10, Transcode, Some(480))]);
        // As large as the smallest size: with fewer bits, once.
        let seen = all(tried(10, Direct, Some(480)), |_| "stalled", &[source(10, 0)]);
        assert_eq!(seen, [(10, Direct, Some(480)), (10, Transcode, Some(480))]);
        // A repackaged original of any size up to 1080p is converted in its own size first.
        for own in [1080, 800, 720, 576, 480, 360] {
            let repackaged = [Source { file: 10, remux: true, ..Default::default() }];
            let seen = all(tried(10, Remux, Some(own)), |_| "stalled", &repackaged);
            assert_eq!(seen[1], (10, Transcode, Some(own)));
            assert!(seen[2..].iter().all(|s| s.2 < Some(own)), "{seen:?}");
            // When it does not play at all, no size is asked for.
            for how in ["open", "decode"] {
                let seen = all(tried(10, Remux, Some(own)), |_| how, &repackaged);
                assert_eq!(seen[1], (10, Transcode, None));
            }
        }
    }

    #[test]
    fn stalls_and_failures_together_come_to_an_end_too() {
        let sources = [source(10, 40_000_000), source(-7, 6_000_000), source(11, 5_000_000)];
        for pattern in 0..64_u32 {
            let fails = |t: &Tried| if pattern >> (t.attempt % 6) & 1 == 1 { "stalled" } else { "decode" };
            for first in
                [tried(10, Direct, Some(2160)), tried(-7, Direct, Some(1080)), tried(10, Transcode, Some(1080))]
            {
                let seen = all(first, fails, &sources);
                assert!((2..=12).contains(&seen.len()), "{pattern}: {seen:?}");
            }
        }
        // The smaller picture could not be shown: the processor makes one no larger.
        let mut t = tried(10, Transcode, Some(720));
        t.failed = vec![Given { file: 10, way: Direct, height: Some(1080), stalled: true }];
        let n = next_way(&t, "decode", &[source(10, 0)]).unwrap();
        assert_eq!((n.at_least, n.max_height), (Surest, Some(1080)));
    }

    #[test]
    fn a_lost_line_changes_nothing() {
        let n = next_way(&tried(10, Transcode, Some(720)), "network", &[source(10, 1)]).unwrap();
        assert_eq!((n.at_least, n.max_height, n.changed, n.attempt), (Transcode, Some(720), false, 1));
    }

    #[test]
    fn the_person_gets_one_plain_sentence() {
        assert_eq!(ending("film", false, 4), "This film does not play on this device. The server tried 4 ways.");
        assert!(ending("episode", true, 1).ends_with("The server tried 1 way."));
        let said = |before, failed, now| told(&before, failed, now, None);
        let direct = || tried(10, Direct, None);
        assert_eq!(
            said(direct(), "decode", (10, Transcode)),
            "The file did not play as it is, so the server converts it."
        );
        assert_eq!(
            said(direct(), "open", (-7, Direct)),
            "The file did not play as it is, so a finished version is played."
        );
        assert_eq!(
            said(tried(-7, Direct, None), "open", (10, Direct)),
            "The finished version did not play, so the original is played."
        );
        assert_eq!(said(direct(), "stalled", (10, Transcode)), "It kept stopping, so the picture is smaller now.");
        let words = told(&tried(10, Remux, Some(1080)), "stalled", (10, Transcode), Some(1080));
        assert_eq!(words, "It kept stopping, so the server converts it.");
    }
}
