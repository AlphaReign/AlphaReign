//! Rules for files that are not wanted (docs/streaming/file-rules.md).
//!
//! A rule asks one question about a file ([`condition`]) and says what happens when it holds: the file
//! is only marked, a version of it is made, or another release is looked for. It looks at every file
//! that comes by a download. Files that were there before are only counted, until somebody presses the
//! button of the rule. What became of a file is its case.
//!
//! - The file that is there stays until another one is here that no rule speaks against, has at least
//!   its size of picture and its place in the quality profile, and was read to its end without an error.
//!   Then it is set aside for 30 days, not deleted.
//! - A release a person chose by hand, a file they want to keep, and a title they took out of the rules
//!   are left alone.

pub mod condition;

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use ar_db::rusqlite::{self, OptionalExtension, params};
use ar_db::{Db, DbError, now};
use ar_import::{Candidate, Verdict};
use ar_indexers::{BlocklistChoice, IndexerError, Indexers, SearchOutcome};
use ar_jobs::Jobs;
use ar_lifecycle::{Lifecycle, LifecycleError};
use ar_stream::Streaming;
use ar_stream::facts::MediaFacts;
use serde::{Deserialize, Serialize};
use serde_json::json;

/// Looks at new files, goes on with the open cases. On a schedule, and after each import.
pub const JOB_RULES: &str = "file_rules";
/// Reads the new file of a download to its end, then imports it: `{"downloadId", "path"}`.
pub const JOB_PROVE: &str = "prove_replacement";

/// So many releases may come for one file. When none was right, no more are downloaded.
pub const MOST_TRIES: i64 = 3;
/// Without another release after so long, a version is made, so that the file can be watched everywhere.
pub const VERSION_AFTER_SECS: i64 = 7 * 86_400;
/// How many cases one run of the job searches for, and how many of their downloads there are at once.
const SEARCHES_A_RUN: i64 = 3;
const DOWNLOADS_AT_ONCE: i64 = 2;
/// Files listed for one rule; the count says how many there are.
const SHOWN: usize = 200;
/// The state of a case that is not over.
const OPEN: &str = "('marked', 'converting', 'searching', 'downloading', 'given_up')";

#[derive(Debug, thiserror::Error)]
pub enum RuleError {
    #[error(transparent)]
    Db(#[from] DbError),
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Indexer(#[from] IndexerError),
    #[error(transparent)]
    Lifecycle(#[from] LifecycleError),
    #[error(transparent)]
    Stream(#[from] ar_stream::Error),
    #[error("{0} was not found")]
    NotFound(&'static str),
    #[error("{0}")]
    Invalid(String),
}

pub type RuleResult<T> = Result<T, RuleError>;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Rule {
    pub id: i64,
    pub name: String,
    /// It came with AlphaReign: its name and its question stay as they are.
    pub ready_made: bool,
    pub condition: String,
    pub value: String,
    /// mark, convert or replace.
    pub action: String,
    /// What a version is made with; none: the first profile there is.
    pub profile_id: Option<i64>,
    /// The libraries it is for; none listed: all.
    pub library_ids: Vec<i64>,
    pub enabled: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleInput {
    pub name: String,
    pub condition: String,
    #[serde(default)]
    pub value: String,
    pub action: String,
    #[serde(default)]
    pub profile_id: Option<i64>,
    #[serde(default)]
    pub library_ids: Vec<i64>,
    #[serde(default)]
    pub enabled: bool,
}

/// The files that are there now and that a rule would meet.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Found {
    pub rule_id: i64,
    /// Not taken up yet: what the button is for.
    pub files: usize,
    pub bytes: i64,
    /// Left alone: chosen by hand, kept, or of a title without rules.
    pub left_alone: usize,
    /// Files in its libraries nobody has read yet, so they are not counted.
    pub unread: usize,
    pub list: Vec<FoundFile>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FoundFile {
    pub media_file_id: i64,
    pub title_id: i64,
    pub title_name: String,
    pub season_number: Option<i64>,
    pub episode_number: Option<i64>,
    pub quality: Option<String>,
    pub bytes: i64,
    pub found: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Case {
    pub media_file_id: i64,
    pub item_id: i64,
    pub title_id: i64,
    pub title_name: String,
    pub season_number: Option<i64>,
    pub episode_number: Option<i64>,
    pub rule_id: Option<i64>,
    pub rule_name: String,
    pub state: String,
    pub found: String,
    pub note: Option<String>,
    pub since: i64,
    pub updated_at: i64,
    pub next_search_at: Option<i64>,
    pub tries: i64,
    /// The release on its way.
    pub release: Option<String>,
    /// The version a rule asked for: waiting, making, ready, left or failed, and why.
    pub version_state: Option<String>,
    pub version_reason: Option<String>,
}

/// A media file with what the rules need to know of it.
struct Media {
    id: i64,
    item_id: i64,
    library_id: i64,
    title_id: i64,
    path: String,
    bytes: i64,
    release_name: Option<String>,
    quality: Option<String>,
    minutes: Option<i64>,
    title_name: String,
    season: Option<i64>,
    episode: Option<i64>,
    /// The title has no rules, or a person chose this release.
    exempt: bool,
    title_off: bool,
    case: Option<String>,
    facts: Option<MediaFacts>,
}

const MEDIA: &str = "SELECT f.id, f.item_id, f.library_id, i.title_id, f.path, f.size_bytes, f.release_name, f.quality,
           coalesce(i.runtime_minutes, t.runtime_minutes), t.name, coalesce(i.alt_season, i.season_number),
           coalesce(i.alt_episode, i.episode_number),
           t.rules_off = 1 OR EXISTS (SELECT 1 FROM download d WHERE d.item_id = f.item_id AND d.by_hand = 1
                                        AND d.state = 'imported' AND d.name = f.release_name),
           (SELECT c.state FROM file_case c WHERE c.media_file_id = f.id),
           (SELECT x.facts FROM media_facts x WHERE x.media_file_id = f.id AND x.size_bytes = f.size_bytes),
           t.rules_off = 1
      FROM media_file f JOIN item i ON i.id = f.item_id JOIN title t ON t.id = i.title_id
     WHERE f.deleted_at IS NULL AND i.kind IN ('movie', 'episode')";

fn media(r: &rusqlite::Row<'_>) -> rusqlite::Result<Media> {
    Ok(Media {
        id: r.get(0)?,
        item_id: r.get(1)?,
        library_id: r.get(2)?,
        title_id: r.get(3)?,
        path: r.get(4)?,
        bytes: r.get(5)?,
        release_name: r.get(6)?,
        quality: r.get(7)?,
        minutes: r.get(8)?,
        title_name: r.get(9)?,
        season: r.get(10)?,
        episode: r.get(11)?,
        exempt: r.get(12)?,
        case: r.get(13)?,
        facts: r.get::<_, Option<String>>(14)?.and_then(|f| serde_json::from_str(&f).ok()),
        title_off: r.get(15)?,
    })
}

impl Rule {
    fn is_for(&self, library_id: i64) -> bool {
        self.library_ids.is_empty() || self.library_ids.contains(&library_id)
    }

    fn finds(&self, facts: &MediaFacts, bytes: i64, minutes: Option<i64>) -> Option<String> {
        condition::holds(&self.condition, &self.value, &condition::File { facts, bytes, minutes })
    }

    /// Of several rules that meet a file the one that does the most decides.
    fn weight(&self) -> u8 {
        match self.action.as_str() {
            "replace" => 2,
            "convert" => 1,
            _ => 0,
        }
    }
}

/// The rule that decides about a file, and what the file is.
fn strictest<'a>(
    rules: &'a [Rule],
    library_id: i64,
    facts: &MediaFacts,
    bytes: i64,
    minutes: Option<i64>,
) -> Option<(&'a Rule, String)> {
    let mut best: Option<(&Rule, String)> = None;
    for rule in rules.iter().filter(|r| r.is_for(library_id)) {
        if best.as_ref().is_none_or(|(b, _)| rule.weight() > b.weight())
            && let Some(found) = rule.finds(facts, bytes, minutes)
        {
            best = Some((rule, found));
        }
    }
    best
}

#[derive(Clone)]
pub struct FileRules {
    db: Db,
    jobs: Jobs,
    lifecycle: Lifecycle,
    indexers: Indexers,
    streaming: Streaming,
}

impl FileRules {
    pub fn new(db: Db, jobs: Jobs, lifecycle: Lifecycle, indexers: Indexers, streaming: Streaming) -> Self {
        Self { db, jobs, lifecycle, indexers, streaming }
    }

    // ----- the rules ---------------------------------------------------------------------------

    pub fn rules(&self) -> RuleResult<Vec<Rule>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT id, name, ready_made, condition, value, action, profile_id, libraries, enabled FROM file_rule
              ORDER BY ready_made DESC, id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Rule {
                id: r.get(0)?,
                name: r.get(1)?,
                ready_made: r.get(2)?,
                condition: r.get(3)?,
                value: r.get(4)?,
                action: r.get(5)?,
                profile_id: r.get(6)?,
                library_ids: serde_json::from_str(&r.get::<_, String>(7)?).unwrap_or_default(),
                enabled: r.get(8)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn rule(&self, id: i64) -> RuleResult<Rule> {
        self.rules()?.into_iter().find(|r| r.id == id).ok_or(RuleError::NotFound("The rule"))
    }

    fn rules_in_use(&self) -> RuleResult<Vec<Rule>> {
        Ok(self.rules()?.into_iter().filter(|r| r.enabled).collect())
    }

    /// Make a rule, or change one. A rule that asks something else, does something else or is switched
    /// off lets go of its open cases: what it did not do yet is not done, and the files are counted again.
    pub async fn save(&self, id: Option<i64>, input: &RuleInput) -> RuleResult<Rule> {
        let before = id.map(|id| self.rule(id)).transpose()?;
        let name = input.name.trim();
        let mut wanted = Rule {
            id: 0,
            name: name.into(),
            ready_made: false,
            condition: input.condition.clone(),
            value: input.value.trim().into(),
            action: input.action.clone(),
            profile_id: input.profile_id,
            library_ids: input.library_ids.clone(),
            enabled: input.enabled,
        };
        if let Some(b) = &before {
            (wanted.id, wanted.ready_made) = (b.id, b.ready_made);
            if b.ready_made {
                (wanted.name, wanted.condition, wanted.value) = (b.name.clone(), b.condition.clone(), b.value.clone());
            }
        }
        if wanted.name.is_empty() || wanted.name.chars().count() > 60 {
            return Err(RuleError::Invalid("Give the rule a name of up to 60 letters.".into()));
        }
        if !condition::is_valid(&wanted.condition, &wanted.value) {
            return Err(RuleError::Invalid("Choose what the rule is for, and a value it knows.".into()));
        }
        if !matches!(wanted.action.as_str(), "mark" | "convert" | "replace") {
            return Err(RuleError::Invalid("Choose what the rule does.".into()));
        }
        if wanted.action == "convert" && !condition::converting_helps(&wanted.condition) {
            return Err(RuleError::Invalid(
                "Converting does not help here: what is missing in the file would be missing in the version too."
                    .into(),
            ));
        }
        if let Some(profile) = wanted.profile_id
            && self.streaming.conversion_profile(profile).is_err()
        {
            return Err(RuleError::Invalid("The profile does not exist any more.".into()));
        }
        if self.rules()?.iter().any(|r| r.id != wanted.id && r.name.to_lowercase() == wanted.name.to_lowercase()) {
            return Err(RuleError::Invalid("Another rule has this name.".into()));
        }
        // What came before the rule is there already, and is only counted.
        if wanted.enabled && before.as_ref().is_none_or(|b| !b.enabled) {
            self.look_at_new_files().await?;
        }
        if let Some(b) = before.as_ref().filter(|b| b.enabled) {
            let same = |a: &Rule, b: &Rule| {
                (&a.condition, &a.value, &a.action, a.profile_id, &a.library_ids, a.enabled)
                    == (&b.condition, &b.value, &b.action, b.profile_id, &b.library_ids, b.enabled)
            };
            if !same(b, &wanted) {
                self.let_go(b)?;
            }
        }
        let libraries = serde_json::to_string(&wanted.library_ids).unwrap_or_else(|_| "[]".into());
        let conn = self.db.write();
        let saved = match before {
            Some(b) => {
                conn.execute(
                    "UPDATE file_rule SET name = ?1, condition = ?2, value = ?3, action = ?4, profile_id = ?5,
                            libraries = ?6, enabled = ?7 WHERE id = ?8",
                    params![
                        wanted.name,
                        wanted.condition,
                        wanted.value,
                        wanted.action,
                        wanted.profile_id,
                        libraries,
                        wanted.enabled,
                        b.id
                    ],
                )?;
                conn.execute("UPDATE file_case SET rule_name = ?1 WHERE rule_id = ?2", params![wanted.name, b.id])?;
                b.id
            }
            None => {
                conn.execute(
                    "INSERT INTO file_rule (name, condition, value, action, profile_id, libraries, enabled, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![
                        wanted.name,
                        wanted.condition,
                        wanted.value,
                        wanted.action,
                        wanted.profile_id,
                        libraries,
                        wanted.enabled,
                        now()
                    ],
                )?;
                conn.last_insert_rowid()
            }
        };
        drop(conn);
        self.rule(saved)
    }

    pub fn delete(&self, id: i64) -> RuleResult<()> {
        let rule = self.rule(id)?;
        if rule.ready_made {
            return Err(RuleError::Invalid("This rule came with AlphaReign. Switch it off instead.".into()));
        }
        self.let_go(&rule)?;
        self.db.write().execute("DELETE FROM file_rule WHERE id = ?1", [id])?;
        Ok(())
    }

    /// The open cases of a rule end, with what waits for them; its releases come off the blocklist.
    fn let_go(&self, rule: &Rule) -> RuleResult<()> {
        self.end_cases(&format!("rule_id = {}", rule.id))?;
        let choice = BlocklistChoice { reason: Some(rule.name.clone()), ..Default::default() };
        self.indexers.clear_blocklist(&choice)?;
        Ok(())
    }

    fn end_cases(&self, which: &str) -> RuleResult<()> {
        let open: Vec<(i64, i64, i64, String)> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(&format!(
                "SELECT id, media_file_id, item_id, state FROM file_case WHERE state IN {OPEN} AND {which}"
            ))?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect::<rusqlite::Result<_>>()?
        };
        for (id, file, item_id, state) in open {
            self.db.write().execute("DELETE FROM file_case WHERE id = ?1", [id])?;
            self.stop(file, item_id, &state)?;
        }
        Ok(())
    }

    /// What was under way for a case is not wanted any more.
    fn stop(&self, media_file_id: i64, item_id: i64, state: &str) -> RuleResult<()> {
        self.streaming.drop_for_rule(media_file_id)?;
        if state == "downloading" {
            self.jobs.enqueue(ar_lifecycle::JOB_CANCEL_DOWNLOAD, json!({"itemId": item_id}), 20)?;
        }
        Ok(())
    }

    // ----- the files that are there ------------------------------------------------------------

    fn all_media(&self) -> RuleResult<Vec<Media>> {
        let conn = self.db.read()?;
        let mut stmt =
            conn.prepare(&format!("{MEDIA} ORDER BY t.sort_name, i.season_number, i.episode_number, f.id"))?;
        Ok(stmt.query_map([], media)?.collect::<rusqlite::Result<_>>()?)
    }

    fn media_of(&self, media_file_id: i64) -> RuleResult<Option<Media>> {
        let conn = self.db.read()?;
        Ok(conn.query_row(&format!("{MEDIA} AND f.id = ?1"), [media_file_id], media).optional()?)
    }

    /// For each rule, also one that is off, the files it would meet. Changes nothing.
    pub fn count(&self) -> RuleResult<Vec<Found>> {
        let rules = self.rules()?;
        let mut out: Vec<Found> = rules.iter().map(|r| Found { rule_id: r.id, ..Default::default() }).collect();
        let mut seen: HashSet<(usize, i64, String)> = HashSet::new();
        for m in self.all_media()? {
            for (n, rule) in rules.iter().enumerate().filter(|(_, r)| r.is_for(m.library_id)) {
                let Some(facts) = &m.facts else {
                    out[n].unread += 1;
                    continue;
                };
                let Some(found) = rule.finds(facts, m.bytes, m.minutes) else { continue };
                // Two episodes in one file are one file.
                if !seen.insert((n, m.library_id, m.path.clone())) {
                    continue;
                }
                let out = &mut out[n];
                match m.case.as_deref() {
                    Some("kept") => out.left_alone += 1,
                    Some(_) => {}
                    None if m.exempt => out.left_alone += 1,
                    None => {
                        out.files += 1;
                        out.bytes += m.bytes;
                        if out.list.len() < SHOWN {
                            out.list.push(FoundFile {
                                media_file_id: m.id,
                                title_id: m.title_id,
                                title_name: m.title_name.clone(),
                                season_number: m.season,
                                episode_number: m.episode,
                                quality: m.quality.clone(),
                                bytes: m.bytes,
                                found,
                            });
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    /// The button: the rule does with the files that are there what it does with new ones. Returns how many.
    pub fn start_existing(&self, rule_id: i64) -> RuleResult<usize> {
        let rule = self.rule(rule_id)?;
        if !rule.enabled {
            return Err(RuleError::Invalid("Switch the rule on first.".into()));
        }
        let mut started = 0;
        for m in self.all_media()? {
            if m.case.is_some() || m.exempt || !rule.is_for(m.library_id) {
                continue;
            }
            if let Some(found) = m.facts.as_ref().and_then(|facts| rule.finds(facts, m.bytes, m.minutes)) {
                self.open_case(&m, &rule, &found)?;
                started += 1;
            }
        }
        if started > 0 {
            self.jobs.enqueue_unique(JOB_RULES, json!({}), 5)?;
        }
        Ok(started)
    }

    fn open_case(&self, m: &Media, rule: &Rule, found: &str) -> RuleResult<()> {
        let state = match rule.action.as_str() {
            "replace" => "searching",
            "convert" => "converting",
            _ => "marked",
        };
        let new = self.db.write().execute(
            "INSERT OR IGNORE INTO file_case
                    (media_file_id, item_id, rule_id, rule_name, state, found, since, updated_at, next_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, iif(?5 = 'searching', ?7, NULL))",
            params![m.id, m.item_id, rule.id, rule.name, state, found, now()],
        )?;
        if new == 0 {
            return Ok(());
        }
        match state {
            "searching" => {
                if let Some(release) = &m.release_name {
                    self.indexers.block_by_rule(m.item_id, release, &format!("{}: {found}", rule.name))?;
                }
            }
            "converting" => self.make_version(m.id, rule)?,
            _ => {}
        }
        let what = match state {
            "searching" => "Another release is looked for; this file stays until then.",
            "converting" => "A version is made that plays everywhere.",
            _ => "It is only marked.",
        };
        let of = match (m.season, m.episode) {
            (Some(season), Some(episode)) => format!("{} S{season:02}E{episode:02}", m.title_name),
            _ => m.title_name.clone(),
        };
        let message = format!("The rule \u{201c}{}\u{201d} met {of}. {found}. {what}", rule.name);
        self.lifecycle.record("file_rule", Some(m.title_id), Some(m.item_id), None, &message)?;
        Ok(())
    }

    fn make_version(&self, media_file_id: i64, rule: &Rule) -> RuleResult<()> {
        let profile = match rule.profile_id {
            Some(id) => Some(id),
            None => self.streaming.conversion_profiles()?.first().map(|p| p.id),
        };
        let Some(profile) = profile else {
            self.db.write().execute(
                "UPDATE file_case SET note = 'There is no profile to make a version with.' WHERE media_file_id = ?1",
                [media_file_id],
            )?;
            return Ok(());
        };
        self.streaming.make_for_rule(media_file_id, profile)?;
        self.db.write().execute(
            "UPDATE file_case SET versioned_at = ?1 WHERE media_file_id = ?2",
            params![now(), media_file_id],
        )?;
        Ok(())
    }

    // ----- new files ---------------------------------------------------------------------------

    /// Look at the files that came by a download since the last look.
    pub async fn look_at_new_files(&self) -> RuleResult<usize> {
        let new: Vec<i64> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare("SELECT id FROM media_file WHERE unjudged = 1 ORDER BY id")?;
            stmt.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        let rules = self.rules_in_use()?;
        let mut met = 0;
        for id in new {
            if !rules.is_empty() {
                match self.look_at(id, &rules).await {
                    Ok(true) => met += 1,
                    Ok(false) => {}
                    // A disk that is away for a while: again at the next run, for a day.
                    Err(error) => {
                        tracing::warn!(file = id, %error, "the file rules could not look at a new file");
                        let recent = "UPDATE media_file SET unjudged = 0 WHERE id = ?1 AND added_at < ?2";
                        self.db.write().execute(recent, params![id, now() - 86_400])?;
                        continue;
                    }
                }
            }
            self.db.write().execute("UPDATE media_file SET unjudged = 0 WHERE id = ?1", [id])?;
        }
        Ok(met)
    }

    async fn look_at(&self, media_file_id: i64, rules: &[Rule]) -> RuleResult<bool> {
        let Some(mut m) = self.media_of(media_file_id)? else { return Ok(false) };
        if m.exempt || m.case.is_some() || !rules.iter().any(|r| r.is_for(m.library_id)) {
            return Ok(false);
        }
        if m.facts.is_none() {
            m.facts = self.streaming.read_facts(media_file_id, false).await?.facts;
        }
        let Some(facts) = &m.facts else { return Ok(false) };
        let Some((rule, found)) = strictest(rules, m.library_id, facts, m.bytes, m.minutes) else { return Ok(false) };
        self.open_case(&m, rule, &found)?;
        Ok(true)
    }

    // ----- a file that is to take the place of another -----------------------------------------

    /// What the importer asks before a video of a download goes into a library.
    pub fn judge(&self) -> ar_import::Judge {
        let rules = self.clone();
        Arc::new(move |candidate| {
            let rules = rules.clone();
            Box::pin(async move {
                match rules.judge_now(&candidate).await {
                    Ok(verdict) => verdict,
                    Err(error) => {
                        tracing::error!(download = candidate.download_id, %error, "the file rules could not judge a download");
                        // Not known to be right: the file that is there stays.
                        Verdict::Refuse("It could not be checked.".into())
                    }
                }
            })
        })
    }

    async fn judge_now(&self, new: &Candidate) -> RuleResult<Verdict> {
        let rules = self.rules_in_use()?;
        let (for_rule, own_item): (bool, i64) = self.db.read()?.query_row(
            "SELECT for_rule, item_id FROM download WHERE id = ?1",
            [new.download_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let mut there = Vec::new();
        {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(&format!("{MEDIA} AND f.item_id = ?1"))?;
            for item in &new.item_ids {
                there.extend(stmt.query_map([item], media)?.collect::<rusqlite::Result<Vec<_>>>()?);
            }
        }
        let searched = |m: &&Media| matches!(m.case.as_deref(), Some("searching" | "downloading" | "given_up"));
        let case = there.iter().find(searched);
        if for_rule && new.item_ids.contains(&own_item) && case.is_none() {
            // The person keeps the file, or switched the rule off, while it was on its way.
            return Ok(Verdict::NotWanted);
        }
        // The first file of a film always goes in: it is better than none, and is looked at then.
        let Some(old) = case.or_else(|| there.first()) else { return Ok(Verdict::Take { keep_replaced: false }) };
        if rules.is_empty() && case.is_none() {
            return Ok(Verdict::Take { keep_replaced: false });
        }
        let facts = match self.streaming.probe_file(&new.source).await {
            Ok(facts) => facts,
            Err(_) if case.is_none() => return Ok(Verdict::Take { keep_replaced: false }),
            Err(e @ ar_stream::Error::Tool(_)) => return Err(e.into()),
            Err(e) => return Ok(Verdict::Refuse(format!("The new file cannot be read ({e})."))),
        };
        let bytes = std::fs::metadata(&new.source).map(|m| m.len() as i64).unwrap_or(0);
        let hit = strictest(&rules, old.library_id, &facts, bytes, old.minutes).filter(|_| !old.title_off);
        let Some(old) = case else {
            return Ok(match hit {
                Some((rule, found)) if rule.action == "replace" => Verdict::Refuse(format!("{}: {found}", rule.name)),
                _ => Verdict::Take { keep_replaced: false },
            });
        };
        if let Some((rule, found)) = hit.filter(|(rule, _)| rule.action != "mark") {
            return Ok(Verdict::Refuse(format!("{}: {found}", rule.name)));
        }
        let Some(video) = facts.video() else { return Ok(Verdict::Refuse("The new file has no picture.".into())) };
        if let Some(before) = &old.facts {
            let (is, was) = (condition::size_of(video), before.video().map_or(0, condition::size_of));
            if is < was {
                return Ok(Verdict::Refuse(format!("Its picture has {is} lines, the file there has {was}.")));
            }
            // A cut film may be a little shorter; a part of it is not the film.
            let short = facts.duration < before.duration * 0.95;
            if short {
                return Ok(Verdict::Refuse(format!(
                    "It has {:.0} minutes, the file there has {:.0}.",
                    facts.duration / 60.0,
                    before.duration / 60.0
                )));
            }
        }
        let qualities = self.qualities_of(old.title_id)?;
        let rank = |q: Option<&str>| q.and_then(|q| qualities.iter().position(|known| known == q));
        match (rank(new.quality.as_deref()), rank(old.quality.as_deref())) {
            (Some(is), Some(was)) if is > was => {
                return Ok(Verdict::Refuse(format!(
                    "Its quality {} comes after {} in the quality profile.",
                    new.quality.as_deref().unwrap_or(""),
                    old.quality.as_deref().unwrap_or("")
                )));
            }
            (None, _) => return Ok(Verdict::Refuse("Its quality is not in the quality profile.".into())),
            _ => {}
        }
        let (path, wrong): (Option<String>, Option<String>) = self.db.read()?.query_row(
            "SELECT proven_path, proven_error FROM file_case WHERE media_file_id = ?1",
            [old.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if path.as_deref() != Some(&*new.source.to_string_lossy()) {
            return Ok(Verdict::NotProven);
        }
        Ok(match wrong.filter(|w| !w.is_empty()) {
            Some(wrong) => Verdict::Refuse(format!("The new file is not right: {wrong}.")),
            None => Verdict::Take { keep_replaced: true },
        })
    }

    fn qualities_of(&self, title_id: i64) -> RuleResult<Vec<String>> {
        let list: Option<String> = self
            .db
            .read()?
            .query_row(
                "SELECT p.qualities FROM title t LEFT JOIN library l ON l.id = t.library_id
                   JOIN quality_profile p ON p.id = coalesce(t.quality_profile_id, l.quality_profile_id) WHERE t.id = ?1",
                [title_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(list.and_then(|l| serde_json::from_str(&l).ok()).unwrap_or_default())
    }

    /// The import waits: the new file is read to its end first.
    pub fn prove_first(&self, download_id: i64, path: &std::path::Path) -> RuleResult<()> {
        self.jobs.enqueue(JOB_PROVE, json!({"downloadId": download_id, "path": path.to_string_lossy()}), 5)?;
        Ok(())
    }

    /// Read it to its end and note what came of it; the import goes on then. `given_up`: reading it was
    /// tried and did not work, with the reason.
    pub async fn prove(&self, download_id: i64, path: &str, given_up: Option<&str>) -> RuleResult<Option<String>> {
        let waits: bool = self.db.read()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM download WHERE id = ?1 AND state = 'importing')",
            [download_id],
            |r| r.get(0),
        )?;
        if !waits {
            return Ok(None);
        }
        let wrong = match given_up {
            Some(why) => Some(why.to_string()),
            None => self.streaming.read_to_end(&PathBuf::from(path)).await?,
        };
        self.db.write().execute(
            "UPDATE file_case SET proven_path = ?1, proven_error = ?2
              WHERE item_id = (SELECT item_id FROM download WHERE id = ?3) AND state IN ('searching', 'downloading', 'given_up')",
            params![path, wrong.as_deref().unwrap_or(""), download_id],
        )?;
        self.jobs.enqueue(ar_import::JOB_IMPORT, json!({"downloadId": download_id}), 15)?;
        Ok(wrong)
    }

    /// The importer did not take a download because of the rules: its release goes on the blocklist of
    /// this item, and the case goes on.
    pub fn refused(&self, download_id: i64, why: &str) -> RuleResult<()> {
        let case: Option<(i64, String)> = self
            .db
            .read()?
            .query_row(
                &format!(
                    "SELECT c.id, c.rule_name FROM file_case c JOIN media_file f ON f.id = c.media_file_id AND f.deleted_at IS NULL
                      WHERE c.item_id = (SELECT item_id FROM download WHERE id = ?1) AND c.state IN {OPEN}"
                ),
                [download_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let reason = match &case {
            Some((_, rule)) if !why.starts_with(&format!("{rule}: ")) => format!("{rule}: {why}"),
            _ => why.to_string(),
        };
        self.indexers.refused_by_rule(download_id, &reason)?;
        if let Some((id, _)) = case {
            self.db.write().execute(
                "UPDATE file_case SET tries = tries + 1, download_id = NULL, proven_path = NULL, proven_error = NULL,
                        state = iif(tries + 1 >= ?1, 'given_up', 'searching'),
                        next_at = iif(tries + 1 >= ?1, NULL, ?2),
                        note = (SELECT name FROM download WHERE id = ?3) || ': ' || ?4, updated_at = ?2
                  WHERE id = ?5 AND state IN ('searching', 'downloading')",
                params![MOST_TRIES, now(), download_id, why, id],
            )?;
            self.jobs.enqueue_unique(JOB_RULES, json!({}), 5)?;
        }
        Ok(())
    }

    // ----- going on with the cases -------------------------------------------------------------

    /// One run of the job.
    pub async fn work(&self) -> RuleResult<serde_json::Value> {
        let met = self.look_at_new_files().await?;
        self.close_what_is_over()?;
        self.versions_for_those_that_wait()?;
        let grabbed = self.search().await?;
        Ok(json!({"met": met, "grabbed": grabbed}))
    }

    /// Cases whose file is gone, and those whose download came to nothing.
    fn close_what_is_over(&self) -> RuleResult<()> {
        type Row = (i64, i64, i64, String, String, Option<String>, Option<String>);
        let gone: Vec<Row> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(&format!(
                "SELECT c.id, c.media_file_id, c.item_id, c.state, c.rule_name,
                        (SELECT n.release_name FROM media_file n JOIN download d ON d.item_id = n.item_id
                            AND d.name = n.release_name AND d.state = 'imported' AND d.by_hand = 0
                          WHERE n.item_id = c.item_id AND n.deleted_at IS NULL LIMIT 1),
                        (SELECT coalesce(n.release_name, n.path) FROM media_file n
                          WHERE n.item_id = c.item_id AND n.deleted_at IS NULL LIMIT 1)
                   FROM file_case c JOIN media_file f ON f.id = c.media_file_id
                  WHERE f.deleted_at IS NOT NULL AND c.state IN {OPEN}"
            ))?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))?
                .collect::<rusqlite::Result<_>>()?
        };
        for (id, file, item_id, state, rule, came, is_there) in gone {
            let searched = matches!(state.as_str(), "searching" | "downloading" | "given_up");
            if searched && let Some(name) = &is_there {
                // What a person chose by hand replaces a file for good, as always.
                let kept = if came.is_some() {
                    format!(" The file from before is kept for {} days.", ar_import::manual::KEEP_REPLACED_DAYS)
                } else {
                    String::new()
                };
                let note = format!("Replaced by {name}.{kept}");
                self.db.write().execute(
                    "UPDATE file_case SET state = 'solved', note = ?1, next_at = NULL, updated_at = ?2 WHERE id = ?3",
                    params![note, now(), id],
                )?;
                let title: i64 =
                    self.db.read()?.query_row("SELECT title_id FROM item WHERE id = ?1", [item_id], |r| r.get(0))?;
                let message = format!("The rule \u{201c}{rule}\u{201d} is satisfied. {note}");
                self.lifecycle.record("file_rule", Some(title), Some(item_id), None, &message)?;
            } else {
                // Deleted, watched and gone, or replaced another way: there is nothing to do any more.
                self.db.write().execute("DELETE FROM file_case WHERE id = ?1", [id])?;
                let state = if is_there.is_some() { "" } else { state.as_str() };
                self.stop(file, item_id, state)?;
            }
        }
        // It failed on the way, which says nothing about the picture: the next release, in an hour.
        self.db.write().execute(
            "UPDATE file_case SET state = 'searching', next_at = ?1 + 3600, updated_at = ?1,
                    note = 'The download of the other release failed. The next one is tried.', download_id = NULL
              WHERE state = 'downloading' AND NOT EXISTS (SELECT 1 FROM download d WHERE d.id = file_case.download_id
                                                             AND d.state NOT IN ('failed', 'cancelled'))",
            [now()],
        )?;
        Ok(())
    }

    fn versions_for_those_that_wait(&self) -> RuleResult<()> {
        let waiting: Vec<(i64, i64)> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT c.media_file_id, c.rule_id FROM file_case c
                  WHERE c.state IN ('searching', 'downloading', 'given_up') AND c.versioned_at IS NULL
                    AND c.since <= ?1 AND c.rule_id IS NOT NULL",
            )?;
            stmt.query_map([now() - VERSION_AFTER_SECS], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?
        };
        for (file, rule) in waiting {
            let rule = self.rule(rule)?;
            if condition::converting_helps(&rule.condition) {
                self.make_version(file, &rule)?;
            }
        }
        Ok(())
    }

    async fn search(&self) -> RuleResult<usize> {
        let rules = self.rules_in_use()?;
        // (case, file, item, rule, searches, since)
        let due: Vec<(i64, i64, i64, String, i64, i64)> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT id, media_file_id, item_id, rule_name, searches, since FROM file_case
                  WHERE state = 'searching' AND next_at <= ?1 ORDER BY next_at, id LIMIT ?2",
            )?;
            stmt.query_map(params![now(), SEARCHES_A_RUN], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
            })?
            .collect::<rusqlite::Result<_>>()?
        };
        let mut grabbed = 0;
        for (case, file, item_id, rule_name, searches, since) in due {
            let under_way: i64 =
                self.db
                    .read()?
                    .query_row("SELECT count(*) FROM file_case WHERE state = 'downloading'", [], |r| r.get(0))?;
            if under_way >= DOWNLOADS_AT_ONCE {
                break;
            }
            let Some(m) = self.media_of(file)? else { continue };
            let Some(size) = m.facts.as_ref().and_then(|f| f.video()).map(condition::size_of) else { continue };
            let skip = |name: &str| {
                rules
                    .iter()
                    .filter(|r| r.is_for(m.library_id) && r.action != "mark")
                    .any(|r| condition::name_says(&r.condition, &r.value, name))
            };
            // Before the search, so that an indexer that does not answer is not asked again at once.
            let wait = match searches {
                0..4 => 6 * 3600,
                _ if since > now() - 30 * 86_400 => 86_400,
                _ => 7 * 86_400,
            };
            self.db.write().execute(
                "UPDATE file_case SET searches = searches + 1, next_at = ?1 WHERE id = ?2",
                params![now() + wait, case],
            )?;
            match self.indexers.search_another(item_id, size, &format!("rule \u{201c}{rule_name}\u{201d}"), &skip).await
            {
                Ok(Some(SearchOutcome::Grabbed { download_id, .. })) => {
                    grabbed += 1;
                    self.db.write().execute(
                        "UPDATE file_case SET state = 'downloading', download_id = ?1, updated_at = ?2, note = NULL
                          WHERE id = ?3 AND state = 'searching'",
                        params![download_id, now(), case],
                    )?;
                }
                Ok(_) => {}
                Err(error) => tracing::warn!(item = item_id, %error, "the search for another release failed"),
            }
        }
        Ok(grabbed)
    }

    // ----- what a person decides ---------------------------------------------------------------

    /// Keep a file whatever the rules say. What was under way for it stops, and its release comes off
    /// the blocklist. A version that was made stays.
    pub fn keep(&self, media_file_id: i64) -> RuleResult<()> {
        let m = self.media_of(media_file_id)?.ok_or(RuleError::NotFound("The file"))?;
        self.db.write().execute(
            "INSERT INTO file_case (media_file_id, item_id, rule_name, state, found, since, updated_at)
             VALUES (?1, ?2, '', 'kept', '', ?3, ?3)
             ON CONFLICT (media_file_id) DO UPDATE SET state = 'kept', note = NULL, next_at = NULL, download_id = NULL,
                    updated_at = excluded.updated_at",
            params![m.id, m.item_id, now()],
        )?;
        self.stop(m.id, m.item_id, m.case.as_deref().unwrap_or(""))?;
        self.indexers.unblock_by_rule(m.item_id, None)?;
        self.lifecycle.record(
            "file_rule",
            Some(m.title_id),
            Some(m.item_id),
            None,
            &format!("The file of {} is kept, whatever the rules say", m.title_name),
        )?;
        Ok(())
    }

    /// The rules hold for the file again, as for a new one.
    pub fn do_not_keep(&self, media_file_id: i64) -> RuleResult<()> {
        let conn = self.db.write();
        let kept = "DELETE FROM file_case WHERE media_file_id = ?1 AND state = 'kept'";
        if conn.execute(kept, [media_file_id])? == 0 {
            return Err(RuleError::NotFound("The kept file"));
        }
        conn.execute("UPDATE media_file SET unjudged = 1 WHERE id = ?1 AND deleted_at IS NULL", [media_file_id])?;
        drop(conn);
        self.jobs.enqueue_unique(JOB_RULES, json!({}), 5)?;
        Ok(())
    }

    /// Look for another release now, also after three that were not right: another three may come.
    pub fn search_again(&self, media_file_id: i64) -> RuleResult<()> {
        let changed = self.db.write().execute(
            "UPDATE file_case SET state = 'searching', next_at = ?1, tries = iif(state = 'given_up', 0, tries), updated_at = ?1
              WHERE media_file_id = ?2 AND state IN ('searching', 'given_up')",
            params![now(), media_file_id],
        )?;
        if changed == 0 {
            return Err(RuleError::NotFound("A file another release is looked for"));
        }
        self.jobs.enqueue_unique(JOB_RULES, json!({}), 5)?;
        Ok(())
    }

    /// Whether the rules hold for a title.
    pub fn title_has_rules(&self, title_id: i64) -> RuleResult<bool> {
        let off: Option<bool> = self
            .db
            .read()?
            .query_row("SELECT rules_off FROM title WHERE id = ?1", [title_id], |r| r.get(0))
            .optional()?;
        off.map(|off| !off).ok_or(RuleError::NotFound("The title"))
    }

    /// Take a title out of the rules, or back in. Taken out, its open cases end. Taken back in, its files
    /// are counted like all that are there.
    pub fn set_title_rules(&self, title_id: i64, on: bool) -> RuleResult<()> {
        self.title_has_rules(title_id)?;
        self.db.write().execute("UPDATE title SET rules_off = ?1 WHERE id = ?2", params![!on, title_id])?;
        if !on {
            self.end_cases(&format!("item_id IN (SELECT id FROM item WHERE title_id = {title_id})"))?;
        }
        Ok(())
    }

    /// The cases, of a title or all: the open ones first, then what was kept and solved, the newest first.
    pub fn cases(&self, title_id: Option<i64>, limit: i64) -> RuleResult<Vec<Case>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT c.media_file_id, c.item_id, t.id, t.name, coalesce(i.alt_season, i.season_number),
                    coalesce(i.alt_episode, i.episode_number), c.rule_id, c.rule_name, c.state, c.found, c.note, c.since,
                    c.updated_at, c.next_at, c.tries, (SELECT d.name FROM download d WHERE d.id = c.download_id),
                    v.state, v.reason
               FROM file_case c JOIN item i ON i.id = c.item_id JOIN title t ON t.id = i.title_id
               LEFT JOIN media_version v ON v.media_file_id = c.media_file_id AND v.for_rule = 1
              WHERE ?1 IS NULL OR t.id = ?1 GROUP BY c.id
              ORDER BY c.state NOT IN {OPEN}, c.updated_at DESC, c.id DESC LIMIT ?2"
        ))?;
        let rows = stmt.query_map(params![title_id, limit], |r| {
            Ok(Case {
                media_file_id: r.get(0)?,
                item_id: r.get(1)?,
                title_id: r.get(2)?,
                title_name: r.get(3)?,
                season_number: r.get(4)?,
                episode_number: r.get(5)?,
                rule_id: r.get(6)?,
                rule_name: r.get(7)?,
                state: r.get(8)?,
                found: r.get(9)?,
                note: r.get(10)?,
                since: r.get(11)?,
                updated_at: r.get(12)?,
                next_search_at: r.get(13)?,
                tries: r.get(14)?,
                release: r.get(15)?,
                version_state: r.get(16)?,
                version_reason: r.get(17)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
