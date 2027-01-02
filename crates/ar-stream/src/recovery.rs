//! Going on by itself when playing fails: which way comes next, what is told about it, and what a
//! device could not play. Every way is given once, and after a stall a few times, so it always comes to an end.

use std::time::{Duration, Instant};

use ar_db::DbError;
use ar_db::rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::line::{LINE_MARGIN, Limit};
use crate::plan::{self, Choice, Method};
use crate::session::Session;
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
    /// It played, but stopped again and again.
    pub stalled: bool,
    /// Much was played since, or it is given anew: it may come again.
    pub past: bool,
}

/// Why a start does not begin at the top.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Why {
    /// It did not play.
    Failed,
    /// It stopped again and again, and this was the limit.
    Stalled(Limit),
    /// It went well for a while, and a larger picture fits again.
    Larger,
}

/// What a person chose by hand for a play: the quality and the version.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Picked {
    quality: Option<String>,
    version: Option<i64>,
}

impl Picked {
    /// None for Auto.
    fn of(request: &StartRequest) -> Option<Picked> {
        let quality = request.quality.clone().filter(|q| !q.is_empty() && q != "auto");
        (quality.is_some() || request.version_id.is_some()).then_some(Picked { quality, version: request.version_id })
    }

    /// For the person, as the beginning of a sentence.
    fn name(&self) -> String {
        match (self.version, self.quality.as_deref()) {
            (None | Some(0), Some("original")) | (Some(0), _) => "The original".into(),
            (Some(_), _) => "The chosen version".into(),
            (None, quality) => match crate::quality_height(quality) {
                Some(height) => format!("{height}p"),
                None => "The chosen quality".into(),
            },
        }
    }
}

/// Who decides the quality in this step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Chooser {
    Auto,
    Person,
    /// What the person chose stalled too often: the server takes over with this step.
    AutoFromNow,
}

/// How often a play went back to a larger picture, and what came of it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Ups {
    /// The larger picture is playing since the last step up.
    pub on_trial: bool,
    /// It stalled soon after a step up, so many times.
    pub fell: u32,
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
    pub ups: Ups,
    /// What was chosen by hand and stalled so often that the server chooses for the rest of this play.
    pub given_up: Option<Picked>,
    pub at: Instant,
}

impl Tried {
    /// How often this very way stalled before in this play, not counting what is long ago.
    fn times_stalled(&self) -> usize {
        let same = |g: &&Given| g.stalled && !g.past && (g.file, g.way, g.height) == (self.file, self.way, self.height);
        self.failed.iter().filter(same).count()
    }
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
    /// None: the same once more after the line was gone, or what is remembered.
    pub why: Option<Why>,
    pub ups: Ups,
    pub given_up: Option<Picked>,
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
    /// The height of its picture; 0 when that is not known.
    pub height: u32,
}

/// What a start says about the way before it.
#[derive(Debug, Clone, Serialize)]
pub struct Retry {
    /// The number of this way in the play, from 2.
    pub attempt: u32,
    /// One sentence for the person.
    pub message: String,
}

/// So often a way the person chose by hand is given in all when it stalls. Then the server chooses.
const BY_HAND: usize = 3;

/// The next way: the files as they are first, repackaged too, a finished version, another file; then
/// converting. After a stall see `after_stall`. `sources`: the file that was played first, then its versions,
/// then the other files. None: all were given.
pub(crate) fn next_way(
    tried: &Tried,
    failed: &str,
    limit: Limit,
    chooser: Chooser,
    sources: &[Source],
) -> Option<Next> {
    if failed == "network" {
        // The way was fine: the same again, as small as it was.
        return Some(Next {
            file: tried.file,
            at_least: tried.way,
            max_height: tried.height,
            failed: tried.failed.clone(),
            attempt: tried.attempt,
            changed: false,
            remembered: false,
            why: None,
            ups: tried.ups,
            given_up: tried.given_up.clone(),
        });
    }
    let stalled = failed == "stalled";
    let mut given = tried.failed.clone();
    given.push(Given { file: tried.file, way: tried.way, height: tried.height, stalled, past: false });
    let next = |file, at_least, max_height| {
        Some(Next {
            file,
            at_least,
            max_height,
            failed: given.clone(),
            attempt: tried.attempt + 1,
            changed: true,
            remembered: false,
            why: Some(if stalled { Why::Stalled(limit) } else { Why::Failed }),
            ups: tried.ups,
            given_up: tried.given_up.clone(),
        })
    };
    let was = |file: i64, way: Way| given.iter().any(|g| g.file == file && g.way == way);
    // The file this play began with; of a version, the original before it in the list.
    let first = given[0].file;
    let place = sources.iter().position(|s| s.file == first).map_or(sources.len(), |n| n + 1);
    let original = || sources[..place].iter().rev().chain(sources).find(|s| s.file >= 0).map_or(0, |s| s.file);
    let own = if first >= 0 { first } else { original() };
    let originals = || {
        let others = sources.iter().map(|s| s.file).filter(move |f| *f >= 0 && *f != own);
        std::iter::once(own).chain(others)
    };
    let whole = |s: &&Source| (s.direct || s.remux) && !given.iter().any(|g| g.file == s.file);
    if stalled {
        let (file, way, height) = after_stall(tried, limit, chooser, sources, &given, own)?;
        return next(file, way, height).map(|n| {
            let changed = (file, way, height) != (tried.file, tried.way, tried.height);
            Next { changed, ..n }
        });
    }
    // It stalled before, and the smaller picture did not play: nothing larger than what stalled, and the
    // processor makes it.
    if let Some(height) = given.iter().filter(|g| g.stalled && !g.past).map(|g| g.height.unwrap_or(u32::MAX)).min() {
        let broke = |w: Way| given.iter().any(|g| g.file == own && g.way >= w && !g.stalled);
        let how = if broke(Way::Transcode) { Way::Surest } else { Way::Transcode };
        if broke(Way::Surest) {
            return None;
        }
        let most = tried.height.filter(|_| tried.way >= Way::Transcode).map_or(height, |h| h.min(height));
        let new = |h: &u32| !given.iter().any(|g| !g.past && g.file == own && g.way >= how && g.height == Some(*h));
        let size = [most, 1080, 720, 480].into_iter().filter(|h| *h <= most && new(h)).max()?;
        return next(own, how, Some(size).filter(|h| *h < u32::MAX));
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

/// What comes after a stall: file, way and height.
///
/// - The line or the server's conversion was the limit: the best picture that fits it.
/// - Else once more the same; then the file converted in its full size, when it was not converted; and only
///   when that stalls as well, smaller.
/// - Chosen by hand: the same, a few times. Then the same rules, and the size that was chosen is no limit any more:
///   the whole file first when the line has room, else as after any other stall.
fn after_stall(
    tried: &Tried,
    limit: Limit,
    chooser: Chooser,
    sources: &[Source],
    given: &[Given],
    own: i64,
) -> Option<(i64, Way, Option<u32>)> {
    let same = (tried.file, tried.way, tried.height);
    let now = || given.iter().filter(|g| !g.past);
    let times = now().filter(|g| g.stalled && (g.file, g.way, g.height) == same).count();
    if chooser == Chooser::Person || (chooser == Chooser::Auto && !limit.wants_smaller() && times < 2) {
        return Some(same);
    }
    let source = |file: i64| sources.iter().find(|s| s.file == file);
    // Of what broke, the converting: then the processor makes it.
    let broke = |w: Way| given.iter().any(|g| g.file == own && g.way == w && !g.stalled);
    let how = if broke(Way::Transcode) { Way::Surest } else { Way::Transcode };
    let can_convert = !broke(Way::Surest);
    let converted = tried.way >= Way::Transcode;
    // More bits than what stalled only when something says that the line carries them.
    let whole = || {
        let whole = source(own).filter(|s| s.direct || s.remux);
        if let Some(s) = whole.filter(|_| !now().any(|g| g.file == own && g.way < how)) {
            return Some((own, if s.direct { Way::Direct } else { Way::Remux }, None));
        }
        let more = source(own).is_some_and(|s| tried.height.is_some_and(|h| h < s.height));
        (converted && more && can_convert).then_some((own, how, None))
    };
    if chooser == Chooser::AutoFromNow
        && limit == Limit::Player
        && let Some(way) = whole()
    {
        return Some(way);
    }
    let full = tried.height.unwrap_or(0);
    let was_converted =
        now().any(|g| g.file == own && g.way >= Way::Transcode && g.stalled && g.height.is_none_or(|h| h >= full));
    if !limit.wants_smaller() && !converted && !was_converted && can_convert {
        // No height: then the server may still make it smaller when it has no room for it.
        return Some((own, how, None));
    }
    let height = tried.height.unwrap_or(u32::MAX);
    let bits = match tried.height {
        Some(h) if converted => plan::bitrate_for(h),
        _ => source(tried.file).map(|s| s.bits).filter(|b| *b > 0).unwrap_or(u64::MAX),
    };
    let fits = |bits: u64| match limit {
        Limit::Line { carried, .. } => bits as f64 * LINE_MARGIN <= carried as f64,
        _ => true,
    };
    // Picture height, whether it is there already, bits, and the way itself.
    type Candidate = (u32, bool, u64, (i64, Way, Option<u32>));
    let mut all: Vec<Candidate> = Vec::new();
    let finished = sources.iter().filter(|s| (s.direct || s.remux) && !now().any(|g| g.file == s.file));
    for s in finished.filter(|s| s.bits > 0 && (s.bits as f64) < bits as f64 * 0.75) {
        // Without a known height it counts as no larger than what stalled.
        let tall = if s.height == 0 { height.min(1080) } else { s.height };
        all.push((tall, true, s.bits, (s.file, if s.direct { Way::Direct } else { Way::Remux }, None)));
    }
    if can_convert {
        // A file keeps its own size first, also one between the usual ones, such as 800 or 576.
        let mut sizes = vec![1080, 720, 480];
        if matches!(limit, Limit::Line { .. }) {
            sizes.extend([2160, 1440]);
        }
        sizes.extend(tried.height.filter(|h| !converted && !sizes.contains(h) && *h < 1080));
        sizes.retain(|h| *h < height || (*h == height && !converted));
        sizes.retain(|h| !now().any(|g| g.file == own && g.way >= how && g.height == Some(*h)));
        for h in sizes {
            all.push((h, false, plan::bitrate_for(h), (own, how, Some(h))));
        }
    }
    let best = all.iter().filter(|w| fits(w.2)).max_by_key(|w| (w.0, w.1, w.2));
    let smaller = best.or_else(|| all.iter().min_by_key(|w| (w.2, w.0))).map(|w| w.3);
    // The smallest size was chosen by hand: what Auto would begin with is still left.
    let last = || if chooser == Chooser::AutoFromNow && !matches!(limit, Limit::Line { .. }) { whole() } else { None };
    smaller.or_else(last)
}

/// The way back up: what stalled before, or a size between, when the line has room for it. The largest that
/// fits. `bits_of`: bits a second of a file as it is; `can_make`: whether the server converts that fast enough.
pub(crate) fn larger_way(
    tried: &Tried,
    room: u64,
    bits_of: impl Fn(i64) -> u64,
    can_make: impl Fn(u32) -> bool,
) -> Option<Next> {
    let fits = |bits: u64| bits > 0 && bits as f64 * UP_ROOM <= room as f64;
    // What has more picture: larger, or as large and not converted.
    let rank = |way: Way, height: Option<u32>| (height.unwrap_or(u32::MAX), way < Way::Transcode);
    let now = if tried.file < 0 { (tried.height.unwrap_or(0), false) } else { rank(tried.way, tried.height) };
    let stalled = || tried.failed.iter().filter(|g| g.stalled && rank(g.way, g.height) > now);
    let top = stalled().max_by_key(|g| rank(g.way, g.height))?;
    let as_it_was = stalled()
        .filter(|g| g.way < Way::Transcode && fits(bits_of(g.file)))
        .max_by_key(|g| rank(g.way, g.height))
        .map(|g| (g.file, g.way, None));
    let own = tried.failed.iter().map(|g| g.file).chain([tried.file]).find(|f| *f >= 0);
    let how = tried.way.max(Way::Transcode);
    let most = top.height.unwrap_or(1080);
    let made = || {
        let size = [2160, 1440, 1080, 720].into_iter().chain([most]).filter(|h| *h <= most && *h > now.0);
        let size = size.filter(|h| fits(plan::bitrate_for(*h)) && can_make(*h)).max()?;
        Some((own?, how, Some(size)))
    };
    let (file, at_least, max_height) = as_it_was.or_else(made)?;
    Some(Next {
        file,
        at_least,
        max_height,
        failed: tried.failed.iter().map(|g| Given { past: g.past || g.stalled, ..*g }).collect(),
        attempt: tried.attempt + 1,
        changed: true,
        remembered: false,
        why: Some(Why::Larger),
        ups: Ups { on_trial: true, ..tried.ups },
        given_up: tried.given_up.clone(),
    })
}

/// A larger picture needs this many times its bits on the line: more than a smaller one needs to stay.
const UP_ROOM: f64 = 1.5;
/// So long must it play without a stop before the picture becomes larger.
const GOOD: Duration = Duration::from_secs(5 * 60);
/// The same after a larger picture stalled; and a larger one that played so long has held.
const GOOD_AGAIN: Duration = Duration::from_secs(15 * 60);
/// It stalled so often soon after a step up: no more in this play.
const FALLS: u32 = 2;
/// A larger picture is converted only when that is expected to be so much faster than watching.
const SPEED_FOR_LARGER: f64 = 1.3;

impl Ups {
    /// How long it must have played well, or None when it stays as it is.
    fn wait(self) -> Option<Duration> {
        match self.fell {
            0 => Some(GOOD),
            n if n < FALLS => Some(GOOD_AGAIN),
            _ => None,
        }
    }

    /// A stall after `played` of playing.
    fn stalled(self, played: Duration) -> Ups {
        match self.on_trial {
            true if played < GOOD_AGAIN => Ups { on_trial: false, fell: self.fell + 1 },
            true => Ups::default(),
            false => self,
        }
    }
}

/// "movie" or "episode", and what an item is made of besides. `limit`: after a stall.
fn ending(kind: &str, limit: Option<Limit>, ways: u32) -> String {
    let ways = if ways == 1 { "1 way".to_string() } else { format!("{ways} ways") };
    match limit {
        None => format!("This {kind} does not play on this device. The server tried {ways}."),
        Some(Limit::Line { .. }) => {
            format!("The connection is too slow for this {kind}, also with a small picture. The server tried {ways}.")
        }
        Some(_) => format!("This {kind} keeps stopping, also with a small picture. The server tried {ways}."),
    }
}

/// What the person is told: what did not play, and what is played now.
fn told(before: &Tried, why: Why, now: (i64, Way), height: Option<u32>) -> String {
    let (file, way) = now;
    if why == Why::Larger {
        return "The picture is larger again.".into();
    }
    if let Why::Stalled(limit) = why {
        let same_size = height.is_some() && height == before.height;
        if file == before.file && way == before.way && (same_size || way < Way::Transcode) {
            return "It kept stopping, so it starts again from here.".into();
        }
        let what = match limit {
            Limit::Line { .. } => "The connection is too slow for this picture",
            Limit::Converting => "The server is too slow for this picture",
            _ => "It kept stopping",
        };
        return if way < Way::Transcode {
            format!("{what}, so a smaller file is played.")
        } else if before.way < Way::Transcode && same_size {
            format!("{what}, so the server converts it.")
        } else {
            format!("{what}, so it is smaller now.")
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
    /// its room is free. One that only makes room for a larger picture goes on for a moment. None when it is not known, as after a new start of the server.
    fn tried_before(
        &self,
        user_id: i64,
        request: &StartRequest,
        previous: &Previous,
    ) -> Result<Option<(Tried, Limit, Option<Next>)>> {
        let item_id = request.item_id;
        let tried = self.inner.tried.lock().unwrap_or_else(|p| p.into_inner()).get(&previous.session_id).cloned();
        let Some(mut tried) = tried.filter(|t| t.user_id == user_id && t.item_id == item_id) else { return Ok(None) };
        // Looked at before the session ends: its measurements go with it.
        let session = self.by_id(&previous.session_id);
        let stalled = previous.failed == "stalled";
        let limit = session.as_ref().filter(|_| stalled).map_or(Limit::Unknown, |s| s.limit(request.start));
        let larger = match session.as_ref().filter(|_| previous.failed == "larger") {
            Some(s) => self.larger(s)?,
            None => None,
        };
        if let Some(s) = session.as_ref().filter(|_| stalled) {
            let played = s.record.lock().unwrap_or_else(|p| p.into_inner()).played();
            tried.ups = tried.ups.stalled(played);
            if played >= GOOD {
                // What stopped long ago says nothing about now.
                tried.failed.iter_mut().filter(|g| g.stalled).for_each(|g| g.past = true);
            }
        }
        if previous.failed == "larger" {
            // It gives what is made until the larger one has arrived, and holds no room meanwhile.
            if let Some(s) = &session {
                *s.leaving.lock().unwrap_or_else(|p| p.into_inner()) = Some(Instant::now());
                self.rest_paused();
            }
        } else {
            self.end_because(&previous.session_id, plays::Stop::Failed);
        }
        if matches!(previous.failed.as_str(), "stalled" | "network" | "larger") {
            return Ok(Some((tried, limit, larger)));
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
        Ok(Some((tried, limit, None)))
    }

    /// The larger picture this play may go back to now, when the server made it smaller for a stall, it has
    /// played well long enough since, and the line has shown room for it.
    pub(crate) fn larger(&self, session: &Session) -> Result<Option<Next>> {
        let tried = self.inner.tried.lock().unwrap_or_else(|p| p.into_inner()).get(&session.id).cloned();
        let Some(tried) = tried.filter(|t| t.failed.iter().any(|g| g.stalled)) else { return Ok(None) };
        let well = session.record.lock().unwrap_or_else(|p| p.into_inner()).well();
        let Some(room) = tried.ups.wait().filter(|wait| well >= *wait).and(session.meter.room(Instant::now())) else {
            return Ok(None);
        };
        let slow = self.trouble_with(session.media_file_id).0;
        let speed = session.counters().speed.filter(|_| session.decision.method == Method::Transcode);
        let now = tried.height.unwrap_or(1080) as f64;
        let can_make = |height: u32| {
            // Twice the height is four times the work.
            let speed = speed.map(|s| s * (now / height as f64).powi(2));
            slow.is_none_or(|slow| height < slow) && speed.is_none_or(|s| s >= SPEED_FOR_LARGER)
        };
        Ok(larger_way(&tried, room, |file| self.bits_of(file), can_make))
    }

    /// The height of the picture `larger` would give, for the player.
    pub fn larger_picture(&self, session: &Session) -> Result<Option<u32>> {
        let Some(next) = self.larger(session)? else { return Ok(None) };
        let own = || facts::load(self.db(), next.file).ok()??.facts?.video()?.height;
        Ok(Some(next.max_height.or_else(own).unwrap_or(0)))
    }

    /// Bits a second of a file or a version as it is; 0 when that is not known.
    fn bits_of(&self, file: i64) -> u64 {
        let facts = if file < 0 {
            let path = self.locate(file).map(|(path, _)| path);
            path.and_then(|path| self.version_facts(-file, &path).ok()).map(|(facts, ..)| facts)
        } else {
            facts::load(self.db(), file).ok().flatten().and_then(|stored| stored.facts)
        };
        facts.and_then(|f| f.bit_rate).unwrap_or(0)
    }

    /// Start watching. `limit` is the most bits per second this person may get now (0: none). After a
    /// failure the next way is taken; one that cannot even begin counts as failed too.
    pub async fn start(&self, user_id: i64, request: StartRequest, limit: u64) -> Result<Started> {
        let before = request.previous.as_ref().filter(|p| p.failed == "larger").map(|p| p.session_id.clone());
        let started = self.start_after(user_id, request, limit).await;
        if let Some(old) = before.and_then(|id| self.by_id(&id)).filter(|s| s.user_id == user_id && s.is_leaving()) {
            match &started {
                Ok(new) => {
                    if let Some(new) = self.by_id(&new.session_id) {
                        *new.replaces.lock().unwrap_or_else(|p| p.into_inner()) = Some(old.id.clone());
                    }
                }
                // Nothing came in its place: it goes on.
                Err(_) => *old.leaving.lock().unwrap_or_else(|p| p.into_inner()) = None,
            }
        }
        started
    }

    async fn start_after(&self, user_id: i64, request: StartRequest, limit: u64) -> Result<Started> {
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
        let Some(((mut tried, held_by, mut larger), previous)) = before else {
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
            // Nothing larger any more: the same again.
            "larger" if larger.is_none() => "network".into(),
            "larger" => "larger".into(),
            _ => "open".into(),
        };
        let detail: String = previous.detail.as_deref().unwrap_or("no details").chars().take(300).collect();
        let first = tried.clone();
        let begun_with = tried.failed.first().map_or(tried.file, |g| g.file);
        let picture = self.picture_words(&tried).map(|p| format!(", {p},")).unwrap_or_default();
        let way = self.way_words(&tried);
        let mut line = match failed.as_str() {
            "larger" => format!("{way}{picture} played well, and the line has room"),
            "stalled" => format!("stalled: {way}{picture} kept stopping ({detail}); the limit was {}", held_by.words()),
            _ => format!("{failed}: {way}{picture} did not play ({detail})"),
        };
        // A person who chose a size, a version or the original keeps it for some stalls. Another choice counts anew.
        let picked = Picked::of(&request);
        tried.given_up = tried.given_up.filter(|p| Some(p) == picked.as_ref());
        let chooser = match &picked {
            Some(picked) if tried.given_up.is_none() => {
                if failed == "stalled" && tried.times_stalled() + 1 >= BY_HAND {
                    line = format!("{line}; chosen by hand, from now on the server chooses");
                    tried.given_up = Some(picked.clone());
                    Chooser::AutoFromNow
                } else {
                    Chooser::Person
                }
            }
            _ => Chooser::Auto,
        };
        let mut request = request;
        if tried.given_up.is_some() {
            (request.quality, request.version_id) = (None, None);
        }
        let log = |line: &str| {
            if previous.failed == "larger" {
                tracing::info!(device, app, session = previous.session_id, line, "play goes on larger");
            } else {
                self.log_failure(user_id, item, &device, &app, Some(&previous.session_id), line);
            }
        };
        loop {
            let sources = self.sources(user_id, &request, begun_with, limit).await?;
            let next = larger.take().or_else(|| next_way(&tried, &failed, held_by, chooser, &sources));
            let Some(next) = next else {
                log(&format!("{line}; nothing is left after {} ways", tried.attempt));
                let kind = self.item_word(item);
                return Err(Error::NoWayLeft(ending(kind, (failed == "stalled").then_some(held_by), tried.attempt)));
            };
            let way = Tried {
                file: next.file,
                way: next.at_least,
                height: next.max_height,
                failed: next.failed.clone(),
                attempt: next.attempt,
                remembered: false,
                ups: next.ups,
                ..tried.clone()
            };
            let why = next.why;
            match self.start_once(user_id, &request, limit, Some(next)).await {
                Ok(mut started) => {
                    let now = self.inner.tried.lock().unwrap_or_else(|p| p.into_inner());
                    let now = now.get(&started.session_id).cloned().unwrap_or(way);
                    log(&format!("{line}; taken instead: {}", self.way_words(&now)));
                    if now.attempt > 1 {
                        let message = match why {
                            _ if chooser == Chooser::AutoFromNow => {
                                let name = picked.map(|p| p.name()).unwrap_or_default();
                                format!("{name} kept stopping, so AlphaReign chooses the quality for now.")
                            }
                            None => "The connection was gone for a moment.".into(),
                            // What the person saw was the first failure, not a way that could not begin after it.
                            Some(Why::Failed) if previous.failed == "stalled" => {
                                told(&first, Why::Stalled(held_by), (now.file, now.way), now.height)
                            }
                            Some(why) => told(&first, why, (now.file, now.way), now.height),
                        };
                        started.retry = Some(Retry { attempt: now.attempt, message });
                    }
                    return Ok(started);
                }
                // The larger one cannot begin, such as for want of room: what played goes on.
                Err(e) if failed == "larger" => {
                    line = format!("{line}; {} could not start ({e})", self.way_words(&way));
                    failed = "network".into();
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
        if kind.as_deref() == Some("episode") { "episode" } else { "movie" }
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
                    height: c.facts.video().and_then(|v| v.height).unwrap_or(0),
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
        let given = |(file, way)| Given { file, way, height: None, stalled: false, past: false };
        Ok(Some(Next {
            file,
            at_least,
            max_height: None,
            failed: failed.into_iter().map(given).collect(),
            attempt: 1,
            changed: false,
            remembered: true,
            why: None,
            ups: Ups::default(),
            given_up: None,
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
    pub fn it_plays(&self, session: &Session, played: Duration) -> Result<()> {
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
    use Chooser::*;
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
            ups: Ups::default(),
            given_up: None,
            at: Instant::now(),
        }
    }

    fn source(file: i64, bits: u64) -> Source {
        Source { file, direct: true, remux: true, bits, height: 0 }
    }

    const MBIT: u64 = 1_000_000;

    /// A line that carries so many Mbit/s, and too few.
    fn line(mbit: u64) -> Limit {
        Limit::Line { carried: mbit * MBIT, needs: 60 * MBIT }
    }

    type Seen = Vec<(i64, Way, Option<u32>)>;

    /// Everything that is given one after another when each way fails like this. The same is given again only
    /// where `limit` says that the picture was not too large. A conversion in full size has `own` lines.
    fn all_held_by(
        limit: Limit,
        own: Option<u32>,
        mut t: Tried,
        fails: impl Fn(&Tried) -> &'static str,
        sources: &[Source],
    ) -> Seen {
        let mut seen = vec![(t.file, t.way, t.height)];
        while let Some(n) = next_way(&t, fails(&t), limit, Auto, sources) {
            let height = n.max_height.or(own.filter(|_| n.at_least >= Transcode));
            t = Tried { file: n.file, way: n.at_least, height, failed: n.failed, attempt: n.attempt, ..t };
            let times = seen.iter().filter(|s| **s == (t.file, t.way, t.height)).count();
            let most = if limit.wants_smaller() { 0 } else { 1 };
            assert!(times <= most, "too often: {t:?} after {seen:?}");
            assert_eq!(t.attempt as usize, seen.len() + 1);
            seen.push((t.file, t.way, t.height));
            assert!(seen.len() < 30);
        }
        seen
    }

    fn all(t: Tried, fails: impl Fn(&Tried) -> &'static str, sources: &[Source]) -> Seen {
        all_held_by(line(1), None, t, fails, sources)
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
        let words = told(&tried(10, Remux, None), Why::Failed, (10, Direct), None);
        assert_eq!(words, "The repackaged file did not play, so it is played as it is.");
    }

    #[test]
    fn a_slow_line_gets_the_best_picture_that_fits_it() {
        let tall = |file, bits: u64, height| Source { height, ..source(file, bits * MBIT) };
        let sources = [tall(10, 60, 2160), tall(-7, 6, 1080), tall(11, 59, 2160)];
        let next = |t: &Tried, mbit| {
            let n = next_way(t, "stalled", line(mbit), Auto, &sources).unwrap();
            assert!(n.changed);
            (n.file, n.at_least, n.max_height)
        };
        let file = tried(10, Direct, Some(2160));
        // The full size with fewer bits, before anything smaller.
        assert_eq!(next(&file, 40), (10, Transcode, Some(2160)));
        assert_eq!(next(&file, 20), (10, Transcode, Some(1440)));
        // As large and there already: nothing is converted.
        assert_eq!(next(&file, 10), (-7, Direct, None));
        assert_eq!(next(&file, 5), (10, Transcode, Some(720)));
        // Nothing fits: what needs least.
        assert_eq!(next(&file, 1), (10, Transcode, Some(480)));
        // Converted already: smaller, and never what is larger.
        let seen = all(tried(10, Transcode, Some(720)), |_| "stalled", &[sources[0].clone()]);
        assert_eq!(seen, [(10, Transcode, Some(720)), (10, Transcode, Some(480))]);
        // As large as the smallest size: with fewer bits, once.
        let seen = all(tried(10, Direct, Some(480)), |_| "stalled", &[source(10, 0)]);
        assert_eq!(seen, [(10, Direct, Some(480)), (10, Transcode, Some(480))]);
        // One of an uncommon size keeps it when the line carries that.
        for own in [1080, 800, 720, 576, 480, 360] {
            let n = next_way(&tried(10, Remux, Some(own)), "stalled", line(10), Auto, &[source(10, 0)]).unwrap();
            assert_eq!((n.at_least, n.max_height), (Transcode, Some(own)));
        }
    }

    #[test]
    fn the_servers_own_conversion_being_too_slow_gives_a_smaller_one_at_once() {
        let only = [Source { file: 10, remux: true, height: 2160, ..Default::default() }];
        let seen = all_held_by(Limit::Converting, None, tried(10, Transcode, Some(2160)), |_| "stalled", &only);
        let sizes = [2160, 1080, 720, 480].map(|h| (10, Transcode, Some(h)));
        assert_eq!(seen, sizes);
    }

    #[test]
    fn with_room_on_the_line_it_is_the_same_again_then_the_full_size_and_only_then_smaller() {
        let only = [Source { file: 10, remux: true, height: 2160, bits: 60 * MBIT, ..Default::default() }];
        for limit in [Limit::Player, Limit::Making, Limit::Unknown] {
            let seen = all_held_by(limit, Some(2160), tried(10, Remux, Some(2160)), |_| "stalled", &only);
            let ways = [(Remux, 2160), (Transcode, 2160), (Transcode, 1080), (Transcode, 720), (Transcode, 480)];
            // Of a repackaged file the height is not named a second time.
            let mut wanted: Seen = ways.iter().flat_map(|(w, h)| [(10, *w, Some(*h)); 2]).collect();
            wanted.truncate(seen.len());
            assert_eq!(seen, wanted, "{limit:?}");
            assert_eq!(seen.len(), 10);
        }
        let again = next_way(&tried(10, Remux, Some(2160)), "stalled", Limit::Player, Auto, &only).unwrap();
        assert!(!again.changed, "the same way is no other way");
        assert_eq!(again.why, Some(Why::Stalled(Limit::Player)));
        // What stalled long ago does not count: the same again comes first once more.
        let mut t = tried(10, Remux, Some(2160));
        t.failed = vec![Given { file: 10, way: Remux, height: Some(2160), stalled: true, past: true }];
        assert!(!next_way(&t, "stalled", Limit::Player, Auto, &only).unwrap().changed);
        t.failed[0].past = false;
        assert!(next_way(&t, "stalled", Limit::Player, Auto, &only).unwrap().changed);
    }

    #[test]
    fn what_a_person_chose_stays_for_some_stalls_and_then_the_server_chooses() {
        let file = |direct, height| [Source { file: 10, direct, remux: direct, bits: 60 * MBIT, height }];
        let next = |t: &Tried, limit, chooser, sources: &[Source]| {
            let n = next_way(t, "stalled", limit, chooser, sources).unwrap();
            (n.at_least, n.max_height)
        };
        let mut t = tried(10, Transcode, Some(1080));
        for limit in [line(7), Limit::Player, Limit::Converting] {
            assert_eq!(next(&t, limit, Person, &file(true, 2160)), (Transcode, Some(1080)));
        }
        t.failed = vec![fell(Transcode, 1080); 2];
        assert_eq!(t.times_stalled() + 1, BY_HAND);
        // The size was too much for the line or the server: smaller. Else the whole file, or all its lines.
        assert_eq!(next(&t, line(7), AutoFromNow, &file(true, 2160)), (Transcode, Some(720)));
        assert_eq!(next(&t, Limit::Converting, AutoFromNow, &file(true, 2160)), (Transcode, Some(720)));
        assert_eq!(next(&t, Limit::Unknown, AutoFromNow, &file(true, 2160)), (Transcode, Some(720)));
        assert_eq!(next(&t, Limit::Player, AutoFromNow, &file(true, 2160)), (Direct, None));
        assert_eq!(next(&t, Limit::Player, AutoFromNow, &file(false, 2160)), (Transcode, None));
        assert_eq!(next(&t, Limit::Player, AutoFromNow, &file(false, 1080)), (Transcode, Some(720)));
        // The smallest size: what Auto begins with is left, unless the line is too slow even for this.
        let mut small = tried(10, Transcode, Some(480));
        small.failed = vec![fell(Transcode, 480); 2];
        assert_eq!(next(&small, Limit::Unknown, AutoFromNow, &file(true, 2160)), (Direct, None));
        assert_eq!(next_way(&small, "stalled", line(1), AutoFromNow, &file(true, 2160)), None);
        // The original: converted in its full size.
        let mut original = tried(10, Direct, Some(2160));
        original.failed = vec![fell(Direct, 2160); 2];
        for limit in [Limit::Player, Limit::Unknown, Limit::Making] {
            assert_eq!(next(&original, limit, AutoFromNow, &file(true, 2160)), (Transcode, None));
        }
        // After that it goes on as Auto does, and comes to an end.
        for direct in [true, false] {
            for limit in [line(1), Limit::Player, Limit::Converting] {
                let sources = file(direct, 2160);
                let (mut t, mut chooser, mut steps) = (t.clone(), AutoFromNow, 0);
                while let Some(n) = next_way(&t, "stalled", limit, chooser, &sources) {
                    let height = n.max_height.or(Some(2160));
                    t = Tried { file: n.file, way: n.at_least, height, failed: n.failed, ..t };
                    (chooser, steps) = (Auto, steps + 1);
                    assert!(steps < 12, "{t:?}");
                }
                assert_eq!(t.height, Some(480));
            }
        }
        let name = |quality: Option<&str>, version| Picked { quality: quality.map(str::to_string), version }.name();
        assert_eq!(name(Some("1080p"), None), "1080p");
        assert_eq!(name(Some("original"), Some(0)), "The original");
        assert_eq!(name(None, Some(7)), "The chosen version");
        assert_eq!(name(Some("something"), None), "The chosen quality");
    }

    fn fell(way: Way, height: u32) -> Given {
        Given { file: 10, way, height: Some(height), stalled: true, past: false }
    }

    #[test]
    fn the_way_back_up_is_the_largest_the_line_has_room_for() {
        let mut t = tried(10, Transcode, Some(720));
        t.failed = vec![fell(Remux, 2160), fell(Transcode, 1080)];
        let up = |t: &Tried, room: u64, most: u32| {
            larger_way(t, room * MBIT, |_| 60 * MBIT, |h| h <= most).map(|n| (n.at_least, n.max_height))
        };
        assert_eq!(up(&t, 90, 2160), Some((Remux, None)), "the file as it was");
        assert_eq!(up(&t, 89, 2160), Some((Transcode, Some(2160))));
        assert_eq!(up(&t, 89, 1080), Some((Transcode, Some(1080))), "the server makes no more");
        assert_eq!(up(&t, 20, 2160), Some((Transcode, Some(1440))));
        assert_eq!(up(&t, 12, 2160), Some((Transcode, Some(1080))));
        assert_eq!(up(&t, 11, 2160), None);
        // Nothing stalled, or what stalled was no larger: it stays.
        assert_eq!(up(&tried(10, Transcode, Some(720)), 1000, 2160), None);
        t.failed = vec![fell(Transcode, 720)];
        assert_eq!(up(&t, 1000, 2160), None);
        // What stalled before may come again, and the same once more after it too.
        t.failed = vec![fell(Remux, 2160)];
        let n = larger_way(&t, 1000 * MBIT, |_| 60 * MBIT, |_| true).unwrap();
        assert!(n.failed.iter().all(|g| g.past) && n.ups.on_trial && n.why == Some(Why::Larger));
    }

    #[test]
    fn a_picture_that_falls_back_waits_longer_and_then_stays() {
        let minutes = |n: u64| Duration::from_secs(n * 60);
        let mut ups = Ups::default();
        assert_eq!(ups.wait(), Some(minutes(5)));
        // A stall without a step up before it changes nothing.
        assert_eq!(ups.stalled(minutes(1)), ups);
        ups.on_trial = true;
        ups = ups.stalled(minutes(2));
        assert_eq!((ups.on_trial, ups.wait()), (false, Some(minutes(15))));
        ups.on_trial = true;
        assert_eq!(ups.stalled(minutes(14)).wait(), None, "twice: no more in this play");
        // One that held for a quarter of an hour counts as good: everything anew.
        assert_eq!(ups.stalled(minutes(15)).wait(), Some(minutes(5)));
    }

    #[test]
    fn stalls_and_failures_together_come_to_an_end_too() {
        let sources = [source(10, 40_000_000), source(-7, 6_000_000), source(11, 5_000_000)];
        for pattern in 0..64_u32 {
            let fails = |t: &Tried| if pattern >> (t.attempt % 6) & 1 == 1 { "stalled" } else { "decode" };
            for first in
                [tried(10, Direct, Some(2160)), tried(-7, Direct, Some(1080)), tried(10, Transcode, Some(1080))]
            {
                for limit in [line(1), line(9), Limit::Converting, Limit::Player] {
                    let seen = all_held_by(limit, Some(1080), first.clone(), fails, &sources);
                    assert!((2..=16).contains(&seen.len()), "{pattern}: {seen:?}");
                }
            }
        }
        // The smaller picture could not be shown: the processor makes one no larger.
        let mut t = tried(10, Transcode, Some(720));
        t.failed = vec![Given { file: 10, way: Direct, height: Some(1080), stalled: true, past: false }];
        let n = next_way(&t, "decode", Limit::Unknown, Auto, &[source(10, 0)]).unwrap();
        assert_eq!((n.at_least, n.max_height), (Surest, Some(720)));
    }

    #[test]
    fn a_lost_line_changes_nothing() {
        let n = next_way(&tried(10, Transcode, Some(720)), "network", Limit::Unknown, Auto, &[source(10, 1)]).unwrap();
        assert_eq!((n.at_least, n.max_height, n.changed, n.attempt), (Transcode, Some(720), false, 1));
    }

    #[test]
    fn the_person_gets_one_plain_sentence() {
        assert_eq!(ending("movie", None, 4), "This movie does not play on this device. The server tried 4 ways.");
        assert!(ending("episode", Some(line(1)), 1).ends_with("The server tried 1 way."));
        let said = |before, why, now| told(&before, why, now, None);
        let direct = || tried(10, Direct, None);
        assert_eq!(
            said(direct(), Why::Failed, (10, Transcode)),
            "The file did not play as it is, so the server converts it."
        );
        assert_eq!(
            said(direct(), Why::Failed, (-7, Direct)),
            "The file did not play as it is, so a finished version is played."
        );
        assert_eq!(
            said(tried(-7, Direct, None), Why::Failed, (10, Direct)),
            "The finished version did not play, so the original is played."
        );
        let stalled = |limit, before: (Way, u32), now: (Way, u32)| {
            told(&tried(10, before.0, Some(before.1)), Why::Stalled(limit), (10, now.0), Some(now.1))
        };
        let player = Limit::Player;
        let words = [
            (stalled(player, (Remux, 2160), (Remux, 2160)), "It kept stopping, so it starts again from here."),
            (stalled(player, (Remux, 2160), (Transcode, 2160)), "It kept stopping, so the server converts it."),
            (stalled(player, (Transcode, 2160), (Transcode, 1080)), "It kept stopping, so it is smaller now."),
            (
                stalled(line(9), (Remux, 2160), (Transcode, 1080)),
                "The connection is too slow for this picture, so it is smaller now.",
            ),
            (
                stalled(Limit::Converting, (Transcode, 1080), (Transcode, 720)),
                "The server is too slow for this picture, so it is smaller now.",
            ),
            (said(direct(), Why::Larger, (10, Direct)), "The picture is larger again."),
        ];
        words.iter().for_each(|(said, wanted)| assert_eq!(said, wanted));
    }
}
