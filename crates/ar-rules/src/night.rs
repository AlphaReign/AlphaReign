//! The search of the night, and whether what it brought may take the place of a file (docs/nightly-search.md).

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use ar_indexers::SearchOutcome;
use ar_indexers::night::{NOT_REACHED, PACK_ANOTHER_NIGHT, Wish, says_both};

use super::*;

mod places;

pub use places::FailedRelease;

/// Goes on with the search of the night, and begins it when it is time. On a schedule.
pub const JOB_NIGHT: &str = "night_search";

/// A night lasts so long at most: what was not reached goes first the next time.
const NIGHT_SECS: i64 = 6 * 3600;
/// One run of the job works so long, then the next one goes on.
const WORK_FOR: Duration = Duration::from_secs(270);
/// How many nights a file is not looked for after nothing better was found once, twice, and from then on.
const NIGHTS_BETWEEN: [i64; 3] = [7, 14, 30];
/// So many nights are kept.
const KEPT: i64 = 30;

/// Whether a file has the sound of a dub.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dub {
    Has,
    Lacks,
    /// A track does not say its language, or the file was not read yet.
    Unknown,
}

/// The dub of a file whose sound may be in one of the languages of `dubs`. Its tracks say it; its release name only
/// when they do not.
fn dub_of(facts: Option<&MediaFacts>, name: Option<&str>, dubs: &DubLanguages) -> Dub {
    let by_name = || if name.is_some_and(says_both) { Dub::Has } else { Dub::Unknown };
    let Some(facts) = facts else { return by_name() };
    let mut unmarked = false;
    for track in facts.audio().filter(|t| ar_stream::chosen::kind(t) == "main") {
        match track.spoken() {
            Some(code) if dubs.counts(&code) => return Dub::Has,
            Some(_) => {}
            None => unmarked = true,
        }
    }
    if unmarked { by_name() } else { Dub::Lacks }
}

fn is_av1(m: &Media) -> bool {
    m.facts.as_ref().and_then(MediaFacts::video).is_some_and(|video| video.codec == "av1")
}

/// The lines of the picture: as it was read, or by the name of its quality.
fn lines_there(m: &Media) -> u32 {
    let read = m.facts.as_ref().and_then(MediaFacts::video).map(condition::size_of);
    read.unwrap_or_else(|| ar_indexers::lines_of(m.quality.as_deref().unwrap_or("")))
}

/// The languages that count as a dub of a title.
struct DubLanguages {
    /// None: any but the original.
    taken: Option<Vec<String>>,
    original: Option<String>,
}

impl DubLanguages {
    fn counts(&self, code: &str) -> bool {
        self.original.as_deref() != Some(code)
            && self.taken.as_ref().is_none_or(|taken| taken.iter().any(|t| t == code))
    }

    /// A title made in the only language that is taken has no dub to wait for.
    fn any(&self) -> bool {
        self.taken.as_ref().is_none_or(|taken| taken.iter().any(|t| self.original.as_deref() != Some(t)))
    }
}

/// The lines a quality says by its name: 1080 for "WEB-1080p".
fn lines_named(quality: &str) -> Option<u32> {
    let lines = quality.rsplit('-').next()?.trim_end_matches(['p', 'i']).parse::<u32>().ok()?;
    Some(if lines < 640 { 480 } else { lines })
}

/// The day whose night it is at this time, when nights begin at `hour`: also some hours late, and then after
/// midnight still the night of the day before.
fn night_of(clock: &chrono::NaiveDateTime, hour: i64) -> Option<String> {
    let since = *clock - chrono::Duration::hours(hour);
    (i64::from(chrono::Timelike::hour(&since)) * 3600 < NIGHT_SECS).then(|| since.date().to_string())
}

/// Whether something better is looked for again in a night that begins at `now`: a file for which nothing was found so many times
/// in a row, the last time at `last`. A night lasts some hours, and its place in it must not cost it a whole night more.
fn is_due(misses: i64, last: i64, now: i64) -> bool {
    let Some(before) = misses.checked_sub(1).filter(|b| *b >= 0) else { return true };
    let nights = NIGHTS_BETWEEN[(before as usize).min(NIGHTS_BETWEEN.len() - 1)];
    now >= last + nights * 86_400 - NIGHT_SECS
}

/// What one run of the job did.
#[derive(Debug, Default, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Looked {
    pub looked: usize,
    pub found: usize,
    /// The night is over, or none was going on.
    pub over: bool,
}

/// A night, for the page.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Night {
    pub id: i64,
    pub started_at: i64,
    pub finished_at: Option<i64>,
    /// `done`, `time`, `limits` or `indexers`; none while it goes on.
    pub ended: Option<String>,
    /// How many were to be looked for, were looked for, and were found.
    pub planned: i64,
    pub looked: i64,
    pub found: i64,
    /// How many were not reached when it was over.
    pub not_reached: i64,
    /// How many of its downloads failed.
    pub failed: i64,
    /// How many better files it could bring, and what that followed from: `files` (the setting), `room` or `time`. None when
    /// it did not come to one.
    pub most: Option<i64>,
    pub most_why: Option<String>,
}

/// One thing a night looked for.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NightItem {
    pub item_id: i64,
    pub title_id: i64,
    pub title_name: String,
    pub kind: String,
    pub season: Option<i64>,
    pub episode: Option<i64>,
    pub name: Option<String>,
    /// `missing`, `reported`, `dub`, `codec`, `words`, `quality` or `group`.
    pub why: String,
    /// `planned`, `nothing`, `skipped`, `not_reached`; of what was found `coming`, `here`, or `refused` when it did not come.
    pub state: String,
    pub detail: Option<String>,
    /// The release that was taken.
    pub release: Option<String>,
    pub good_enough: bool,
    /// What was taken for it before in this night and failed; `release` is what came instead.
    pub failed: Vec<FailedRelease>,
}

/// Why a file is not put in the place of another for its quality or its name.
pub(super) const AV1_FOR_ANOTHER: &str =
    "Its picture is in AV1, which most Apple TVs cannot play, and the file there is not.";
const WATCHED_NOW: &str = "Somebody is watching it.";

fn enough_for_one_night(most: i64) -> String {
    format!("{most} better files are enough for one night. It is looked for the next night.")
}

/// What the row of a thing that was looked for says.
#[derive(Default)]
struct Row {
    state: &'static str,
    detail: Option<String>,
    download: Option<i64>,
    /// It was left out only because others had the places of the night.
    no_place: bool,
}

impl Row {
    fn why(state: &'static str, detail: impl Into<String>) -> Self {
        Row { state, detail: Some(detail.into()), ..Row::default() }
    }

    fn no_place(detail: impl Into<String>) -> Self {
        Row { no_place: true, ..Row::why("skipped", detail) }
    }
}

/// What a night looks for: what lacks the dub, and the rest.
type Line = (Vec<i64>, Vec<(i64, Wish)>);

impl FileRules {
    fn dub_languages(&self, title_id: i64) -> RuleResult<DubLanguages> {
        let original: Option<String> =
            self.db.read()?.query_row("SELECT original_language FROM title WHERE id = ?1", [title_id], |r| r.get(0))?;
        let setting = self.streaming.settings().get_text("releases.languages");
        let setting = if setting.trim().is_empty() { "en".to_string() } else { setting };
        let any = setting.split(',').any(|part| part.trim().eq_ignore_ascii_case("any"));
        Ok(DubLanguages {
            taken: (!any).then(|| setting.split(',').filter_map(ar_parser::language::track_language).collect()),
            original: original.as_deref().and_then(ar_parser::language::track_language),
        })
    }

    /// Whether the file of an item may be looked at for something better: it is on disk, came by no person's
    /// choice, and no rule is at work on it.
    fn is_free(&self, media: &Media) -> RuleResult<bool> {
        if matches!(media.case.as_deref(), Some("converting" | "searching" | "downloading" | "given_up")) {
            return Ok(false);
        }
        Ok(self.db.read()?.query_row(
            "SELECT i.state = 'on_disk' AND i.good_enough = 0
                    AND NOT EXISTS (SELECT 1 FROM download d WHERE d.item_id = i.id AND d.by_hand = 1
                                     AND d.state = 'imported' AND d.name = ?2)
               FROM item i WHERE i.id = ?1",
            params![media.item_id, media.release_name],
            |r| r.get(0),
        )?)
    }

    /// Items on disk that wait for a dub: their title or its library wants it, and the tracks of the file say that
    /// it is not there. Also in a library that is just-in-time, as long as somebody is still to watch it.
    pub fn files_without_dub(&self) -> RuleResult<Vec<i64>> {
        if !self.streaming.settings().get_bool("nightly.files") {
            return Ok(Vec::new());
        }
        self.without_dub(&self.all_media()?)
    }

    /// Tell the searches which files lack a dub, so that a season pack is taken where enough of them do.
    pub(super) fn tell_what_lacks_a_dub(&self) {
        // This copy asks nobody itself: it would hold on to itself for ever.
        let rules = Self { indexers: self.indexers.without_dub_packs(), ..self.clone() };
        self.indexers.ask_what_lacks_a_dub(Arc::new(move |title_id| {
            rules.lacking_dub_of(title_id).unwrap_or_else(|error| {
                tracing::error!(title = title_id, %error, "the files without a dub could not be told");
                Vec::new()
            })
        }));
    }

    fn lacking_dub_of(&self, title_id: i64) -> RuleResult<Vec<i64>> {
        if !self.streaming.settings().get_bool("nightly.files") || !self.indexers.wants_dub(title_id)? {
            return Ok(Vec::new());
        }
        let files: Vec<Media> = {
            let conn = self.db.read()?;
            let mut stmt =
                conn.prepare(&format!("{MEDIA} AND i.title_id = ?1 ORDER BY i.season_number, i.episode_number"))?;
            stmt.query_map([title_id], media)?.collect::<rusqlite::Result<_>>()?
        };
        self.without_dub(&files)
    }

    // ----- what files lack -----------------------------------------------------------------------

    fn without_dub(&self, all: &[Media]) -> RuleResult<Vec<i64>> {
        let mut titles: HashMap<i64, Option<DubLanguages>> = HashMap::new();
        let mut lacking = Vec::new();
        for m in all {
            if let std::collections::hash_map::Entry::Vacant(place) = titles.entry(m.title_id) {
                let wanted = self.indexers.wants_dub(m.title_id)?;
                place.insert(wanted.then(|| self.dub_languages(m.title_id)).transpose()?.filter(DubLanguages::any));
            }
            let Some(dubs) = &titles[&m.title_id] else { continue };
            if dub_of(m.facts.as_ref(), m.release_name.as_deref(), dubs) == Dub::Lacks
                && !lacking.contains(&m.item_id)
                && self.is_free(m)?
                && !self.lifecycle.everybody_has_watched(m.item_id)?
            {
                lacking.push(m.item_id);
            }
        }
        Ok(lacking)
    }

    /// Items on disk whose file has the dub that is wanted, in AV1: the same in H.265 or H.264 may take its place.
    fn dubs_in_av1(&self, all: &[Media]) -> RuleResult<Vec<i64>> {
        let mut found = Vec::new();
        for m in all.iter().filter(|m| is_av1(m)) {
            if self.indexers.wants_dub(m.title_id)?
                && !self.indexers.wants_av1(m.title_id)?
                && dub_of(m.facts.as_ref(), m.release_name.as_deref(), &self.dub_languages(m.title_id)?) == Dub::Has
            {
                found.push(m.item_id);
            }
        }
        Ok(found)
    }

    /// Whether the file of an item has the dub its title wants.
    pub(super) fn has_wanted_dub(&self, item_id: i64) -> RuleResult<bool> {
        let Some(m) = self.media_of_item(item_id)? else { return Ok(false) };
        Ok(self.indexers.wants_dub(m.title_id)?
            && dub_of(m.facts.as_ref(), m.release_name.as_deref(), &self.dub_languages(m.title_id)?) == Dub::Has)
    }

    fn media_of_item(&self, item_id: i64) -> RuleResult<Option<Media>> {
        let conn = self.db.read()?;
        Ok(conn
            .query_row(&format!("{MEDIA} AND f.item_id = ?1 ORDER BY f.id DESC LIMIT 1"), [item_id], media)
            .optional()?)
    }

    /// The items the night looks for because they are missing.
    pub fn missing(&self) -> RuleResult<Vec<i64>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT id FROM item WHERE state IN ('wanted', 'unavailable')
                AND id NOT IN (SELECT item_id FROM hands_off) ORDER BY id",
        )?;
        Ok(stmt.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    /// The files that lack something, each with the first thing it lacks.
    pub fn files_to_better(&self) -> RuleResult<Vec<(i64, Wish)>> {
        let all = self.all_media()?;
        let mut found: Vec<(i64, Wish)> = Vec::new();
        let reported = self.reported_files()?.into_iter().map(|id| (id, Wish::Reported));
        let dubs = self.without_dub(&all)?.into_iter().map(|id| (id, Wish::Dub));
        let av1 = self.dubs_in_av1(&all)?.into_iter().map(|id| (id, Wish::Codec));
        let by_words = self.streaming.settings().get_bool("nightly.words");
        let words = if by_words { self.indexers.words_candidates()? } else { Vec::new() };
        let words = words.into_iter().map(|id| (id, Wish::Words));
        let better = self.indexers.upgrade_candidates(i64::MAX)?.into_iter().map(|id| (id, Wish::Quality));
        let group = self.indexers.group_upgrade_candidates(usize::MAX)?.into_iter().map(|id| (id, Wish::Group));
        let mut seen = HashSet::new();
        let by_item: HashMap<i64, &Media> = all.iter().map(|m| (m.item_id, m)).collect();
        for (item_id, wish) in reported.chain(dubs).chain(av1).chain(words).chain(better).chain(group) {
            let Some(media) = by_item.get(&item_id) else { continue };
            let reported = wish == Wish::Reported;
            if seen.insert(item_id)
                && (reported || self.is_free(media)?)
                && self.indexers.may_better_for(item_id, reported)?.is_none()
            {
                found.push((item_id, wish));
            }
        }
        Ok(found)
    }

    // ----- the night ---------------------------------------------------------------------------

    /// One run of the job: begin the night when it is time, and go on with it for some minutes.
    pub async fn night_work(&self) -> RuleResult<Looked> {
        let clock = chrono::Local::now();
        if self.night_now()?.is_none() && !self.reopen()? && !self.begin_if_due(&clock.naive_local())? {
            return Ok(Looked { over: true, ..Default::default() });
        }
        self.go_on(Instant::now() + WORK_FOR).await
    }

    fn night_now(&self) -> RuleResult<Option<(i64, i64)>> {
        Ok(self
            .db
            .read()?
            .query_row(
                "SELECT id, started_at FROM night_run WHERE finished_at IS NULL ORDER BY id DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// Begin when the hour has come and this night had none yet; also some hours late, when the server was off.
    fn begin_if_due(&self, clock: &chrono::NaiveDateTime) -> RuleResult<bool> {
        let settings = self.streaming.settings();
        if !settings.get_bool("nightly.enabled") {
            return Ok(false);
        }
        let Some(day) = night_of(clock, settings.get_int("nightly.hour")) else { return Ok(false) };
        let had: bool =
            self.db.read()?.query_row("SELECT EXISTS(SELECT 1 FROM night_run WHERE day = ?1)", [&day], |r| r.get(0))?;
        if had {
            return Ok(false);
        }
        self.begin(&day)?;
        Ok(true)
    }

    /// Begin now, because a person wants it. False when one is going on.
    pub fn begin_now(&self) -> RuleResult<bool> {
        if self.night_now()?.is_some() {
            return Ok(false);
        }
        self.begin("")?;
        self.jobs.enqueue_unique(JOB_NIGHT, json!({}), 20)?;
        Ok(true)
    }

    fn begin(&self, day: &str) -> RuleResult<i64> {
        let at = now();
        // What aired or came out since the last look is asked for first.
        self.lifecycle.top_up_all(None)?;
        // When each was looked for last, and how often nothing better was found for the file that is there.
        let last: HashMap<i64, (i64, i64)> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT i.id, i.night_at, iif(EXISTS (SELECT 1 FROM media_file f WHERE f.item_id = i.id
                          AND f.deleted_at IS NULL AND f.added_at > i.night_at), 0, i.better_misses)
                   FROM item i WHERE i.night_at IS NOT NULL",
            )?;
            stmt.query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?.collect::<rusqlite::Result<_>>()?
        };
        let waited = |id: &i64| last.get(id).map_or(0, |(night, _)| *night);
        let mut missing = self.missing()?;
        missing.sort_by_key(waited);
        let files =
            if self.streaming.settings().get_bool("nightly.files") { self.files_to_better()? } else { Vec::new() };
        let (reported, files): (Vec<_>, Vec<_>) = files.into_iter().partition(|(_, wish)| *wish == Wish::Reported);
        // What a Go has just handed over goes behind all that was here, or a whole library would take every place of many
        // nights. So it is until its takeover is done.
        let handed_over = ar_db::hands_off::came_and_not_done(&self.db)?;
        let (handed_over, files): (Vec<_>, Vec<_>) = files.into_iter().partition(|(id, _)| handed_over.contains(id));
        let due = |id: &i64| last.get(id).is_none_or(|(night, misses)| is_due(*misses, *night, at));
        let in_line = |files: Vec<(i64, Wish)>| -> RuleResult<Line> {
            let (dubs, mut others): (Vec<_>, Vec<_>) = files.into_iter().partition(|(_, wish)| *wish == Wish::Dub);
            others.retain(|(id, _)| due(id));
            others.sort_by_key(|(id, _)| waited(id));
            Ok((self.by_season(dubs.into_iter().map(|(id, _)| id).collect(), waited)?, others))
        };
        let (dubs, others) = in_line(files)?;
        // What is missing, what was reported and what lacks the dub is looked for every night, the rest with what is left.
        let (mut missing, mut dubs) = (missing.into_iter().peekable(), dubs.into_iter().peekable());
        let mut plan: Vec<(i64, &str)> = reported.into_iter().map(|(id, wish)| (id, wish.as_str())).collect();
        while missing.peek().is_some() || dubs.peek().is_some() {
            plan.extend(missing.by_ref().take(2).map(|id| (id, "missing")));
            plan.extend(dubs.by_ref().take(1).map(|id| (id, Wish::Dub.as_str())));
        }
        plan.extend(others.into_iter().map(|(id, wish)| (id, wish.as_str())));
        let (dubs, others) = in_line(handed_over)?;
        plan.extend(dubs.into_iter().map(|id| (id, Wish::Dub.as_str())));
        plan.extend(others.into_iter().map(|(id, wish)| (id, wish.as_str())));
        let mut conn = self.db.write();
        let tx = conn.transaction()?;
        tx.execute("INSERT INTO night_run (day, started_at) VALUES (?1, ?2)", params![day, at])?;
        let run = tx.last_insert_rowid();
        for (place, (item, why)) in plan.iter().enumerate() {
            tx.execute(
                "INSERT OR IGNORE INTO night_item (run_id, place, item_id, why, state) VALUES (?1, ?2, ?3, ?4, 'planned')",
                params![run, place as i64, item, why],
            )?;
        }
        tx.execute("DELETE FROM night_run WHERE id <= ?1 - ?2", params![run, KEPT])?;
        tx.commit()?;
        tracing::info!(run, items = plan.len(), "the search of the night begins");
        Ok(run)
    }

    /// Episodes of one season side by side, as one search serves them all: first the season of which one waited the longest.
    fn by_season(&self, items: Vec<i64>, waited: impl Fn(&i64) -> i64) -> RuleResult<Vec<i64>> {
        let mut seasons: HashMap<(i64, i64), Vec<i64>> = HashMap::new();
        {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT title_id, coalesce(alt_season, season_number, 0), id FROM item
                  WHERE id IN (SELECT value FROM json_each(?1)) ORDER BY season_number, episode_number, id",
            )?;
            let mut rows = stmt.query([json!(items).to_string()])?;
            while let Some(r) = rows.next()? {
                seasons.entry((r.get(0)?, r.get(1)?)).or_default().push(r.get(2)?);
            }
        }
        let mut seasons: Vec<_> = seasons.into_iter().collect();
        seasons.sort_by_key(|(season, ids)| (ids.iter().map(&waited).min(), *season));
        Ok(seasons.into_iter().flat_map(|(_, ids)| ids).collect())
    }

    /// Go on with the night until `until`, or until it is over.
    pub async fn go_on(&self, until: Instant) -> RuleResult<Looked> {
        let mut done = Looked::default();
        let Some((run, since)) = self.night_now()? else { return Ok(Looked { over: true, ..done }) };
        let indexers = self.indexers.at_night(since);
        loop {
            self.give_back(run)?;
            let next: Option<(i64, String)> = self
                .db
                .read()?
                .query_row(
                    "SELECT item_id, why FROM night_item WHERE run_id = ?1 AND state = 'planned' ORDER BY place LIMIT 1",
                    [run],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let ended = match &next {
                // Some were left out on the way, because nobody was left whom they could be asked of.
                None if self.was_cut_short(run)? => Some("limits"),
                None => Some("done"),
                Some(_) if now() >= since + NIGHT_SECS => Some("time"),
                Some((item, why)) => match indexers.why_nobody_can_be_asked()? {
                    Some("limits") if why == Wish::Dub.as_str() && indexers.needs_no_call(*item)? => None,
                    // The next release is mostly known already.
                    Some(_) if self.failed_tonight(run, *item)? => None,
                    why => why,
                },
            };
            if let Some(ended) = ended {
                self.db.write().execute(
                    "UPDATE night_run SET finished_at = ?1, ended = ?2 WHERE id = ?3",
                    params![now(), ended, run],
                )?;
                tracing::info!(run, ended, "the search of the night is over");
                return Ok(Looked { over: true, ..done });
            }
            let Some((item, why)) = next else { continue };
            let row = match self.look_for(&indexers, (run, since), item, &why).await {
                Ok(row) => row,
                Err(error) => {
                    tracing::warn!(item, %error, "a search of the night failed");
                    Row::why("skipped", format!("The search failed: {error}"))
                }
            };
            done.looked += 1;
            done.found += usize::from(row.state == "found");
            let again = self.failed_tonight(run, item)?;
            let conn = self.db.write();
            conn.execute(
                "UPDATE night_item SET state = ?1, detail = ?2, download_id = ?3, at = ?4, no_place = ?7
                  WHERE run_id = ?5 AND item_id = ?6",
                params![row.state, row.detail, row.download, now(), run, item, row.no_place],
            )?;
            // What was not reached, or was left out of what is not looked for every night, keeps its place in the line.
            // Of what is looked for every night nothing is counted.
            let counts = !matches!(Wish::of(&why), None | Some(Wish::Dub | Wish::Reported));
            let for_pack = row.detail.as_deref() == Some(PACK_ANOTHER_NIGHT);
            let left_out = row.state == "skipped" && (counts || row.no_place && !for_pack);
            if row.state != "not_reached" && !left_out {
                // What waits for its season pack goes first the next night.
                let at = (!for_pack).then(now);
                conn.execute(
                    "UPDATE item SET night_at = ?1, better_misses = CASE
                            WHEN ?3 = 'nothing' AND ?4 THEN iif(EXISTS (SELECT 1 FROM media_file f WHERE f.item_id = item.id
                                     AND f.deleted_at IS NULL AND f.added_at > item.night_at), 0, better_misses) + 1
                            WHEN ?3 = 'found' THEN 0 ELSE better_misses END
                      WHERE id = ?2",
                    // That what was found did not arrive does not say that there is nothing better.
                    params![at, item, row.state, counts && !again],
                )?;
            }
            drop(conn);
            if Instant::now() >= until {
                return Ok(done);
            }
        }
    }

    fn was_cut_short(&self, run: i64) -> RuleResult<bool> {
        let sql = "SELECT EXISTS(SELECT 1 FROM night_item WHERE run_id = ?1 AND state = 'not_reached')";
        Ok(self.db.read()?.query_row(sql, [run], |r| r.get(0))?)
    }

    /// The season pack for the dub that was taken tonight and is for this episode too.
    fn dub_pack_of_night(&self, run: i64, item: i64) -> RuleResult<Option<i64>> {
        let sql = "SELECT p.download_id FROM pack_item p JOIN night_item n ON n.download_id = p.download_id
                     JOIN download d ON d.id = p.download_id AND d.state NOT IN ('failed', 'cancelled')
                    WHERE n.run_id = ?1 AND p.item_id = ?2 AND p.refused IS NULL ORDER BY p.download_id DESC LIMIT 1";
        Ok(self.db.read()?.query_row(sql, [run, item], |r| r.get(0)).optional()?)
    }

    /// Look for one thing: what its row says then.
    async fn look_for(&self, indexers: &Indexers, (run, since): (i64, i64), item: i64, why: &str) -> RuleResult<Row> {
        let outcome = match Wish::of(why) {
            None => indexers.search_missing(item).await?,
            Some(wish) => {
                // It comes with the season pack that was taken for another episode tonight.
                if let Some(pack) = self.dub_pack_of_night(run, item)? {
                    return Ok(Row { state: "found", download: Some(pack), ..Row::default() });
                }
                let places = self.places(run, since, item)?;
                if places.are_taken() {
                    return Ok(Row::no_place(places.why_taken()));
                }
                if self.lifecycle.is_item_active(item) {
                    return Ok(Row::why("skipped", WATCHED_NOW));
                }
                let (has_dub, room) = (self.has_wanted_dub(item)?, places.for_a_pack());
                if self.failed_tonight(run, item)? {
                    indexers.next_better(item, wish, has_dub, room).await?
                } else {
                    indexers.search_better(item, wish, has_dub, room).await?
                }
            }
        };
        Ok(match outcome {
            Ok(SearchOutcome::Grabbed { download_id, why, .. }) => {
                Row { state: "found", detail: why, download: Some(download_id), ..Row::default() }
            }
            Ok(_) => Row::why("skipped", "It was found or given up meanwhile, or comes with another download."),
            Err(why) if why == PACK_ANOTHER_NIGHT => Row::no_place(why),
            Err(why) if why == NOT_REACHED => Row { state: "not_reached", ..Row::default() },
            Err(why) => Row::why("nothing", why),
        })
    }

    // ----- a file the night brought --------------------------------------------------------------

    pub(super) fn wish_of(&self, download_id: i64) -> RuleResult<Option<Wish>> {
        let wish: Option<Option<String>> = self
            .db
            .read()?
            .query_row("SELECT wish FROM download WHERE id = ?1", [download_id], |r| r.get(0))
            .optional()?;
        Ok(wish.flatten().as_deref().and_then(Wish::of))
    }

    /// Whether a file that came to better others may take their place, except for reading it to its end. Everything
    /// is looked at anew: hours have gone by since the release was chosen.
    pub(super) async fn judge_wish(&self, new: &Candidate, wish: Wish) -> RuleResult<Verdict> {
        // The episodes it was taken for: of a season pack several.
        let pack = ar_import::dub_pack_items(&self.db, new.download_id)?;
        let meant = if pack.is_empty() {
            let own = "SELECT item_id FROM download WHERE id = ?1";
            vec![self.db.read()?.query_row(own, [new.download_id], |r| r.get(0))?]
        } else {
            pack.clone()
        };
        let refuse = |why: String| Ok(Verdict::Refuse(why));
        let mut there = Vec::new();
        for item in &new.item_ids {
            there.extend(self.media_of_item(*item)?);
        }
        if there.is_empty() {
            // An episode of a pack that has no file: nothing is replaced, and anything is better.
            return Ok(Verdict::Take { keep_replaced: false });
        }
        if wish == Wish::Words && !self.streaming.settings().get_bool("nightly.words") {
            return Ok(Verdict::NotWanted);
        }
        for old in &there {
            let wanted = match wish {
                Wish::Reported => self.is_to_be_replaced(old.item_id)?,
                _ => self.is_free(old)? && !self.lifecycle.everybody_has_watched(old.item_id)?,
            };
            if !wanted {
                return Ok(Verdict::NotWanted);
            }
        }
        let facts = match self.streaming.probe_file(&new.source).await {
            Ok(facts) => facts,
            Err(e) if e.is_not_about_the_file() => return Err(e.into()),
            Err(e) => return refuse(format!("The new file cannot be read ({e}).")),
        };
        let Some(video) = facts.video() else { return refuse("The new file has no picture.".into()) };
        let quality = new.quality.as_deref().unwrap_or("");
        let qualities = self.qualities_of(there[0].title_id)?;
        let rank = |q: &str| qualities.iter().position(|known| known == q);
        let Some(is) = rank(quality) else { return refuse("Its quality is not in the quality profile.".into()) };
        let lines = condition::size_of(video);
        if let Some(named) = lines_named(quality)
            && lines < named
        {
            return refuse(format!("Its picture has {lines} lines, its name says {named}."));
        }
        let dubs = self.dub_languages(there[0].title_id)?;
        // The name does not count here: the file is at hand.
        let brings = dub_of(Some(&facts), None, &dubs);
        for old in &there {
            let has = dub_of(old.facts.as_ref(), old.release_name.as_deref(), &dubs);
            if wish == Wish::Codec {
                if !is_av1(old) {
                    return Ok(Verdict::NotWanted);
                }
                if !matches!(video.codec.as_str(), "h264" | "hevc") {
                    return refuse("Its picture is not in H.265 or H.264, whatever its name says.".into());
                }
            }
            let for_this = meant.contains(&old.item_id);
            if (!for_this || matches!(wish, Wish::Words | Wish::Quality | Wish::Group))
                && self.is_av1_for_another(old, &facts, wish != Wish::Words)?
            {
                return if for_this { refuse(AV1_FOR_ANOTHER.into()) } else { Ok(Verdict::NotWanted) };
            }
            if wish == Wish::Dub && meant.contains(&old.item_id) {
                if has == Dub::Has {
                    return Ok(Verdict::NotWanted);
                }
                if brings != Dub::Has {
                    return refuse("Its sound tracks have no dub, whatever its name says.".into());
                }
            } else if let Some(was) = old.quality.as_deref().and_then(rank)
                && is > was
            {
                return refuse(format!(
                    "Its quality {quality} comes after {} in the quality profile.",
                    old.quality.as_deref().unwrap_or("")
                ));
            }
            // What the pack was not taken for stays, unless it is better in quality and has both sounds too.
            if !pack.is_empty() && brings != Dub::Has {
                return Ok(Verdict::NotWanted);
            }
            if has == Dub::Has && brings != Dub::Has && self.indexers.wants_dub(old.title_id)? {
                return refuse("It has no dub, and the file there has one.".into());
            }
            if let Some(code) = self.missing_sound(old, &facts)? {
                let name = ar_parser::language::language_name(&code);
                return refuse(format!("It has no sound in {name}, which the file there has."));
            }
            let Some(before) = &old.facts else { continue };
            // A file that was reported may be another movie, or have too much in it: what the title says counts then.
            let minutes = old.minutes.filter(|m| wish == Wish::Reported && *m > 0).map(|m| m as f64 * 60.0);
            let long = minutes.map_or(before.duration, |m| m.min(before.duration));
            if facts.duration < long * AS_LONG {
                return refuse(match long < before.duration {
                    true => format!("It has {} minutes, and it should have {}.", clock(facts.duration), clock(long)),
                    false => format!(
                        "It has {} minutes, the file there has {}.",
                        clock(facts.duration),
                        clock(before.duration)
                    ),
                });
            }
            if before.subtitles().next().is_some()
                && facts.subtitles().next().is_none()
                && !ar_import::has_subtitles_beside(&new.source)
            {
                return refuse("It has no subtitles, and the file there has some.".into());
            }
        }
        Ok(Verdict::Take { keep_replaced: true })
    }

    /// Whether a file in AV1 came for one in another codec, which only the dub or a report is a reason for. `low_may`: one of fewer
    /// than 720 lines may give way to AV1 with more.
    pub(super) fn is_av1_for_another(&self, old: &Media, new: &MediaFacts, low_may: bool) -> RuleResult<bool> {
        let Some(new) = new.video().filter(|video| video.codec == "av1") else { return Ok(false) };
        Ok(old.facts.is_some()
            && !is_av1(old)
            && !(low_may && lines_there(old) < 720 && condition::size_of(new) >= 720)
            && !self.indexers.wants_av1(old.title_id)?)
    }

    fn proofs(&self, download_id: i64) -> RuleResult<BTreeMap<String, String>> {
        let kept: Option<String> =
            self.db.read()?.query_row("SELECT proof FROM download WHERE id = ?1", [download_id], |r| r.get(0))?;
        Ok(kept.and_then(|k| serde_json::from_str(&k).ok()).unwrap_or_default())
    }

    /// What reading a file to its end said: empty when nothing was wrong, none when it was not read yet.
    pub(super) fn proof_of_wish(&self, download_id: i64, path: &Path) -> RuleResult<Option<String>> {
        Ok(self.proofs(download_id)?.remove(path.to_string_lossy().as_ref()))
    }

    /// Read the files of a download of the night to their end, and let its import go on.
    pub(super) async fn prove_wish(
        &self,
        download_id: i64,
        files: &[(PathBuf, Vec<i64>)],
        given_up: Option<&str>,
    ) -> RuleResult<usize> {
        let waits = || -> RuleResult<bool> {
            let sql = "SELECT EXISTS(SELECT 1 FROM download WHERE id = ?1 AND state = 'importing')";
            Ok(self.db.read()?.query_row(sql, [download_id], |r| r.get(0))?)
        };
        let mut wrong = 0;
        for (path, _) in files {
            if !waits()? || self.proof_of_wish(download_id, path)?.is_some() {
                continue;
            }
            let error = match given_up {
                Some(why) => Some(why.to_string()),
                None => self.streaming.read_to_end(path, None, &|_| {}).await?,
            };
            wrong += usize::from(error.is_some());
            let mut proofs = self.proofs(download_id)?;
            proofs.insert(path.to_string_lossy().into_owned(), error.unwrap_or_default());
            self.db.write().execute(
                "UPDATE download SET proof = ?1 WHERE id = ?2",
                params![serde_json::to_string(&proofs).unwrap_or_default(), download_id],
            )?;
        }
        if waits()? {
            self.jobs.enqueue(ar_import::JOB_IMPORT, json!({"downloadId": download_id}), 15)?;
        }
        Ok(wrong)
    }

    /// A person says that the file of an item is good enough, or takes that back.
    pub fn set_good_enough(&self, item_id: i64, enough: bool) -> RuleResult<()> {
        // With "Look again" it is looked for the next night.
        let sql = "UPDATE item SET good_enough = ?1, better_misses = 0 WHERE id = ?2";
        if self.db.write().execute(sql, params![enough, item_id])? == 0 {
            return Err(RuleError::NotFound("The item"));
        }
        Ok(())
    }

    /// A person put replaced files back (each with its item): nothing better is looked for, and no rule is against them.
    /// `undone`: it was the newer file that came again, and the search goes on as before.
    /// With `title_id` the search ends for every file of the title.
    pub fn is_put_back(&self, files: &[(i64, i64)], title_id: Option<i64>, undone: bool) -> RuleResult<()> {
        for (media_file_id, item_id) in files {
            self.set_good_enough(*item_id, !undone)?;
            let sql = "SELECT EXISTS(SELECT 1 FROM file_case WHERE media_file_id = ?1 AND state != 'kept')";
            let had_case: bool = self.db.read()?.query_row(sql, [media_file_id], |r| r.get(0))?;
            if had_case {
                self.keep(*media_file_id)?;
            }
        }
        if let Some(title_id) = title_id {
            self.db.write().execute(
                "UPDATE item SET good_enough = 1 WHERE title_id = ?1
                    AND EXISTS (SELECT 1 FROM media_file f WHERE f.item_id = item.id AND f.deleted_at IS NULL)",
                [title_id],
            )?;
        }
        Ok(())
    }

    // ----- the report ----------------------------------------------------------------------------

    /// The nights that are kept, the newest first.
    pub fn nights(&self) -> RuleResult<Vec<Night>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT r.id, r.started_at, r.finished_at, r.ended, count(i.item_id),
                    count(i.item_id) FILTER (WHERE i.state IN ('found', 'nothing')),
                    count(i.item_id) FILTER (WHERE i.state = 'found'),
                    count(i.item_id) FILTER (WHERE i.state = 'not_reached' OR i.state = 'planned' AND r.finished_at IS NOT NULL),
                    (SELECT count(DISTINCT f.download_id) FROM night_failed f WHERE f.run_id = r.id), r.most, r.most_why
               FROM night_run r LEFT JOIN night_item i ON i.run_id = r.id GROUP BY r.id ORDER BY r.id DESC",
        )?;
        Ok(stmt
            .query_map([], |r| {
                Ok(Night {
                    id: r.get(0)?,
                    started_at: r.get(1)?,
                    finished_at: r.get(2)?,
                    ended: r.get(3)?,
                    planned: r.get(4)?,
                    looked: r.get(5)?,
                    found: r.get(6)?,
                    not_reached: r.get(7)?,
                    failed: r.get(8)?,
                    most: r.get(9)?,
                    most_why: r.get(10)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// What a night looked for: what was found first, then the rest in the order it was looked for, and last what was not reached.
    pub fn night_items(&self, run: i64) -> RuleResult<Vec<NightItem>> {
        let mut items = self.rows(
            "n.run_id = ?1 ORDER BY n.state != 'found',
                    NOT EXISTS (SELECT 1 FROM night_failed f WHERE f.run_id = n.run_id AND f.item_id = n.item_id),
                    n.state = 'not_reached', n.place LIMIT 1000",
            [run],
        )?;
        let mut failed = self.failures(run)?;
        for item in &mut items {
            item.failed = failed.remove(&item.item_id).unwrap_or_default();
        }
        Ok(items)
    }

    fn rows(&self, which: &str, of: impl rusqlite::Params) -> RuleResult<Vec<NightItem>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT i.id, t.id, t.name, i.kind, i.season_number, i.episode_number, i.name, n.why,
                    CASE WHEN n.state != 'found' THEN n.state
                         WHEN p.refused IS NOT NULL THEN 'refused'
                         WHEN d.state = 'imported' THEN 'here'
                         WHEN d.state IN ('failed', 'cancelled') THEN 'refused'
                         ELSE 'coming' END,
                    CASE WHEN n.state = 'found' THEN coalesce(p.refused, d.error, iif(d.state IN ('failed', 'cancelled'), NULL, n.detail))
                         ELSE n.detail END, d.name, i.good_enough
               FROM night_item n JOIN item i ON i.id = n.item_id JOIN title t ON t.id = i.title_id
               LEFT JOIN download d ON d.id = n.download_id
               LEFT JOIN pack_item p ON p.download_id = n.download_id AND p.item_id = n.item_id
              WHERE {which}"
        ))?;
        Ok(stmt
            .query_map(of, |r| {
                Ok(NightItem {
                    item_id: r.get(0)?,
                    title_id: r.get(1)?,
                    title_name: r.get(2)?,
                    kind: r.get(3)?,
                    season: r.get(4)?,
                    episode: r.get(5)?,
                    name: r.get(6)?,
                    why: r.get(7)?,
                    state: r.get(8)?,
                    detail: r.get(9)?,
                    release: r.get(10)?,
                    good_enough: r.get(11)?,
                    failed: Vec::new(),
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sounds(marks: &[(&str, &str)]) -> MediaFacts {
        let streams = marks.iter().map(|(language, title)| ar_stream::facts::Stream {
            kind: "audio".into(),
            codec: "aac".into(),
            title: Some(title.to_string()),
            language: Some(language.to_string()).filter(|l| !l.is_empty()),
            ..Default::default()
        });
        MediaFacts { container: "matroska,webm".into(), streams: streams.collect(), ..Default::default() }
    }

    fn english() -> DubLanguages {
        DubLanguages { taken: Some(vec!["en".into()]), original: Some("ja".into()) }
    }

    #[test]
    fn the_tracks_say_whether_there_is_a_dub_and_the_name_only_when_they_do_not() {
        let dub = |marks: &[(&str, &str)], name: &str| dub_of(Some(&sounds(marks)), Some(name), &english());
        assert_eq!(dub(&[("jpn", ""), ("eng", "")], "Show.S01E01-ONE"), Dub::Has);
        assert_eq!(dub(&[("jpn", "")], "Show.S01E01.Dual-Audio-ONE"), Dub::Lacks, "the name does not make a dub");
        assert_eq!(dub(&[("jpn", ""), ("eng", "Commentary")], "Show.S01E01-ONE"), Dub::Lacks);
        assert_eq!(dub(&[("jpn", ""), ("ger", "")], "Show.S01E01-ONE"), Dub::Lacks, "not a language that is taken");
        assert_eq!(dub(&[("", ""), ("", "")], "Show.S01E01-ONE"), Dub::Unknown);
        assert_eq!(dub(&[("", ""), ("", "")], "Show.S01E01.Dual-Audio-ONE"), Dub::Has);
        assert_eq!(dub_of(None, Some("Show.S01E01-ONE"), &english()), Dub::Unknown);
    }

    #[test]
    fn a_title_made_in_the_language_that_is_taken_waits_for_no_dub() {
        let of = |taken: Option<&[&str]>, original: &str| DubLanguages {
            taken: taken.map(|t| t.iter().map(|s| s.to_string()).collect()),
            original: Some(original.into()),
        };
        assert!(english().any());
        assert!(!of(Some(&["en"]), "en").any());
        assert!(of(Some(&["en", "de"]), "en").any());
        assert!(of(None, "en").any());
    }

    #[test]
    fn a_night_begins_once_for_a_day_and_some_hours_late_at_most() {
        let of = |time: &str, hour: i64| night_of(&time.parse().unwrap(), hour);
        assert_eq!(of("2026-05-02T01:59:00", 2), None);
        assert_eq!(of("2026-05-02T02:00:00", 2).as_deref(), Some("2026-05-02"));
        assert_eq!(of("2026-05-02T07:59:00", 2).as_deref(), Some("2026-05-02"));
        assert_eq!(of("2026-05-02T08:00:00", 2), None);
        // One that begins before midnight is the same night after it.
        assert_eq!(of("2026-05-01T23:10:00", 23).as_deref(), Some("2026-05-01"));
        assert_eq!(of("2026-05-02T03:10:00", 23).as_deref(), Some("2026-05-01"));
        assert_eq!(of("2026-05-02T12:00:00", 23), None);
    }

    #[test]
    fn a_file_with_nothing_better_waits_7_then_14_then_30_nights() {
        let (day, hour) = (86_400, 3600);
        let begin = 1_000 * day;
        // It was looked for five hours after the night began, and this one begins so many days later.
        let due = |misses: i64, days: i64| is_due(misses, begin + 5 * hour, begin + days * day);
        assert!(due(0, 1), "what was never looked for in vain is looked for every night");
        for (misses, nights) in [(1, 7), (2, 14), (3, 30), (4, 30), (90, 30)] {
            assert!(!due(misses, nights - 1) && due(misses, nights), "{misses} {nights}");
        }
    }

    #[test]
    fn a_quality_says_its_lines() {
        assert_eq!(lines_named("WEB-1080p"), Some(1080));
        assert_eq!(lines_named("Remux-2160p"), Some(2160));
        assert_eq!(lines_named("SDTV-576p"), Some(480));
        assert_eq!(lines_named("DVD"), None);
    }
}
