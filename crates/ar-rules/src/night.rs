//! The search of the night, and whether what it brought may take the place of a file (docs/nightly-search.md).

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use ar_indexers::SearchOutcome;
use ar_indexers::night::{Bettered, Wish, says_both};

use super::*;

/// Goes on with the search of the night, and begins it when it is time. On a schedule.
pub const JOB_NIGHT: &str = "night_search";

/// A night lasts so long at most: what was not reached goes first the next time.
const NIGHT_SECS: i64 = 6 * 3600;
/// One run of the job works so long, then the next one goes on.
const WORK_FOR: Duration = Duration::from_secs(270);
/// So many nights are kept.
const KEPT: i64 = 30;

/// The rows whose better release waits for "Go": of each item only the latest night that looked at it.
const WAITS: &str = "n.state = 'waits' AND n.run_id = (SELECT max(x.run_id) FROM night_item x
                                     WHERE x.item_id = n.item_id AND x.state != 'planned')";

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
    /// Better files that were found and wait for "Go".
    pub waits: i64,
}

/// What "Go" did.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Gone {
    /// So many better files are on their way.
    pub started: usize,
    /// So many come in the nights after: there is a limit, or somebody watches.
    pub later: usize,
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
    /// `missing`, `dub`, `words`, `quality` or `group`.
    pub why: String,
    /// `planned`, `nothing`, `skipped`, `waits` (for "Go"); of what was found `coming`, `here`, or `refused` when it did not come.
    pub state: String,
    pub detail: Option<String>,
    /// The release that was taken, or would be.
    pub release: Option<String>,
    pub good_enough: bool,
}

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
    /// The release that waits for "Go".
    release: Option<String>,
}

impl Row {
    fn why(state: &'static str, detail: impl Into<String>) -> Self {
        Row { state, detail: Some(detail.into()), ..Row::default() }
    }
}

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
        let all = self.all_media()?;
        let lacking = self.without_dub(&all)?;
        if lacking.is_empty() || self.goes_by_itself()? {
            return Ok(lacking);
        }
        let titles = self.titles_with_go()?;
        let may: HashSet<i64> = all.iter().filter(|m| titles.contains(&m.title_id)).map(|m| m.item_id).collect();
        Ok(lacking.into_iter().filter(|item| may.contains(item)).collect())
    }

    // ----- "Go" --------------------------------------------------------------------------------

    /// Whether files are replaced without a person's word. Once it is given it holds. Where it was never
    /// asked for, it is needed when there are files that AlphaReign did not fetch.
    pub fn goes_by_itself(&self) -> RuleResult<bool> {
        Ok(self.db.read()?.query_row(
            "SELECT coalesce((SELECT go FROM night_state WHERE id = 1),
                             NOT EXISTS (SELECT 1 FROM media_file f JOIN item i ON i.id = f.item_id
                                          WHERE f.deleted_at IS NULL
                                            AND NOT EXISTS (SELECT 1 FROM download d JOIN item x ON x.id = d.item_id
                                                             WHERE x.title_id = i.title_id AND d.state = 'imported')))",
            [],
            |r| r.get(0),
        )?)
    }

    /// The titles "Go" was said for alone.
    fn titles_with_go(&self) -> RuleResult<HashSet<i64>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare("SELECT id FROM title WHERE night_go = 1")?;
        Ok(stmt.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    fn may_replace_file_of(&self, item_id: i64) -> RuleResult<bool> {
        Ok(self.goes_by_itself()?
            || self.db.read()?.query_row(
                "SELECT t.night_go FROM title t JOIN item i ON i.title_id = t.id WHERE i.id = ?1",
                [item_id],
                |r| r.get(0),
            )?)
    }

    /// Whether a file came by a download of the night for something missing, is for others that have a file, and
    /// the night only looks as yet.
    pub(super) fn only_looked_at(&self, new: &Candidate) -> RuleResult<bool> {
        let of_night: bool = self.db.read()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM night_item WHERE download_id = ?1)",
            [new.download_id],
            |r| r.get(0),
        )?;
        if !of_night {
            return Ok(false);
        }
        for item in &new.item_ids {
            if self.media_of_item(*item)?.is_none() || self.may_replace_file_of(*item)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The rows that wait for "Go", with what their file lacks now: run, item, title. A file that is right by now, or
    /// that something else comes for, waits no more.
    fn waiting(&self) -> RuleResult<Vec<(i64, i64, i64, Wish)>> {
        let rows: Vec<(i64, i64, i64)> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(&format!(
                "SELECT n.run_id, n.item_id, i.title_id FROM night_item n JOIN item i ON i.id = n.item_id
                  WHERE {WAITS} ORDER BY n.run_id DESC, n.place"
            ))?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?
        };
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        let lacking: HashMap<i64, Wish> = self.files_to_better()?.into_iter().collect();
        Ok(rows.into_iter().filter_map(|(run, item, title)| Some((run, item, title, *lacking.get(&item)?))).collect())
    }

    /// What waits for "Go", of every night.
    pub fn waiting_items(&self) -> RuleResult<Vec<NightItem>> {
        let waiting: HashSet<i64> = self.waiting()?.into_iter().map(|(_, item, ..)| item).collect();
        if waiting.is_empty() {
            return Ok(Vec::new());
        }
        let mut items =
            self.rows(&format!("{WAITS} ORDER BY t.sort_name, t.id, i.season_number, i.episode_number"), [])?;
        items.retain(|item| waiting.contains(&item.item_id));
        Ok(items)
    }

    /// A person says "Go", for everything or for one title: what was found for it is fetched, as many as one night may
    /// bring, and from now on the night goes ahead by itself there.
    pub fn go(&self, title_id: Option<i64>) -> RuleResult<Gone> {
        // Two at once would fetch two releases for one file.
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|p| p.into_inner());
        match title_id {
            Some(title) => {
                if self.db.write().execute("UPDATE title SET night_go = 1 WHERE id = ?1", [title])? == 0 {
                    return Err(RuleError::NotFound("The title"));
                }
            }
            None => {
                let sql = "INSERT INTO night_state (id, go) VALUES (1, 1) ON CONFLICT (id) DO UPDATE SET go = 1";
                self.db.write().execute(sql, [])?;
            }
        }
        let most = self.most_files();
        let mut gone = Gone { started: 0, later: 0 };
        for (run, item, title, wish) in self.waiting()? {
            if title_id.is_some_and(|only| only != title) {
                continue;
            }
            let later = if gone.started as i64 >= most {
                Some(enough_for_one_night(most))
            } else if self.lifecycle.is_item_active(item) {
                Some(WATCHED_NOW.to_string())
            } else {
                None
            };
            let (state, detail, download) = match later {
                Some(why) => {
                    gone.later += 1;
                    ("skipped", Some(why), None)
                }
                None => match self.indexers.take_better(item, wish, self.has_wanted_dub(item)?)? {
                    Some(SearchOutcome::Grabbed { download_id, .. }) => {
                        gone.started += 1;
                        ("found", None, Some(download_id))
                    }
                    _ => {
                        gone.later += 1;
                        (
                            "nothing",
                            Some("The release cannot be taken any more. Another is looked for the next night.".into()),
                            None,
                        )
                    }
                },
            };
            let conn = self.db.write();
            conn.execute(
                "UPDATE night_item SET state = ?1, detail = ?2, download_id = ?3 WHERE run_id = ?4 AND item_id = ?5",
                params![state, detail, download, run, item],
            )?;
            if download.is_none() {
                // It goes first the next night.
                conn.execute("UPDATE item SET night_at = NULL WHERE id = ?1", [item])?;
            }
        }
        tracing::info!(title = title_id, gone.started, gone.later, "the night search may replace files");
        Ok(gone)
    }

    fn most_files(&self) -> i64 {
        self.streaming.settings().get_int("nightly.most_files")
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

    /// Whether the file of an item has the dub its title wants.
    fn has_wanted_dub(&self, item_id: i64) -> RuleResult<bool> {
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

    /// The files that lack something, each with the first thing it lacks.
    fn files_to_better(&self) -> RuleResult<Vec<(i64, Wish)>> {
        let all = self.all_media()?;
        let mut found: Vec<(i64, Wish)> = Vec::new();
        let dubs = self.without_dub(&all)?.into_iter().map(|id| (id, Wish::Dub));
        let by_words = self.streaming.settings().get_bool("nightly.words");
        let words = if by_words { self.indexers.words_candidates()? } else { Vec::new() };
        let words = words.into_iter().map(|id| (id, Wish::Words));
        let better = self.indexers.upgrade_candidates(i64::MAX)?.into_iter().map(|id| (id, Wish::Quality));
        let group = self.indexers.group_upgrade_candidates(usize::MAX)?.into_iter().map(|id| (id, Wish::Group));
        let mut seen = HashSet::new();
        let by_item: HashMap<i64, &Media> = all.iter().map(|m| (m.item_id, m)).collect();
        for (item_id, wish) in dubs.chain(words).chain(better).chain(group) {
            let Some(media) = by_item.get(&item_id) else { continue };
            if seen.insert(item_id) && self.is_free(media)? && self.indexers.may_better(item_id)?.is_none() {
                found.push((item_id, wish));
            }
        }
        Ok(found)
    }

    // ----- the night ---------------------------------------------------------------------------

    /// One run of the job: begin the night when it is time, and go on with it for some minutes.
    pub async fn night_work(&self) -> RuleResult<Looked> {
        let clock = chrono::Local::now();
        if self.night_now()?.is_none() && !self.begin_if_due(&clock.naive_local())? {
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
        // What aired or came out since the last look is asked for first.
        self.lifecycle.top_up_all(None)?;
        // The first night decides whether files wait for a person's word.
        let go = self.goes_by_itself()?;
        self.db.write().execute("INSERT OR IGNORE INTO night_state (id, go) VALUES (1, ?1)", [go])?;
        let last: HashMap<i64, i64> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare("SELECT id, night_at FROM item WHERE night_at IS NOT NULL")?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?
        };
        let waited = |id: &i64| last.get(id).copied().unwrap_or(0);
        let mut missing: Vec<i64> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare("SELECT id FROM item WHERE state IN ('wanted', 'unavailable') ORDER BY id")?;
            stmt.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        missing.sort_by_key(waited);
        let mut files =
            if self.streaming.settings().get_bool("nightly.files") { self.files_to_better()? } else { Vec::new() };
        // What was not reached the last time goes first, whatever it lacks.
        files.sort_by_key(|(id, _)| waited(id));
        let (mut missing, mut files) = (missing.into_iter().peekable(), files.into_iter().peekable());
        let mut plan: Vec<(i64, &str)> = Vec::new();
        while missing.peek().is_some() || files.peek().is_some() {
            plan.extend(missing.by_ref().take(2).map(|id| (id, "missing")));
            plan.extend(files.by_ref().take(1).map(|(id, wish)| (id, wish.as_str())));
        }
        let mut conn = self.db.write();
        let tx = conn.transaction()?;
        tx.execute("INSERT INTO night_run (day, started_at) VALUES (?1, ?2)", params![day, now()])?;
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

    /// Go on with the night until `until`, or until it is over.
    pub async fn go_on(&self, until: Instant) -> RuleResult<Looked> {
        let mut done = Looked::default();
        let Some((run, since)) = self.night_now()? else { return Ok(Looked { over: true, ..done }) };
        let indexers = self.indexers.at_night(since);
        loop {
            let next: Option<(i64, String)> = self
                .db
                .read()?
                .query_row(
                    "SELECT item_id, why FROM night_item WHERE run_id = ?1 AND state = 'planned' ORDER BY place LIMIT 1",
                    [run],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let ended = match next {
                None => Some("done"),
                Some(_) if now() >= since + NIGHT_SECS => Some("time"),
                Some(_) => indexers.why_nobody_can_be_asked()?,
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
            let row = match self.look_for(&indexers, run, item, &why).await {
                Ok(row) => row,
                Err(error) => {
                    tracing::warn!(item, %error, "a search of the night failed");
                    Row::why("skipped", format!("The search failed: {error}"))
                }
            };
            done.looked += 1;
            done.found += usize::from(row.state == "found");
            let conn = self.db.write();
            conn.execute(
                "UPDATE night_item SET state = ?1, detail = ?2, download_id = ?3, release = ?4, at = ?5
                  WHERE run_id = ?6 AND item_id = ?7",
                params![row.state, row.detail, row.download, row.release, now(), run, item],
            )?;
            conn.execute("UPDATE item SET night_at = ?1 WHERE id = ?2", params![now(), item])?;
            drop(conn);
            if Instant::now() >= until {
                return Ok(done);
            }
        }
    }

    /// Look for one thing: what its row says then.
    async fn look_for(&self, indexers: &Indexers, run: i64, item: i64, why: &str) -> RuleResult<Row> {
        let outcome = match Wish::of(why) {
            None => indexers.search_missing(item).await?.map(Bettered::Taken),
            Some(wish) => {
                let (most, go) = (self.most_files(), self.may_replace_file_of(item)?);
                let came: i64 = self.db.read()?.query_row(
                    "SELECT count(*) FROM night_item WHERE run_id = ?1 AND state = 'found' AND why != 'missing'",
                    [run],
                    |r| r.get(0),
                )?;
                // Only looking changes nothing, so neither matters then.
                if go && came >= most {
                    return Ok(Row::why("skipped", enough_for_one_night(most)));
                }
                if go && self.lifecycle.is_item_active(item) {
                    return Ok(Row::why("skipped", WATCHED_NOW));
                }
                indexers.search_better(item, wish, self.has_wanted_dub(item)?, go).await?
            }
        };
        Ok(match outcome {
            Ok(Bettered::Taken(SearchOutcome::Grabbed { download_id, .. })) => {
                Row { state: "found", download: Some(download_id), ..Row::default() }
            }
            Ok(Bettered::Taken(_)) => {
                Row::why("skipped", "It was found or given up meanwhile, or comes with another download.")
            }
            Ok(Bettered::Found(release)) => Row { state: "waits", release: Some(release), ..Row::default() },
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
        let own_item: i64 =
            self.db.read()?.query_row("SELECT item_id FROM download WHERE id = ?1", [new.download_id], |r| r.get(0))?;
        let refuse = |why: String| Ok(Verdict::Refuse(why));
        let mut there = Vec::new();
        for item in &new.item_ids {
            there.extend(self.media_of_item(*item)?);
        }
        if there.is_empty() {
            // Another episode of a pack, which has no file.
            return Ok(Verdict::Take { keep_replaced: false });
        }
        if wish == Wish::Words && !self.streaming.settings().get_bool("nightly.words") {
            return Ok(Verdict::NotWanted);
        }
        for old in &there {
            if !self.is_free(old)? || self.lifecycle.everybody_has_watched(old.item_id)? {
                return Ok(Verdict::NotWanted);
            }
        }
        let facts = match self.streaming.probe_file(&new.source).await {
            Ok(facts) => facts,
            Err(e @ ar_stream::Error::Tool(_)) => return Err(e.into()),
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
            if wish == Wish::Dub && old.item_id == own_item {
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
            if has == Dub::Has && brings != Dub::Has && self.indexers.wants_dub(old.title_id)? {
                return refuse("It has no dub, and the file there has one.".into());
            }
            if let Some(code) = self.missing_sound(old, &facts)? {
                let name = ar_parser::language::language_name(&code);
                return refuse(format!("It has no sound in {name}, which the file there has."));
            }
            let Some(before) = &old.facts else { continue };
            if facts.duration < before.duration * AS_LONG {
                return refuse(format!(
                    "It has {} minutes, the file there has {}.",
                    clock(facts.duration),
                    clock(before.duration)
                ));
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
        let sql = "UPDATE item SET good_enough = ?1 WHERE id = ?2";
        if self.db.write().execute(sql, params![enough, item_id])? == 0 {
            return Err(RuleError::NotFound("The item"));
        }
        Ok(())
    }

    // ----- the report ----------------------------------------------------------------------------

    /// The nights that are kept, the newest first.
    pub fn nights(&self) -> RuleResult<Vec<Night>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT r.id, r.started_at, r.finished_at, r.ended, count(i.item_id),
                    count(i.item_id) FILTER (WHERE i.state IN ('found', 'nothing', 'waits')),
                    count(i.item_id) FILTER (WHERE i.state = 'found'),
                    count(i.item_id) FILTER (WHERE i.state = 'waits')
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
                    waits: r.get(7)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// What a night looked for: what was found first, then the rest in the order it was looked for.
    pub fn night_items(&self, run: i64) -> RuleResult<Vec<NightItem>> {
        self.rows("n.run_id = ?1 ORDER BY n.state != 'found', n.state != 'waits', n.place LIMIT 1000", [run])
    }

    fn rows(&self, which: &str, of: impl rusqlite::Params) -> RuleResult<Vec<NightItem>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT i.id, t.id, t.name, i.kind, i.season_number, i.episode_number, i.name, n.why,
                    CASE WHEN n.state != 'found' THEN n.state
                         WHEN d.state = 'imported' THEN 'here'
                         WHEN d.state IN ('failed', 'cancelled') THEN 'refused'
                         ELSE 'coming' END,
                    CASE WHEN n.state = 'found' THEN d.error ELSE n.detail END, coalesce(d.name, n.release), i.good_enough
               FROM night_item n JOIN item i ON i.id = n.item_id JOIN title t ON t.id = i.title_id
               LEFT JOIN download d ON d.id = n.download_id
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
    fn a_quality_says_its_lines() {
        assert_eq!(lines_named("WEB-1080p"), Some(1080));
        assert_eq!(lines_named("Remux-2160p"), Some(2160));
        assert_eq!(lines_named("SDTV-576p"), Some(480));
        assert_eq!(lines_named("DVD"), None);
    }
}
