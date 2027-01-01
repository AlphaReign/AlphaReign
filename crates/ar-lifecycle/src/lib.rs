//! The rules that are AlphaReign's own: requests, item states, and watch-then-delete.
//!
//! Every movie, episode or track is an item with one state. This module is the
//! only place that changes that state, so every move is checked and recorded.

pub mod replaced;
mod reported;
mod state;

pub use reported::{REPORTED, Replacing, name_key};

use std::path::{Path, PathBuf};

use ar_catalog::{Catalog, CatalogError};
use ar_db::rusqlite::{self, OptionalExtension, params};
use ar_db::{Db, DbError, Settings, hands_off, now};
use ar_jobs::Jobs;
use serde::Serialize;
use serde_json::json;

pub use state::ItemState;

/// The kind of history entry for folders a person had made for a title, to put files in.
pub const FOLDERS_MADE: &str = "folders_made";
/// How long such folders stay when they are empty, in days.
pub const KEEP_MADE_FOLDERS_DAYS: i64 = 30;

/// Job kinds this module queues for other modules to handle.
/// Job that tells the notifications about one history entry.
pub const JOB_NOTIFY: &str = "notify";
pub const JOB_SEARCH_ITEM: &str = "search_item";
/// Goes on with the files that are to be replaced: by a file rule, or because somebody reported them.
pub const JOB_RULES: &str = "file_rules";
/// The place in the queue of a search a person just asked for, by a request or a change to it.
pub const SEARCH_ASKED_PRIORITY: i64 = 15;
/// The place in the queue of a search the regular look started.
pub const SEARCH_REGULAR_PRIORITY: i64 = 10;
pub const JOB_CANCEL_DOWNLOAD: &str = "cancel_download";
pub const JOB_LIBRARY_CHANGED: &str = "library_changed";
pub const JOB_SWEEP: &str = "lifecycle_sweep";
pub const JOB_CHECK_FILES: &str = "check_files";
pub const JOB_FIND_SUBTITLES: &str = "subtitle_search";

#[derive(Debug, thiserror::Error)]
pub enum LifecycleError {
    #[error(transparent)]
    Db(#[from] DbError),
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Catalog(#[from] CatalogError),
    #[error("{0}")]
    Invalid(String),
    #[error("{0} was not found")]
    NotFound(&'static str),
    #[error("{0}")]
    LimitReached(String),
    #[error("an item cannot go from {from} to {to}")]
    BadTransition { from: &'static str, to: &'static str },
}

pub type LifecycleResult<T> = Result<T, LifecycleError>;

/// Predicate returning true while an item has an active playback session and must not have its
/// file deleted or replaced on disk.
pub type ActiveCheck = std::sync::Arc<dyn Fn(i64) -> bool + Send + Sync>;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    pub id: i64,
    pub user_id: i64,
    pub username: String,
    pub title_id: i64,
    pub title_name: String,
    pub state: String,
    pub created_at: i64,
    /// The request's own keep-ahead number, when it has one.
    pub keep_ahead: Option<i64>,
    /// For a series: the seasons that are asked for. `None` is every season.
    pub seasons: Option<Vec<i64>>,
    /// For a series: episodes that aired before this day are not asked for.
    pub from_date: Option<String>,
    /// For a series: whether the specials (season 0) are asked for as well.
    pub specials: bool,
    /// Set on a request for a second viewing: only what was watched from then on counts for it.
    #[serde(skip)]
    pub watched_from: Option<i64>,
    /// For a series: only the episodes in `item_ids`, not the series.
    pub only_items: bool,
    pub item_ids: Vec<i64>,
    /// The items the person chose one by one.
    #[serde(skip)]
    pub picked: Vec<i64>,
}

impl Request {
    /// Whether a series request asks for this episode.
    fn asks_for(&self, item: &ar_catalog::Item) -> bool {
        if self.picked.contains(&item.id) {
            return true;
        }
        if self.only_items {
            return false;
        }
        let season = item.season_number.unwrap_or(0);
        if season == 0 {
            return self.specials;
        }
        self.seasons.as_ref().is_none_or(|seasons| seasons.contains(&season))
            && self.from_date.as_deref().is_none_or(|from| item.air_date.as_deref().is_some_and(|aired| aired >= from))
    }
}

/// What a series request asks for.
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RequestScope {
    pub seasons: Option<Vec<i64>>,
    /// Only the episodes that air from today on.
    pub only_new: bool,
    pub specials: bool,
}

/// A message for one person.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Notice {
    pub id: i64,
    pub at: i64,
    /// `approved`, `declined`, `ready` or `problem`.
    pub kind: String,
    pub title_id: Option<i64>,
    pub message: String,
    pub read: bool,
}

/// A problem somebody reported with a file.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Problem {
    pub id: i64,
    pub user_id: i64,
    pub username: String,
    pub item_id: i64,
    pub title_id: i64,
    /// The title, with the episode or the album when it is one.
    pub item_name: String,
    /// `video`, `audio`, `subtitles` or `other`.
    pub kind: String,
    pub note: String,
    pub at: i64,
    pub state: String,
    pub resolution: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub id: i64,
    pub at: i64,
    pub kind: String,
    pub title_id: Option<i64>,
    pub title_name: Option<String>,
    pub username: Option<String>,
    pub message: String,
}

/// What one run of the sweep did.
#[derive(Debug, Default, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SweepReport {
    pub deleted_files: usize,
    pub freed_bytes: u64,
    pub kept_after_switch_off: usize,
    /// Episodes that became wanted because they aired or a position moved.
    pub newly_wanted: usize,
    /// Bytes freed because the disk was too full or the libraries were over their limit.
    pub freed_for_space: u64,
    /// Episodes marked downloading with no download left on its way, searched for again.
    pub stranded: usize,
}

/// What a look for files deleted outside AlphaReign found.
#[derive(Debug, Default, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct VanishedReport {
    /// Items whose file was gone.
    pub gone: usize,
    /// Of those, the ones a request asked for again.
    pub wanted_again: usize,
    /// Libraries that were not looked at because their disk seems not to be connected.
    pub skipped_libraries: Vec<String>,
}

struct ItemRow {
    title_id: i64,
    title_name: String,
    state: ItemState,
    library_id: Option<i64>,
    jit: bool,
}

/// What becomes of the file of an item that was watched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchedFate {
    /// It came with the import and waits for its takeover.
    LeftAlone,
    /// It is not in a just-in-time library any more.
    Kept,
    /// It is deleted once the delay is over, its season is watched and nobody uses it.
    Waits,
    Goes,
}

#[derive(Clone)]
pub struct Lifecycle {
    db: Db,
    settings: Settings,
    jobs: Jobs,
    catalog: Catalog,
    is_active: Option<ActiveCheck>,
    /// Held while a file gets another name on the disk and in the database.
    naming: std::sync::Arc<std::sync::Mutex<()>>,
    /// Files that are being written beside others that stay, each with the size it may get.
    writing: Writing,
}

type Writing = std::sync::Arc<std::sync::Mutex<std::collections::HashMap<PathBuf, u64>>>;

/// The room for a file that is being written. Nobody else counts on it until this is dropped.
pub struct RoomForFile {
    writing: Writing,
    file: PathBuf,
}

impl Drop for RoomForFile {
    fn drop(&mut self) {
        self.writing.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).remove(&self.file);
    }
}

impl Lifecycle {
    pub fn new(db: Db, settings: Settings, jobs: Jobs, catalog: Catalog) -> Self {
        Self { db, settings, jobs, catalog, is_active: None, naming: Default::default(), writing: Default::default() }
    }

    /// While this is held, no look at the disk takes a file for gone. Whoever gives files other names holds it from
    /// the disk to the database.
    pub fn hold_names(&self) -> std::sync::MutexGuard<'_, ()> {
        self.naming.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Register a check that tells whether an item is currently playing.
    pub fn with_active_check(mut self, check: ActiveCheck) -> Self {
        self.is_active = Some(check);
        self
    }

    /// True while someone has an active playback session for `item_id`.
    pub fn is_item_active(&self, item_id: i64) -> bool {
        self.is_active.as_ref().is_some_and(|check| check(item_id))
    }

    /// True while a device has queued or prepared an offline download for `item_id` and has not
    /// finished transferring the file yet. Bounded to 14 days so an abandoned device cannot hold
    /// just-in-time space forever.
    pub fn has_pending_offline_download(&self, item_id: i64) -> LifecycleResult<bool> {
        let cutoff = now() - 14 * 86_400;
        Ok(self.db.read()?.query_row(
            "SELECT EXISTS(
               SELECT 1 FROM offline_download
                WHERE item_id = ?1
                  AND state IN ('waiting_for_server', 'preparing', 'ready')
                  AND updated_at > ?2
             )",
            params![item_id, cutoff],
            |r| r.get(0),
        )?)
    }

    /// Ensure missing items needed for a local device download are requested on the server so
    /// AlphaReign fetches them from its indexers (bypassing just-in-time keep-ahead limits).
    /// Items that already have a live file on disk need no acquisition request.
    pub fn ensure_items_for_offline(
        &self,
        user_id: i64,
        is_admin: bool,
        title_id: i64,
        item_ids: &[i64],
    ) -> LifecycleResult<Option<Request>> {
        if item_ids.is_empty() {
            return Ok(None);
        }
        let title = self.catalog.title(title_id)?;
        let missing: Vec<i64> = title
            .items
            .iter()
            .filter(|i| item_ids.contains(&i.id) && !matches!(i.state.as_str(), "on_disk" | "watched"))
            .map(|i| i.id)
            .collect();
        if missing.is_empty() {
            return Ok(None);
        }
        if title.kind == "series" {
            return self.request_episodes(user_id, is_admin, title_id, &missing).map(Some);
        }
        let req = self.request_title(user_id, is_admin, title_id)?;
        if req.state == "active" {
            // If an existing movie request was watched or unavailable before, refresh its window
            // and re-trigger search so the user's device download gets its file.
            self.db.write().execute("UPDATE request SET watched_from = ?1 WHERE id = ?2", params![now(), req.id])?;
            self.top_up(req.id)?;
        }
        Ok(Some(self.request(req.id)?))
    }

    // ----- item state -------------------------------------------------------

    fn item(&self, item_id: i64) -> LifecycleResult<ItemRow> {
        let jit_on = self.settings.get_bool("jit.enabled");
        let row = self
            .db
            .read()?
            .query_row(
                "SELECT i.title_id, t.name, i.state, t.library_id, coalesce(t.retention, l.retention, 'keep')
                 FROM item i JOIN title t ON t.id = i.title_id LEFT JOIN library l ON l.id = t.library_id
                 WHERE i.id = ?1",
                [item_id],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<i64>>(3)?,
                        r.get::<_, String>(4)?,
                    ))
                },
            )
            .optional()?
            .ok_or(LifecycleError::NotFound("The item"))?;
        Ok(ItemRow {
            title_id: row.0,
            title_name: row.1,
            state: ItemState::parse(&row.2).ok_or(LifecycleError::Invalid(format!("unknown item state {}", row.2)))?,
            library_id: row.3,
            // The master switch wins: with it off, nothing is just-in-time.
            jit: jit_on && row.4 == "jit",
        })
    }

    pub fn item_state(&self, item_id: i64) -> LifecycleResult<ItemState> {
        Ok(self.item(item_id)?.state)
    }

    /// Move an item to a new state. A move that the rules do not allow is refused.
    pub fn transition(&self, item_id: i64, to: ItemState, detail: Option<&str>) -> LifecycleResult<()> {
        let from = {
            let conn = self.db.write();
            let raw: String = conn
                .query_row("SELECT state FROM item WHERE id = ?1", [item_id], |r| r.get(0))
                .optional()?
                .ok_or(LifecycleError::NotFound("The item"))?;
            let from =
                ItemState::parse(&raw).ok_or_else(|| LifecycleError::Invalid(format!("unknown item state {raw}")))?;
            if from == to {
                conn.execute("UPDATE item SET state_detail = ?1 WHERE id = ?2", params![detail, item_id])?;
                return Ok(());
            }
            // The only way to make an item wanted: what is left alone until its takeover never is.
            if matches!(to, ItemState::Wanted | ItemState::Downloading)
                && let Some(why) = hands_off::reason_for_item(&conn, item_id)?
            {
                return Err(LifecycleError::Invalid(why));
            }
            if !from.can_become(to) {
                return Err(LifecycleError::BadTransition { from: from.as_str(), to: to.as_str() });
            }
            conn.execute(
                "UPDATE item SET state = ?1, state_changed_at = ?2, state_detail = ?3 WHERE id = ?4 AND state = ?5",
                params![to.as_str(), now(), detail, item_id, from.as_str()],
            )?;
            from
        };
        tracing::debug!(item = item_id, from = from.as_str(), to = to.as_str(), "item state changed");
        Ok(())
    }

    // ----- history ----------------------------------------------------------

    pub fn record(
        &self,
        kind: &str,
        title_id: Option<i64>,
        item_id: Option<i64>,
        user_id: Option<i64>,
        message: &str,
    ) -> LifecycleResult<()> {
        self.db.write().execute(
            "INSERT INTO history (at, kind, title_id, item_id, user_id, message) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![now(), kind, title_id, item_id, user_id, message],
        )?;
        // Whoever asked for it is told that it is there.
        if kind == "imported"
            && let Some(item_id) = item_id
        {
            self.tell_requesters(item_id)?;
        }
        // People may want to be told. The job is only made when somebody listens.
        let listeners: bool =
            self.db
                .read()?
                .query_row("SELECT EXISTS(SELECT 1 FROM notification WHERE enabled = 1)", [], |r| r.get(0))?;
        if listeners {
            self.jobs.enqueue(JOB_NOTIFY, json!({"event": kind, "message": message}), 0)?;
        }
        Ok(())
    }

    // ----- messages for one person --------------------------------------------

    /// Tell one person something: it shows in the app, and goes to the address they gave, if any.
    pub fn tell(&self, user_id: i64, kind: &str, title_id: Option<i64>, message: &str) -> LifecycleResult<()> {
        // Several episodes of one series arriving are one message, not one each.
        let merged = match title_id.filter(|_| kind == "ready") {
            Some(title) => self.db.write().execute(
                "UPDATE notice SET at = ?1, message = ?2
                  WHERE user_id = ?3 AND kind = 'ready' AND title_id = ?4 AND read_at IS NULL",
                params![now(), message, user_id, title],
            )?,
            None => 0,
        };
        if merged == 0 {
            self.db.write().execute(
                "INSERT INTO notice (user_id, at, kind, title_id, message) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![user_id, now(), kind, title_id, message],
            )?;
        }
        let has_address: bool = self.db.read()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM user WHERE id = ?1 AND coalesce(notify_url, '') != '')",
            [user_id],
            |r| r.get(0),
        )?;
        if has_address && merged == 0 {
            self.jobs.enqueue(JOB_NOTIFY, json!({"userId": user_id, "event": kind, "message": message}), 0)?;
        }
        Ok(())
    }

    /// Tell everybody with an open request for this item that it is ready to watch.
    fn tell_requesters(&self, item_id: i64) -> LifecycleResult<()> {
        let rows: Vec<(i64, i64, String, String)> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT DISTINCT r.user_id, t.id, t.name, t.kind
                   FROM request_item ri JOIN request r ON r.id = ri.request_id AND r.state = 'active'
                   JOIN title t ON t.id = r.title_id
                  WHERE ri.item_id = ?1",
            )?;
            stmt.query_map([item_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect::<rusqlite::Result<_>>()?
        };
        for (user_id, title_id, name, kind) in rows {
            let message = match kind.as_str() {
                "series" => format!("New episodes of {name} are ready to watch"),
                "artist" => format!("An album of {name} is ready"),
                _ => format!("{name} is ready to watch"),
            };
            self.tell(user_id, "ready", Some(title_id), &message)?;
        }
        Ok(())
    }

    /// The newest messages for one person and how many of them are unread.
    pub fn notices(&self, user_id: i64) -> LifecycleResult<(Vec<Notice>, i64)> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT id, at, kind, title_id, message, read_at IS NOT NULL FROM notice
              WHERE user_id = ?1 ORDER BY at DESC, id DESC LIMIT 30",
        )?;
        let notices = stmt
            .query_map([user_id], |r| {
                Ok(Notice {
                    id: r.get(0)?,
                    at: r.get(1)?,
                    kind: r.get(2)?,
                    title_id: r.get(3)?,
                    message: r.get(4)?,
                    read: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let unread =
            conn.query_row("SELECT count(*) FROM notice WHERE user_id = ?1 AND read_at IS NULL", [user_id], |r| {
                r.get(0)
            })?;
        Ok((notices, unread))
    }

    /// Mark every message of a person as read, and forget the ones older than two months.
    pub fn read_notices(&self, user_id: i64) -> LifecycleResult<()> {
        let conn = self.db.write();
        conn.execute("UPDATE notice SET read_at = ?1 WHERE user_id = ?2 AND read_at IS NULL", params![now(), user_id])?;
        conn.execute("DELETE FROM notice WHERE user_id = ?1 AND at < ?2", params![user_id, now() - 60 * 86_400])?;
        Ok(())
    }

    // ----- problems people report ------------------------------------------------

    /// Somebody says a file is not right. With the setting on, a problem with the picture or
    /// the sound has the file replaced: the release is blocked and another is searched for at once.
    pub fn report_problem(&self, user_id: i64, item_id: i64, kind: &str, note: &str) -> LifecycleResult<Problem> {
        if !matches!(kind, "video" | "audio" | "subtitles" | "other") {
            return Err(LifecycleError::Invalid(
                "Say what is wrong: the picture, the sound, the subtitles or something else.".into(),
            ));
        }
        let item = self.item(item_id)?;
        if !matches!(item.state, ItemState::OnDisk | ItemState::Watched) {
            return Err(LifecycleError::Invalid("There is no file to report a problem with.".into()));
        }
        let note: String = note.trim().chars().take(500).collect();
        let open: Option<i64> = self
            .db
            .read()?
            .query_row(
                "SELECT id FROM problem WHERE user_id = ?1 AND item_id = ?2 AND state = 'open'",
                params![user_id, item_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = open {
            return Err(LifecycleError::Invalid(format!(
                "You reported this already (number {id}). An admin will look at it."
            )));
        }
        let id = {
            let conn = self.db.write();
            conn.execute(
                "INSERT INTO problem (user_id, item_id, kind, note, at) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![user_id, item_id, kind, note, now()],
            )?;
            conn.last_insert_rowid()
        };
        let what = match kind {
            "video" => "the picture",
            "audio" => "the sound",
            "subtitles" => "the subtitles",
            _ => "something",
        };
        let problem = self.problem(id)?;
        self.record(
            "problem",
            Some(item.title_id),
            Some(item_id),
            Some(user_id),
            &format!(
                "{} reported a problem with {what} of {}{}",
                problem.username,
                problem.item_name,
                if note.is_empty() { String::new() } else { format!(": {note}") }
            ),
        )?;
        if matches!(kind, "video" | "audio")
            && self.settings.get_bool("problems.auto_replace")
            && !self.is_album(item_id)?
        {
            return self.resolve_problem(id, user_id, "replace");
        }
        Ok(problem)
    }

    fn is_album(&self, item_id: i64) -> LifecycleResult<bool> {
        let sql = "SELECT kind = 'album' FROM item WHERE id = ?1";
        Ok(self.db.read()?.query_row(sql, [item_id], |r| r.get(0))?)
    }

    fn problem(&self, id: i64) -> LifecycleResult<Problem> {
        self.problems(None, false)?.into_iter().find(|p| p.id == id).ok_or(LifecycleError::NotFound("The report"))
    }

    /// The reports that are open, or with `all` the last hundred. With a user, only theirs.
    pub fn problems(&self, user_id: Option<i64>, open_only: bool) -> LifecycleResult<Vec<Problem>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT p.id, p.user_id, coalesce(u.display_name, u.username), p.item_id, t.id, t.name, i.kind,
                    i.season_number, i.episode_number, i.name, p.kind, p.note, p.at, p.state, p.resolution
               FROM problem p JOIN user u ON u.id = p.user_id JOIN item i ON i.id = p.item_id JOIN title t ON t.id = i.title_id
              WHERE (?1 IS NULL OR p.user_id = ?1) AND (?2 = 0 OR p.state = 'open')
              ORDER BY p.state = 'open' DESC, p.at DESC LIMIT 100",
        )?;
        let rows = stmt
            .query_map(params![user_id, open_only], |r| {
                let (title, item_kind): (String, String) = (r.get(5)?, r.get(6)?);
                let (season, episode): (Option<i64>, Option<i64>) = (r.get(7)?, r.get(8)?);
                let item_name = match (item_kind.as_str(), season, episode) {
                    ("episode", Some(season), Some(episode)) => format!("{title} S{season:02}E{episode:02}"),
                    ("album", _, _) => format!("{title}: {}", r.get::<_, Option<String>>(9)?.unwrap_or_default()),
                    _ => title,
                };
                Ok(Problem {
                    id: r.get(0)?,
                    user_id: r.get(1)?,
                    username: r.get(2)?,
                    item_id: r.get(3)?,
                    title_id: r.get(4)?,
                    item_name,
                    kind: r.get(10)?,
                    note: r.get(11)?,
                    at: r.get(12)?,
                    state: r.get(13)?,
                    resolution: r.get(14)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Close a report. `replace` keeps the release the file came from off and looks for another, and the file stays until that
    /// one is in its place;
    /// `subtitles` has the subtitles looked for again; `close` only closes it.
    pub fn resolve_problem(&self, id: i64, by_user: i64, action: &str) -> LifecycleResult<Problem> {
        let problem = self.problem(id)?;
        if problem.state != "open" {
            return Err(LifecycleError::Invalid("That report is closed already.".into()));
        }
        let (resolution, told) = match action {
            "replace" if !matches!(self.item_state(problem.item_id)?, ItemState::OnDisk | ItemState::Watched) => {
                ("The file is gone already", "Your report was looked at, and the file is gone already:")
            }
            "replace" if self.is_album(problem.item_id)? => {
                return Err(LifecycleError::Invalid(
                    "An album is replaced by a release you choose. Look for one on its page.".into(),
                ));
            }
            "replace" => {
                self.replace_reported(problem.item_id)?;
                (Replacing::Looking.resolution(), "AlphaReign is looking for another copy of")
            }
            "subtitles" => {
                self.jobs.enqueue(JOB_FIND_SUBTITLES, json!({"itemId": problem.item_id}), 10)?;
                ("AlphaReign is looking for subtitles again", "AlphaReign is looking for subtitles again for")
            }
            "close" => ("Closed without a change", "Your report was looked at and closed:"),
            _ => return Err(LifecycleError::Invalid("Choose replace, subtitles or close.".into())),
        };
        // One fix answers every open report on the same file.
        let same: Vec<(i64, i64)> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare("SELECT id, user_id FROM problem WHERE item_id = ?1 AND state = 'open'")?;
            stmt.query_map([problem.item_id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?
        };
        for (problem_id, reporter) in same {
            self.db.write().execute(
                "UPDATE problem SET state = 'resolved', resolution = ?1, resolved_by = ?2, resolved_at = ?3 WHERE id = ?4",
                params![resolution, by_user, now(), problem_id],
            )?;
            if reporter != by_user {
                self.tell(reporter, "problem", Some(problem.title_id), &format!("{told} {}", problem.item_name))?;
            }
        }
        if resolution == Replacing::Looking.resolution() {
            self.jobs.enqueue_unique(JOB_RULES, json!({}), 20)?;
        }
        self.problem(id)
    }

    pub fn history(&self, limit: i64) -> LifecycleResult<Vec<HistoryEntry>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT h.id, h.at, h.kind, h.title_id, t.name, u.username, h.message
             FROM history h LEFT JOIN title t ON t.id = h.title_id LEFT JOIN user u ON u.id = h.user_id
             ORDER BY h.id DESC LIMIT ?1",
        )?;
        let rows = stmt
            .query_map([limit], |r| {
                Ok(HistoryEntry {
                    id: r.get(0)?,
                    at: r.get(1)?,
                    kind: r.get(2)?,
                    title_id: r.get(3)?,
                    title_name: r.get(4)?,
                    username: r.get(5)?,
                    message: r.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    // ----- requests ---------------------------------------------------------

    /// How many titles a user has in progress in just-in-time libraries.
    pub fn active_jit_titles(&self, user_id: i64) -> LifecycleResult<i64> {
        if !self.settings.get_bool("jit.enabled") {
            return Ok(0);
        }
        Ok(self.db.read()?.query_row(
            "SELECT count(DISTINCT r.title_id) FROM request r
             JOIN title t ON t.id = r.title_id LEFT JOIN library l ON l.id = t.library_id
             WHERE r.user_id = ?1 AND r.state = 'active' AND coalesce(t.retention, l.retention, 'keep') = 'jit'",
            [user_id],
            |r| r.get(0),
        )?)
    }

    /// How many active or pending titles a user has open in just-in-time libraries.
    fn open_jit_titles(&self, user_id: i64) -> LifecycleResult<i64> {
        if !self.settings.get_bool("jit.enabled") {
            return Ok(0);
        }
        Ok(self.db.read()?.query_row(
            "SELECT count(DISTINCT r.title_id) FROM request r
             JOIN title t ON t.id = r.title_id LEFT JOIN library l ON l.id = t.library_id
             WHERE r.user_id = ?1 AND r.state IN ('active', 'pending')
               AND coalesce(t.retention, l.retention, 'keep') = 'jit'",
            [user_id],
            |r| r.get(0),
        )?)
    }

    /// Ask for a title. Its items that have no file become wanted and a search is queued.
    ///
    /// Asking again for a title the user already has an active request for returns that request.
    pub fn request_title(&self, user_id: i64, is_admin: bool, title_id: i64) -> LifecycleResult<Request> {
        self.request_title_scoped(user_id, is_admin, title_id, None)
    }

    /// [`Self::request_title`], with what a series request asks for set before anything is
    /// searched for: some seasons, or only the episodes that air from today on. An open
    /// request keeps the scope it has.
    pub fn request_title_scoped(
        &self,
        user_id: i64,
        is_admin: bool,
        title_id: i64,
        scope: Option<&RequestScope>,
    ) -> LifecycleResult<Request> {
        let title = self.catalog.title(title_id)?;
        let scope = scope.filter(|_| title.kind == "series");
        let seasons = scope.and_then(|s| s.seasons.as_ref()).map(|list| {
            let mut list: Vec<i64> = list.iter().copied().filter(|season| (1..=1000).contains(season)).collect();
            list.sort_unstable();
            list.dedup();
            serde_json::to_string(&list).unwrap_or_else(|_| "[]".into())
        });
        let from_date = scope.filter(|s| s.only_new).map(|_| ar_catalog::today());
        let specials = scope.is_some_and(|s| s.specials);
        if title.library_id.is_none() {
            return Err(LifecycleError::Invalid(format!("{} is not in a library.", title.name)));
        }
        self.may_be_asked_for(title_id)?;
        let existing: Option<i64> = self
            .db
            .read()?
            .query_row(
                "SELECT id FROM request WHERE user_id = ?1 AND title_id = ?2 AND state IN ('active', 'pending')
                    AND only_items = 0 ORDER BY id",
                params![user_id, title_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = existing {
            return self.request(id);
        }
        // Who has a request for some episodes and now asks for the series gets that one made wider.
        // With approval, a request that was allowed stays as it is, and the series waits.
        let gated = self.needs_approval(is_admin);
        let some_episodes = self.open_requests(user_id, title_id)?.into_iter().find(|r| r.state == "pending" || !gated);
        if let Some(open) = some_episodes {
            self.db.write().execute(
                "UPDATE request SET only_items = 0, seasons = ?1, from_date = ?2, specials = ?3 WHERE id = ?4",
                params![seasons, from_date, specials, open.id],
            )?;
            self.record("requested", Some(title_id), None, Some(user_id), &format!("Requested {}", title.name))?;
            self.top_up(open.id)?;
            return self.request(open.id);
        }
        // A request for some episodes of it holds the title's place already.
        if self.open_requests(user_id, title_id)?.is_empty() {
            self.check_limit(user_id, is_admin, &title)?;
        }

        let created_at = now();
        let watched_from = {
            let asked = Request {
                id: 0,
                user_id,
                username: String::new(),
                title_id,
                title_name: String::new(),
                state: String::new(),
                created_at,
                keep_ahead: None,
                seasons: seasons.as_deref().and_then(|text| serde_json::from_str(text).ok()),
                from_date: from_date.clone(),
                specials,
                watched_from: None,
                only_items: false,
                item_ids: Vec::new(),
                picked: Vec::new(),
            };
            self.counts_from(user_id, &title, &asked)?
        };

        // A household user's request may have to wait for an admin.
        if self.needs_approval(is_admin) {
            let request_id = {
                let conn = self.db.write();
                conn.execute(
                    "INSERT INTO request (user_id, title_id, state, created_at, seasons, from_date, specials, watched_from)
                     VALUES (?1, ?2, 'pending', ?3, ?4, ?5, ?6, ?7)",
                    params![user_id, title_id, created_at, seasons, from_date, specials, watched_from],
                )?;
                conn.last_insert_rowid()
            };
            self.record("requested", Some(title_id), None, Some(user_id), &format!("Asked for {}", title.name))?;
            return self.request(request_id);
        }

        let request_id = {
            let conn = self.db.write();
            conn.execute(
                "INSERT INTO request (user_id, title_id, state, created_at, seasons, from_date, specials, watched_from)
                 VALUES (?1, ?2, 'active', ?3, ?4, ?5, ?6, ?7)",
                params![user_id, title_id, created_at, seasons, from_date, specials, watched_from],
            )?;
            conn.last_insert_rowid()
        };
        self.record("requested", Some(title_id), None, Some(user_id), &format!("Requested {}", title.name))?;
        self.top_up(request_id)?;
        self.request(request_id)
    }

    /// An error when the title is left alone until its takeover: nothing is fetched for it.
    fn may_be_asked_for(&self, title_id: i64) -> LifecycleResult<()> {
        match hands_off::whole_title(&self.db, title_id)? {
            Some(why) => Err(LifecycleError::Invalid(why)),
            None => Ok(()),
        }
    }

    /// Whether this person's requests wait for an admin.
    fn needs_approval(&self, is_admin: bool) -> bool {
        !is_admin && self.settings.get_bool("requests.need_approval")
    }

    /// The person's requests for a title that are not closed: those that run before those that wait.
    fn open_requests(&self, user_id: i64, title_id: i64) -> LifecycleResult<Vec<Request>> {
        let mut list = self.requests_where("r.state IN ('active', 'pending') AND r.title_id = ?1", title_id)?;
        list.retain(|r| r.user_id == user_id);
        list.sort_by_key(|r| (r.state != "active", r.id));
        Ok(list)
    }

    /// An error when the person has as many just-in-time titles in progress as they may.
    fn check_limit(&self, user_id: i64, is_admin: bool, title: &ar_catalog::TitleDetail) -> LifecycleResult<()> {
        if is_admin || title.retention != "jit" || !self.settings.get_bool("jit.enabled") {
            return Ok(());
        }
        // A limit set for this user wins over the limit for everyone. Count both active and
        // pending JIT requests so approval queues cannot bypass the limit.
        let own: Option<i64> =
            self.db.read()?.query_row("SELECT title_limit FROM user WHERE id = ?1", [user_id], |r| r.get(0))?;
        let limit = own.unwrap_or_else(|| self.settings.get_int("requests.active_title_limit"));
        let open = self.open_jit_titles(user_id)?;
        if open >= limit {
            return Err(LifecycleError::LimitReached(format!(
                "You have {open} titles in progress and the limit is {limit}. Finish or cancel one first."
            )));
        }
        Ok(())
    }

    /// Ask for some episodes of a series and not for the rest. They are put on the person's open
    /// request for the series when there is one. With approval switched on, episodes that an admin
    /// has not allowed yet wait in a request of their own.
    pub fn request_episodes(
        &self,
        user_id: i64,
        is_admin: bool,
        title_id: i64,
        item_ids: &[i64],
    ) -> LifecycleResult<Request> {
        let title = self.catalog.title(title_id)?;
        if title.kind != "series" {
            return Err(LifecycleError::Invalid(format!("{} is not a series.", title.name)));
        }
        if title.library_id.is_none() {
            return Err(LifecycleError::Invalid(format!("{} is not in a library.", title.name)));
        }
        self.may_be_asked_for(title_id)?;
        let episodes: Vec<&ar_catalog::Item> = title.items.iter().filter(|i| item_ids.contains(&i.id)).collect();
        if episodes.is_empty() {
            return Err(LifecycleError::Invalid("Choose at least one episode of this series.".into()));
        }
        let open = self.open_requests(user_id, title_id)?;
        let running = open.iter().find(|r| r.state == "active");
        let waiting = open.iter().find(|r| r.state == "pending");
        let gated = self.needs_approval(is_admin);
        let (allowed, new): (Vec<_>, Vec<_>) = episodes
            .into_iter()
            .partition(|i| running.is_some_and(|r| !gated || r.asks_for(i) || r.item_ids.contains(&i.id)));
        if let Some(running) = running
            && !allowed.is_empty()
        {
            self.pick(running.id, &allowed)?;
            self.top_up(running.id)?;
        }
        if new.is_empty()
            && let Some(running) = running
        {
            return self.request(running.id);
        }
        let request_id = match waiting {
            Some(r) => r.id,
            None => {
                if open.is_empty() {
                    self.check_limit(user_id, is_admin, &title)?;
                }
                let conn = self.db.write();
                conn.execute(
                    "INSERT INTO request (user_id, title_id, state, created_at, only_items) VALUES (?1, ?2, ?3, ?4, 1)",
                    params![user_id, title_id, if gated { "pending" } else { "active" }, now()],
                )?;
                conn.last_insert_rowid()
            }
        };
        self.pick(request_id, &new)?;
        let names: Vec<String> = new
            .iter()
            .take(5)
            .map(|i| format!("S{:02}E{:02}", i.season_number.unwrap_or(0), i.episode_number.unwrap_or(0)))
            .collect();
        let more = if new.len() > 5 { format!(" and {} more", new.len() - 5) } else { String::new() };
        let verb = if gated { "Asked for" } else { "Requested" };
        self.record(
            "requested",
            Some(title_id),
            None,
            Some(user_id),
            &format!("{verb} {} {}{more}", title.name, names.join(", ")),
        )?;
        self.top_up(request_id)?;
        self.request(request_id)
    }

    /// Put items a person chose by hand on a request.
    fn pick(&self, request_id: i64, items: &[&ar_catalog::Item]) -> LifecycleResult<()> {
        let mut conn = self.db.write();
        let tx = conn.transaction()?;
        for item in items {
            tx.execute(
                "INSERT INTO request_item (request_id, item_id, picked_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(request_id, item_id) DO UPDATE SET picked_at = excluded.picked_at",
                params![request_id, item.id, now()],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// From when a watched mark counts for a new request, or `None` when every mark does.
    ///
    /// Someone who asks again for a movie they have seen, or for a series they have finished, wants
    /// to watch it again: only what they watch from now on counts for that request. The marks of
    /// the first viewing stay. A series that is partly watched goes on where the person was.
    fn counts_from(
        &self,
        user_id: i64,
        title: &ar_catalog::TitleDetail,
        scope: &Request,
    ) -> LifecycleResult<Option<i64>> {
        match title.kind.as_str() {
            "movie" => return Ok(Some(scope.created_at)),
            "series" => {}
            _ => return Ok(None),
        }
        let today = ar_catalog::today();
        let asked: Vec<&ar_catalog::Item> =
            title.items.iter().filter(|i| scope.asks_for(i) && i.has_aired(&today)).collect();
        let watched: std::collections::HashSet<i64> = self.watched_items(user_id, title.id)?.into_iter().collect();
        // Specials nobody watched do not make a finished series unfinished.
        let mut counted: Vec<_> = asked.iter().filter(|i| i.season_number.unwrap_or(0) > 0).collect();
        if counted.is_empty() {
            counted = asked.iter().collect();
        }
        let finished = !counted.is_empty() && counted.iter().all(|i| watched.contains(&i.id));
        Ok(finished.then_some(scope.created_at))
    }

    /// The items of the request's title that its user has watched, as far as it counts for the request. A mark
    /// that came as history counts only for a request made after it came.
    fn watched_for(&self, request: &Request) -> LifecycleResult<std::collections::HashSet<i64>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            // The items of the title first: somebody can have thousands of marks.
            "SELECT w.item_id FROM item i CROSS JOIN watch_state w ON i.id = w.item_id
               LEFT JOIN request_item ri ON ri.item_id = i.id AND ri.request_id = ?4
              WHERE w.user_id = ?1 AND i.title_id = ?2 AND w.played_at >= coalesce(ri.picked_at, ?3)
                AND (w.history_at IS NULL OR w.history_at <= ?5)",
        )?;
        Ok(stmt
            .query_map(
                params![
                    request.user_id,
                    request.title_id,
                    request.watched_from.unwrap_or(i64::MIN),
                    request.id,
                    request.created_at
                ],
                |r| r.get(0),
            )?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// The requests that wait for an admin, oldest first. `user_id` limits the list to one user.
    pub fn pending_requests(&self, user_id: Option<i64>) -> LifecycleResult<Vec<Request>> {
        let mut list = match user_id {
            Some(id) => self.requests_where("r.state = 'pending' AND r.user_id = ?1", id)?,
            None => self.requests_where("r.state = 'pending' AND ?1 = 0", 0)?,
        };
        list.reverse();
        Ok(list)
    }

    /// An admin allows a waiting request: it starts as any other request does.
    pub fn approve_request(&self, request_id: i64, by_user: i64) -> LifecycleResult<Request> {
        let request = self.request(request_id)?;
        if request.state != "pending" {
            return Err(LifecycleError::Invalid("That request is not waiting any more.".into()));
        }
        self.may_be_asked_for(request.title_id)?;
        let running = self.open_requests(request.user_id, request.title_id)?.into_iter().find(|r| r.state == "active");
        let request_id = match running {
            Some(running) => {
                self.join_requests(&request, &running)?;
                running.id
            }
            None => {
                self.db.write().execute("UPDATE request SET state = 'active' WHERE id = ?1", [request_id])?;
                request_id
            }
        };
        self.record(
            "requested",
            Some(request.title_id),
            None,
            Some(by_user),
            &format!("Allowed the request of {} for {}", request.username, request.title_name),
        )?;
        self.tell(
            request.user_id,
            "approved",
            Some(request.title_id),
            &format!("Your request for {} was allowed", request.title_name),
        )?;
        self.top_up(request_id)?;
        self.request(request_id)
    }

    /// Put what `from` asks for on `into`, another request of the same person for the same title.
    fn join_requests(&self, from: &Request, into: &Request) -> LifecycleResult<()> {
        let mut conn = self.db.write();
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO request_item (request_id, item_id, picked_at)
             SELECT ?2, item_id, picked_at FROM request_item WHERE request_id = ?1
             ON CONFLICT(request_id, item_id) DO UPDATE SET picked_at = coalesce(excluded.picked_at, picked_at)",
            params![from.id, into.id],
        )?;
        if !from.only_items {
            tx.execute(
                "UPDATE request SET (only_items, seasons, from_date, specials, watched_from) =
                        (SELECT 0, seasons, from_date, specials, watched_from FROM request WHERE id = ?1)
                  WHERE id = ?2",
                params![from.id, into.id],
            )?;
        }
        tx.execute("DELETE FROM request_item WHERE request_id = ?1", [from.id])?;
        tx.execute("UPDATE request SET state = 'done', closed_at = ?2 WHERE id = ?1", params![from.id, now()])?;
        tx.commit()?;
        Ok(())
    }

    /// An admin turns a waiting request down.
    pub fn decline_request(&self, request_id: i64, by_user: i64) -> LifecycleResult<()> {
        let request = self.request(request_id)?;
        if request.state != "pending" {
            return Err(LifecycleError::Invalid("That request is not waiting any more.".into()));
        }
        self.db.write().execute(
            "UPDATE request SET state = 'declined', closed_at = ?1 WHERE id = ?2",
            params![now(), request_id],
        )?;
        self.record(
            "cancelled",
            Some(request.title_id),
            None,
            Some(by_user),
            &format!("Turned down the request of {} for {}", request.username, request.title_name),
        )?;
        self.tell(
            request.user_id,
            "declined",
            Some(request.title_id),
            &format!("Your request for {} was turned down", request.title_name),
        )?;
        Ok(())
    }

    /// How many episodes ahead a request keeps: its own number, else the library's, else the setting.
    fn keep_ahead_for(&self, request_id: i64) -> LifecycleResult<i64> {
        let (own, library): (Option<i64>, Option<i64>) = self.db.read()?.query_row(
            "SELECT r.keep_ahead, l.keep_ahead FROM request r JOIN title t ON t.id = r.title_id
             LEFT JOIN library l ON l.id = t.library_id WHERE r.id = ?1",
            [request_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(own.or(library).unwrap_or_else(|| self.settings.get_int("jit.keep_ahead")).clamp(1, 50))
    }

    /// Ask for some albums of an artist. The person's request for the artist is made when
    /// there is none, the albums are put on it, and each that has no file becomes wanted.
    pub fn request_albums(
        &self,
        user_id: i64,
        is_admin: bool,
        title_id: i64,
        item_ids: &[i64],
    ) -> LifecycleResult<Request> {
        let title = self.catalog.title(title_id)?;
        if title.kind != "artist" {
            return Err(LifecycleError::Invalid(format!("{} is not an artist.", title.name)));
        }
        let albums: Vec<i64> = item_ids
            .iter()
            .copied()
            .filter(|id| title.items.iter().any(|i| i.id == *id && i.kind == "album"))
            .collect();
        if albums.is_empty() {
            return Err(LifecycleError::Invalid("Choose at least one album of this artist.".into()));
        }
        let request = self.request_title(user_id, is_admin, title_id)?;
        for album in &albums {
            self.db.write().execute(
                "INSERT OR IGNORE INTO request_item (request_id, item_id) VALUES (?1, ?2)",
                params![request.id, album],
            )?;
        }
        self.top_up(request.id)?;
        self.request(request.id)
    }

    /// Who follows an artist, as (user id, user name), when somebody does.
    pub fn follower(&self, title_id: i64) -> LifecycleResult<Option<(i64, String)>> {
        Ok(self
            .db
            .read()?
            .query_row(
                "SELECT u.id, coalesce(u.display_name, u.username) FROM title t JOIN user u ON u.id = t.follow_user_id
                  WHERE t.id = ?1",
                [title_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// Follow an artist, or stop: albums that come out from today on are requested for the person.
    pub fn set_follow(&self, user_id: i64, title_id: i64, follow: bool) -> LifecycleResult<()> {
        let title = self.catalog.title(title_id)?;
        if title.kind != "artist" {
            return Err(LifecycleError::Invalid("Only an artist can be followed.".into()));
        }
        if follow {
            self.db.write().execute(
                "UPDATE title SET follow_user_id = ?1, followed_at = ?2 WHERE id = ?3",
                params![user_id, now(), title_id],
            )?;
        } else {
            self.db
                .write()
                .execute("UPDATE title SET follow_user_id = NULL, followed_at = NULL WHERE id = ?1", [title_id])?;
        }
        Ok(())
    }

    /// Request the albums of a followed artist that came out since it was followed and that
    /// nobody asked for yet. Returns how many were requested.
    pub fn request_new_albums(&self, title_id: i64) -> LifecycleResult<usize> {
        let followed: Option<(i64, i64, bool)> = self
            .db
            .read()?
            .query_row(
                "SELECT t.follow_user_id, t.followed_at, u.role = 'admin' FROM title t JOIN user u ON u.id = t.follow_user_id
                  WHERE t.id = ?1 AND t.kind = 'artist' AND t.followed_at IS NOT NULL",
                [title_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((user_id, since, is_admin)) = followed else { return Ok(0) };
        let since_day = ar_catalog::date_at(since);
        let today = ar_catalog::today();
        let albums: Vec<i64> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT i.id FROM item i
                  WHERE i.title_id = ?1 AND i.kind = 'album' AND i.state = 'not_on_disk'
                    AND i.air_date >= ?2 AND i.air_date <= ?3
                    AND NOT EXISTS (SELECT 1 FROM request_item ri WHERE ri.item_id = i.id)",
            )?;
            stmt.query_map(params![title_id, since_day, today], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        if albums.is_empty() {
            return Ok(0);
        }
        self.request_albums(user_id, is_admin, title_id, &albums)?;
        Ok(albums.len())
    }

    /// Change how many episodes a request keeps ahead, then fetch what that adds.
    pub fn set_keep_ahead(
        &self,
        user_id: i64,
        is_admin: bool,
        request_id: i64,
        keep_ahead: Option<i64>,
    ) -> LifecycleResult<()> {
        let request = self.request(request_id)?;
        if request.user_id != user_id && !is_admin {
            return Err(LifecycleError::NotFound("The request"));
        }
        if keep_ahead.is_some_and(|n| !(1..=50).contains(&n)) {
            return Err(LifecycleError::Invalid("Keep ahead must be 1 to 50.".into()));
        }
        self.db.write().execute("UPDATE request SET keep_ahead = ?1 WHERE id = ?2", params![keep_ahead, request_id])?;
        self.top_up(request_id)?;
        Ok(())
    }

    /// Change what a series request asks for: some seasons, only new episodes, the specials.
    /// Episodes it no longer asks for stop being searched for; files that are there stay.
    pub fn set_scope(
        &self,
        user_id: i64,
        is_admin: bool,
        request_id: i64,
        scope: &RequestScope,
    ) -> LifecycleResult<Request> {
        let request = self.request(request_id)?;
        if request.user_id != user_id && !is_admin {
            return Err(LifecycleError::NotFound("The request"));
        }
        let title = self.catalog.title(request.title_id)?;
        if title.kind != "series" {
            return Err(LifecycleError::Invalid("Only a series request can be narrowed.".into()));
        }
        if request.only_items && request.state == "active" && self.needs_approval(is_admin) {
            return Err(LifecycleError::Invalid(
                "Only some episodes were allowed. Request the series to ask for more.".into(),
            ));
        }
        let seasons = match &scope.seasons {
            Some(list) if list.is_empty() => {
                return Err(LifecycleError::Invalid("Choose at least one season.".into()));
            }
            Some(list) => {
                let mut list: Vec<i64> = list.iter().copied().filter(|season| (1..=1000).contains(season)).collect();
                list.sort_unstable();
                list.dedup();
                Some(serde_json::to_string(&list).unwrap_or_else(|_| "[]".into()))
            }
            None => None,
        };
        // "Only new" keeps the day it was first chosen, so that saving again does not move it.
        let from_date = match (scope.only_new, &request.from_date) {
            (true, Some(date)) => Some(date.clone()),
            (true, None) => Some(ar_catalog::today()),
            (false, _) => None,
        };
        self.db.write().execute(
            "UPDATE request SET only_items = 0, seasons = ?1, from_date = ?2, specials = ?3 WHERE id = ?4",
            params![seasons, from_date, scope.specials, request_id],
        )?;
        let request = self.request(request_id)?;
        for item in title.items.iter().filter(|i| request.item_ids.contains(&i.id) && !request.asks_for(i)) {
            let state = self.item_state(item.id)?;
            self.db.write().execute(
                "DELETE FROM request_item WHERE request_id = ?1 AND item_id = ?2",
                params![request_id, item.id],
            )?;
            if matches!(state, ItemState::OnDisk | ItemState::Watched) {
                self.sync_jit_watch_state(item.id, None)?;
                continue;
            }
            if !matches!(state, ItemState::Wanted | ItemState::Unavailable | ItemState::Downloading) {
                continue;
            }
            // Somebody else may still ask for it.
            if self.owner_of(item.id)?.is_some() {
                continue;
            }
            if state == ItemState::Downloading || self.has_unfinished_download(item.id)? {
                self.jobs.enqueue(JOB_CANCEL_DOWNLOAD, json!({"itemId": item.id}), 20)?;
            }
            self.transition(item.id, ItemState::NotOnDisk, None)?;
        }
        if request.state == "active" {
            self.top_up(request_id)?;
        }
        self.request(request_id)
    }

    /// Make wanted what a request is owed right now. Returns how many items became wanted.
    ///
    /// A movie request wants its movie. A series request in a Keep library wants every aired
    /// episode. In a just-in-time library it wants the next few aired episodes its user has
    /// not watched, so this is called again whenever one is watched, a new one airs, or the
    /// series gains episodes.
    pub fn top_up(&self, request_id: i64) -> LifecycleResult<usize> {
        self.top_up_with(request_id, true)
    }

    /// `again` says whether an item for which no release was found is searched for anew. A
    /// person asking does that; the look every few minutes does not, because such an item has
    /// its own, slower, times to be tried again.
    fn top_up_with(&self, request_id: i64, again: bool) -> LifecycleResult<usize> {
        let request = self.request(request_id)?;
        if request.state != "active" {
            return Ok(0);
        }
        let title = self.catalog.title(request.title_id)?;
        let jit = self.settings.get_bool("jit.enabled") && title.retention == "jit";
        let today = ar_catalog::today();

        // Every chosen episode was watched: nothing more is asked for.
        let mut done = false;
        let owed: Vec<i64> = if title.kind == "artist" {
            // Albums are asked for one by one: the request owes the albums that were put on it.
            let conn = self.db.read()?;
            let mut stmt = conn.prepare("SELECT item_id FROM request_item WHERE request_id = ?1")?;
            stmt.query_map([request_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        } else if title.kind != "series" {
            // A movie that is not out yet is not searched for: nothing real is posted before then.
            // A movie library can wait longer or shorter than the rest.
            let own_wait = match title.library_id {
                Some(id) => self.catalog.library(id)?.type_settings.search_after_days,
                None => None,
            };
            let wait_days = own_wait.unwrap_or_else(|| self.settings.get_int("movies.search_after_days")).max(0);
            let day = ar_catalog::date_at(now() - wait_days * 86_400);
            title.items.iter().filter(|i| i.kind != "movie" || i.has_aired(&day)).map(|i| i.id).collect()
        } else {
            let watched = self.watched_for(&request)?;
            // Specials (season 0) are not part of the running order unless requested, and when
            // requested they follow regular seasons so Season 0 never starves S01E01 in JIT mode.
            let mut aired: Vec<&ar_catalog::Item> =
                title.items.iter().filter(|i| request.asks_for(i) && i.has_aired(&today)).collect();
            aired.sort_by_key(|i| {
                let s = i.season_number.unwrap_or(0);
                (s == 0, s, i.episode_number.unwrap_or(0), i.id)
            });
            // What was chosen by hand is owed until it is watched, however far ahead it is.
            let picked: Vec<i64> = aired
                .iter()
                .filter(|i| request.picked.contains(&i.id) && !watched.contains(&i.id))
                .map(|i| i.id)
                .collect();
            let mut owed = if request.only_items {
                if picked.is_empty() && request.picked.iter().all(|id| watched.contains(id)) {
                    done = true;
                }
                Vec::new()
            } else if jit {
                let keep = self.keep_ahead_for(request_id)? as usize;
                let unwatched_items: Vec<&ar_catalog::Item> =
                    aired.into_iter().filter(|i| !watched.contains(&i.id)).collect();
                if unwatched_items.is_empty()
                    && request.picked.iter().all(|id| watched.contains(id))
                    && matches!(title.status.as_deref(), Some("Ended" | "Canceled"))
                {
                    // Everything was watched and no more will come: the request has run its course.
                    self.db.write().execute(
                        "UPDATE request SET state = 'done', closed_at = ?1 WHERE id = ?2",
                        params![now(), request_id],
                    )?;
                    return Ok(0);
                }
                let by_season = match title.library_id {
                    Some(id) => self.catalog.library(id)?.by_season,
                    None => false,
                };
                if by_season {
                    // The whole season being watched, and the next one once only two episodes are left.
                    let current = unwatched_items.first().and_then(|i| i.season_number);
                    let in_current: Vec<i64> =
                        unwatched_items.iter().filter(|i| i.season_number == current).map(|i| i.id).collect();
                    let mut owed = in_current.clone();
                    if in_current.len() <= 2
                        && let Some(next) =
                            unwatched_items.iter().find_map(|i| i.season_number.filter(|s| Some(*s) != current))
                    {
                        owed.extend(unwatched_items.iter().filter(|i| i.season_number == Some(next)).map(|i| i.id));
                    }
                    owed
                } else {
                    // Do not let unavailable episodes permanently fill every keep-ahead slot.
                    let mut owed = Vec::new();
                    let mut viable = 0usize;
                    let max_total = keep.saturating_add(4);
                    for item in unwatched_items {
                        if viable >= keep || owed.len() >= max_total {
                            break;
                        }
                        if item.state != "unavailable" {
                            viable += 1;
                        }
                        owed.push(item.id);
                    }
                    owed
                }
            } else {
                // Everything is kept. An episode the person marked as watched and that has no
                // file is left out: they have seen it and did not ask for it again.
                aired
                    .into_iter()
                    .filter(|i| {
                        !watched.contains(&i.id) || matches!(i.state.as_str(), "on_disk" | "watched" | "downloading")
                    })
                    .map(|i| i.id)
                    .collect()
            };
            owed.extend(picked.into_iter().filter(|id| !owed.contains(id)).collect::<Vec<_>>());
            owed
        };
        // An episode this request asked for and does not ask for any more is not searched for
        // any longer: it was marked as watched, or the number to keep ahead went down. A
        // download that runs is left to finish.
        if title.kind == "series" {
            for item in title.items.iter().filter(|i| request.item_ids.contains(&i.id) && !owed.contains(&i.id)) {
                if matches!(item.state.as_str(), "on_disk" | "watched") {
                    self.sync_jit_watch_state(item.id, None)?;
                    continue;
                }
                if !matches!(item.state.as_str(), "wanted" | "unavailable") {
                    continue;
                }
                self.db.write().execute(
                    "DELETE FROM request_item WHERE request_id = ?1 AND item_id = ?2",
                    params![request_id, item.id],
                )?;
                if self.owner_of(item.id)?.is_none() {
                    self.transition(item.id, ItemState::NotOnDisk, None)?;
                }
            }
        }

        if done {
            self.db.write().execute(
                "UPDATE request SET state = 'done', closed_at = ?1 WHERE id = ?2",
                params![now(), request_id],
            )?;
            return Ok(0);
        }

        // The episodes the request did not hold yet are added in one write. One write each took
        // about a second for a long series on a slow disk, every time a setting of the title changed.
        let new_items: Vec<i64> = owed.iter().copied().filter(|id| !request.item_ids.contains(id)).collect();
        if !new_items.is_empty() {
            let mut conn = self.db.write();
            let tx = conn.transaction()?;
            {
                let mut insert =
                    tx.prepare("INSERT OR IGNORE INTO request_item (request_id, item_id) VALUES (?1, ?2)")?;
                for item_id in &new_items {
                    insert.execute(params![request_id, item_id])?;
                }
            }
            tx.commit()?;
        }
        // A search a person just asked for goes before the ones the regular look starts.
        let priority = if again { SEARCH_ASKED_PRIORITY } else { SEARCH_REGULAR_PRIORITY };
        let mut newly_wanted = 0;
        for item_id in owed {
            let state = self.item_state(item_id)?;
            if matches!(state, ItemState::OnDisk | ItemState::Watched) {
                self.sync_jit_watch_state(item_id, None)?;
            } else if may_become_wanted(state, again) && !hands_off::item(&self.db, item_id)? {
                self.transition(item_id, ItemState::Wanted, None)?;
                self.jobs.enqueue(JOB_SEARCH_ITEM, json!({"itemId": item_id}), priority)?;
                newly_wanted += 1;
            }
        }
        Ok(newly_wanted)
    }

    /// Run [`Self::top_up`] for every active series request on a title, or on all titles.
    pub fn top_up_all(&self, title_id: Option<i64>) -> LifecycleResult<usize> {
        let ids: Vec<i64> = {
            let conn = self.db.read()?;
            // For one title only its own rows are read: the takeover asks for thousands, one after the other.
            let of = if title_id.is_some() { "r.title_id = ?1 AND +r.state" } else { "?1 IS NULL AND r.state" };
            let mut stmt = conn.prepare(&format!(
                // A movie request is looked at again only while its movie waits to come out.
                "SELECT r.id FROM request r JOIN title t ON t.id = r.title_id
                 WHERE {of} = 'active'
                   AND (t.kind = 'series'
                        OR (t.kind = 'movie'
                            AND EXISTS (SELECT 1 FROM item i WHERE i.title_id = t.id AND +i.state = 'not_on_disk')))
                 ORDER BY r.id",
            ))?;
            stmt.query_map([title_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        let mut total = 0;
        for id in ids {
            total += self.top_up_with(id, false)?;
        }
        Ok(total)
    }

    pub fn request(&self, id: i64) -> LifecycleResult<Request> {
        self.requests_where("r.id = ?1", id)?.into_iter().next().ok_or(LifecycleError::NotFound("The request"))
    }

    /// Active requests, newest first. `user_id` limits the list to one user.
    pub fn requests(&self, user_id: Option<i64>) -> LifecycleResult<Vec<Request>> {
        match user_id {
            Some(id) => self.requests_where("r.state = 'active' AND r.user_id = ?1", id),
            None => self.requests_where("r.state = 'active' AND ?1 = 0", 0),
        }
    }

    fn requests_where(&self, condition: &str, arg: i64) -> LifecycleResult<Vec<Request>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT r.id, r.user_id, u.username, r.title_id, t.name, r.state, r.created_at, r.keep_ahead,
                    r.seasons, r.from_date, r.specials, r.watched_from, r.only_items
             FROM request r JOIN user u ON u.id = r.user_id JOIN title t ON t.id = r.title_id
             WHERE {condition} ORDER BY r.id DESC"
        ))?;
        let mut requests: Vec<Request> = stmt
            .query_map([arg], |r| {
                Ok(Request {
                    id: r.get(0)?,
                    user_id: r.get(1)?,
                    username: r.get(2)?,
                    title_id: r.get(3)?,
                    title_name: r.get(4)?,
                    state: r.get(5)?,
                    created_at: r.get(6)?,
                    keep_ahead: r.get(7)?,
                    seasons: r.get::<_, Option<String>>(8)?.and_then(|text| serde_json::from_str(&text).ok()),
                    from_date: r.get(9)?,
                    specials: r.get(10)?,
                    watched_from: r.get(11)?,
                    only_items: r.get(12)?,
                    item_ids: vec![],
                    picked: vec![],
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let mut items = conn.prepare(
            "SELECT item_id, picked_at IS NOT NULL FROM request_item WHERE request_id = ?1 ORDER BY item_id",
        )?;
        for request in &mut requests {
            let rows: Vec<(i64, bool)> =
                items.query_map([request.id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
            request.picked = rows.iter().filter(|r| r.1).map(|r| r.0).collect();
            request.item_ids = rows.into_iter().map(|r| r.0).collect();
        }
        Ok(requests)
    }

    /// Whether the item has a download of its own that is not finished, whatever its state says.
    fn has_unfinished_download(&self, item_id: i64) -> LifecycleResult<bool> {
        Ok(self.db.read()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM download WHERE item_id = ?1 AND state NOT IN ('imported', 'failed', 'cancelled'))",
            [item_id],
            |r| r.get(0),
        )?)
    }

    /// The user whose request the item's file belongs to: the oldest active request on it.
    pub fn owner_of(&self, item_id: i64) -> LifecycleResult<Option<(i64, i64)>> {
        Ok(self
            .db
            .read()?
            .query_row(
                "SELECT r.id, r.user_id FROM request r JOIN request_item ri ON ri.request_id = r.id
                 WHERE ri.item_id = ?1 AND r.state = 'active' ORDER BY r.id LIMIT 1",
                [item_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// The active requests this item is held for, oldest first: those it is one of the next items
    /// of. A person who is seasons behind does not keep a file for months; it is fetched again
    /// when they get there.
    fn active_requesters_of(&self, item_id: i64) -> LifecycleResult<Vec<Request>> {
        let mut requests = self.requests_where(
            "r.state = 'active' AND r.id IN (SELECT request_id FROM request_item WHERE item_id = ?1)",
            item_id,
        )?;
        requests.sort_by_key(|r| r.id);
        Ok(requests)
    }

    /// True when nobody needs the file of an item any more: everybody who asked for it has watched it. When
    /// nobody asked for it, somebody has watched it.
    pub fn everybody_has_watched(&self, item_id: i64) -> LifecycleResult<bool> {
        if self.item(item_id)?.state == ItemState::Watched {
            return Ok(true);
        }
        let requesters = self.active_requesters_of(item_id)?;
        if requesters.is_empty() {
            let sql = "SELECT EXISTS(SELECT 1 FROM watch_state WHERE item_id = ?1 AND history_at IS NULL)";
            return Ok(self.db.read()?.query_row(sql, [item_id], |r| r.get(0))?);
        }
        for request in &requesters {
            if !self.watched_for(request)?.contains(&item_id) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Recompute whether a just-in-time item on disk should be `Watched` (every active requester
    /// has watched it) or `OnDisk` (at least one active requester still needs to watch it).
    fn sync_jit_watch_state(&self, item_id: i64, played_at_hint: Option<i64>) -> LifecycleResult<()> {
        let item = self.item(item_id)?;
        if !item.jit || !matches!(item.state, ItemState::OnDisk | ItemState::Watched) {
            return Ok(());
        }
        // Left alone until its takeover: no delay begins.
        if hands_off::item(&self.db, item_id)? {
            return Ok(());
        }
        let requesters = self.active_requesters_of(item_id)?;
        if requesters.is_empty() {
            return Ok(());
        }
        let mut all_watched = true;
        for request in &requesters {
            all_watched &= self.watched_for(request)?.contains(&item_id);
        }
        if all_watched && item.state == ItemState::OnDisk {
            let (on_disk_at, file_added_at): (i64, Option<i64>) = self.db.read()?.query_row(
                "SELECT i.state_changed_at,
                        (SELECT max(added_at) FROM media_file WHERE item_id = i.id AND deleted_at IS NULL)
                   FROM item i WHERE i.id = ?1",
                [item_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            self.transition(item_id, ItemState::Watched, None)?;
            let now_ts = now();
            let floor = on_disk_at.max(file_added_at.unwrap_or(0)).min(now_ts);
            let effective_at = played_at_hint.unwrap_or(now_ts).clamp(floor, now_ts);
            self.db
                .write()
                .execute("UPDATE item SET state_changed_at = ?1 WHERE id = ?2", params![effective_at, item_id])?;
        } else if !all_watched && item.state == ItemState::Watched {
            self.transition(item_id, ItemState::OnDisk, None)?;
        }
        Ok(())
    }

    /// Cancel a request. Items nobody else is waiting for stop being wanted.
    /// A user may cancel their own requests; an admin may cancel any.
    pub fn cancel_request(&self, user_id: i64, is_admin: bool, request_id: i64) -> LifecycleResult<()> {
        let request = self.request(request_id)?;
        if request.user_id != user_id && !is_admin {
            return Err(LifecycleError::NotFound("The request"));
        }
        if request.state != "active" && request.state != "pending" {
            return Ok(());
        }
        self.db.write().execute(
            "UPDATE request SET state = 'cancelled', closed_at = ?1 WHERE id = ?2",
            params![now(), request_id],
        )?;
        self.record(
            "cancelled",
            Some(request.title_id),
            None,
            Some(user_id),
            &format!("Cancelled the request for {}", request.title_name),
        )?;
        for item_id in request.item_ids {
            if self.owner_of(item_id)?.is_some() {
                // Another requester remains; if they already watched it, it may now enter the delete delay.
                self.sync_jit_watch_state(item_id, None)?;
                continue;
            }
            // Its downloads stop, also when its state does not say it is downloading: a search
            // that found nothing new may have called it unavailable while one ran.
            if self.has_unfinished_download(item_id)? {
                self.jobs.enqueue(JOB_CANCEL_DOWNLOAD, json!({"itemId": item_id}), 20)?;
            }
            match self.item_state(item_id)? {
                ItemState::Wanted | ItemState::Unavailable | ItemState::Downloading => {
                    self.transition(item_id, ItemState::NotOnDisk, None)?
                }
                ItemState::OnDisk | ItemState::Watched => {
                    self.sync_jit_watch_state(item_id, None)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Cancel the open requests on a title: every one for an admin, else the user's own. What was
    /// asked for and has no file stops being searched for; files that are there stay. Returns how
    /// many requests were cancelled. A title with none is left as it is.
    pub fn cancel_title_requests(&self, user_id: i64, is_admin: bool, title_id: i64) -> LifecycleResult<usize> {
        let ids: Vec<i64> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT id FROM request WHERE title_id = ?1 AND state IN ('active', 'pending')
                    AND (?2 OR user_id = ?3) ORDER BY id",
            )?;
            stmt.query_map(params![title_id, is_admin, user_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        for id in &ids {
            self.cancel_request(user_id, is_admin, *id)?;
        }
        Ok(ids.len())
    }

    /// The downloads of a title that are not finished, for the caller to stop before `remove_title`.
    pub fn open_downloads(&self, title_id: i64) -> LifecycleResult<Vec<i64>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT d.id FROM download d JOIN item i ON i.id = d.item_id
             WHERE i.title_id = ?1 AND d.state NOT IN ('imported', 'failed', 'cancelled')",
        )?;
        Ok(stmt.query_map([title_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    /// The torrent downloads of a title that still seed after their import.
    pub fn seeding_downloads(&self, title_id: i64) -> LifecycleResult<Vec<i64>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT d.id FROM download d JOIN item i ON i.id = d.item_id WHERE i.title_id = ?1 AND d.seeding = 1",
        )?;
        Ok(stmt.query_map([title_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    /// The titles of a library, by id.
    pub fn titles_of_library(&self, library_id: i64) -> LifecycleResult<Vec<i64>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare("SELECT id FROM title WHERE library_id = ?1 ORDER BY id")?;
        Ok(stmt.query_map([library_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    /// Take every title of a library out of the catalogue, with its requests, releases and
    /// history, so that the library can be removed. The files stay on disk: a person who
    /// removes a library has not asked for the folder to be emptied. Returns how many titles went.
    pub fn forget_library_titles(&self, library_id: i64, by_user: i64) -> LifecycleResult<usize> {
        let library = self.catalog.library(library_id)?;
        let removed = {
            let mut conn = self.db.write();
            let tx = conn.transaction()?;
            // Work that waits for one of the items has nothing left to do.
            tx.execute(
                "DELETE FROM job WHERE state = 'queued' AND json_extract(payload, '$.itemId') IN
                   (SELECT i.id FROM item i JOIN title t ON t.id = i.title_id WHERE t.library_id = ?1)",
                [library_id],
            )?;
            // The rows of the files name the library itself, so they go first.
            tx.execute("DELETE FROM media_file WHERE library_id = ?1", [library_id])?;
            let removed = tx.execute("DELETE FROM title WHERE library_id = ?1", [library_id])?;
            tx.commit()?;
            removed
        };
        if removed > 0 {
            self.record(
                "removed",
                None,
                None,
                Some(by_user),
                &format!("Removed the {removed} titles of the library {}; their files stay on disk", library.name),
            )?;
        }
        Ok(removed)
    }

    /// Take a title out of the catalogue: its files, requests, releases and history all go.
    /// Returns the title's name and how many bytes were freed.
    pub fn remove_title(&self, title_id: i64, by_user: i64) -> LifecycleResult<(String, u64)> {
        let (name, library_id): (String, Option<i64>) = self
            .db
            .read()?
            .query_row("SELECT name, library_id FROM title WHERE id = ?1", [title_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?
            .ok_or(LifecycleError::NotFound("The title"))?;
        if let Some(why) = hands_off::title(&self.db, title_id)? {
            return Err(LifecycleError::Invalid(why));
        }
        let files: Vec<(i64, String, i64)> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT f.library_id, f.path, f.size_bytes FROM media_file f JOIN item i ON i.id = f.item_id
                 WHERE i.title_id = ?1 AND f.deleted_at IS NULL",
            )?;
            stmt.query_map([title_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?
        };
        let mut freed = 0u64;
        for (file_library, relative, size) in files {
            let root = self.catalog.library_path(&self.catalog.library(file_library)?);
            let Some(path) = resolve_inside(&root, &relative) else {
                tracing::error!(path = %relative, "refusing to delete a path outside its library");
                continue;
            };
            // The subtitle files of the video go with it.
            for subtitle in ar_catalog::subtitle_siblings(&path) {
                let _ = std::fs::remove_file(subtitle);
            }
            match std::fs::remove_file(&path) {
                Ok(()) => freed += size.max(0) as u64,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                // The title stays, so the file is not left on disk with nothing that knows of it.
                Err(e) => {
                    return Err(LifecycleError::Invalid(format!(
                        "{name} was not removed: the file {} could not be deleted ({e}).",
                        path.display()
                    )));
                }
            }
            remove_empty_parents(&path, &root);
        }
        // Work that waits for one of its items has nothing left to do.
        self.db.write().execute(
            "DELETE FROM job WHERE state = 'queued'
               AND json_extract(payload, '$.itemId') IN (SELECT id FROM item WHERE title_id = ?1)",
            [title_id],
        )?;
        self.db.write().execute("DELETE FROM title WHERE id = ?1", [title_id])?;
        self.record("removed", None, None, Some(by_user), &format!("Removed {name} from the library"))?;
        if let Some(library_id) = library_id {
            self.jobs.enqueue(JOB_LIBRARY_CHANGED, json!({"libraryId": library_id}), 5)?;
        }
        Ok((name, freed))
    }

    // ----- watch state ------------------------------------------------------

    /// A media server (or the built-in player) marked the item played for this user.
    pub fn record_watched(
        &self,
        user_id: i64,
        item_id: i64,
        played_at: i64,
        media_server_id: Option<i64>,
    ) -> LifecycleResult<()> {
        let item = self.item(item_id)?;
        let first_time = {
            let conn = self.db.write();
            let existed: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM watch_state WHERE user_id = ?1 AND item_id = ?2)",
                params![user_id, item_id],
                |r| r.get(0),
            )?;
            conn.execute(
                "INSERT INTO watch_state (user_id, item_id, played_at, media_server_id) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(user_id, item_id) DO UPDATE SET
                   -- A newer viewing makes a mark like every other of one that came as history.
                   history_at = iif(excluded.played_at > watch_state.played_at, NULL, watch_state.history_at),
                   played_at = max(watch_state.played_at, excluded.played_at)",
                params![user_id, item_id, played_at, media_server_id],
            )?;
            !existed
        };
        // A watched item has no "Continue from" any more: the resume point goes, unless it is newer
        // than the viewing marked here (a media server reporting an old viewing while the person
        // watches it again here).
        self.clear_resume(user_id, item_id, Some(played_at))?;
        if first_time {
            self.record(
                "watched",
                Some(item.title_id),
                Some(item_id),
                Some(user_id),
                &format!("Watched {}", item.title_name),
            )?;
        }
        // Start the delete delay once every active requester on the item has watched it.
        self.sync_jit_watch_state(item_id, Some(played_at))?;
        // Watching an episode moves the user's position, so the next one is fetched at once.
        let requests: Vec<i64> = {
            let conn = self.db.read()?;
            let mut stmt =
                conn.prepare("SELECT id FROM request WHERE user_id = ?1 AND title_id = ?2 AND state = 'active'")?;
            stmt.query_map(params![user_id, item.title_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        for request_id in requests {
            self.top_up(request_id)?;
        }
        Ok(())
    }

    /// Somebody saw the item before it came to AlphaReign. The mark says so and starts nothing: no delete delay, no
    /// next episode, no notice. One that is there stays. Returns whether the mark is new.
    pub fn record_history(&self, user_id: i64, item_id: i64, played_at: i64) -> LifecycleResult<bool> {
        Ok(self.db.write().execute(
            "INSERT INTO watch_state (user_id, item_id, played_at, history_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(user_id, item_id) DO UPDATE SET played_at = excluded.played_at, history_at = excluded.history_at
              WHERE watch_state.history_at IS NOT NULL AND excluded.played_at > watch_state.played_at",
            params![user_id, item_id, played_at, now()],
        )? > 0)
    }

    /// The episodes or albums of a title that a person has watched, by item id.
    pub fn watched_items(&self, user_id: i64, title_id: i64) -> LifecycleResult<Vec<i64>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT w.item_id FROM watch_state w JOIN item i ON i.id = w.item_id
              WHERE w.user_id = ?1 AND i.title_id = ?2 ORDER BY w.item_id",
        )?;
        let ids = stmt.query_map(params![user_id, title_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok(ids)
    }

    /// Mark many items of one title as watched by a person, or as not watched, in one go: a
    /// season seen somewhere else, or a whole series. What the person's request asks for
    /// follows at once: watched episodes are not fetched. Returns how many marks changed.
    pub fn mark_watched_many(
        &self,
        user_id: i64,
        title_id: i64,
        item_ids: &[i64],
        watched: bool,
    ) -> LifecycleResult<usize> {
        let title = self.catalog.title(title_id)?;
        let jit = self.settings.get_bool("jit.enabled") && title.retention == "jit";
        let mut changed = 0;
        for item in title.items.iter().filter(|i| item_ids.contains(&i.id)) {
            if !watched {
                let had: bool = self.db.read()?.query_row(
                    "SELECT EXISTS(SELECT 1 FROM watch_state WHERE user_id = ?1 AND item_id = ?2)",
                    params![user_id, item.id],
                    |r| r.get(0),
                )?;
                self.record_unwatched(user_id, item.id)?;
                changed += usize::from(had);
                continue;
            }
            // A mark that is there keeps its day, unless it is of an earlier viewing than the one
            // an open request is for.
            let first_time = self.db.write().execute(
                "INSERT INTO watch_state (user_id, item_id, played_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(user_id, item_id) DO UPDATE SET played_at = excluded.played_at, history_at = NULL
                  WHERE watch_state.history_at IS NOT NULL OR EXISTS (SELECT 1 FROM request r JOIN item i ON i.title_id = r.title_id
                                 WHERE i.id = excluded.item_id AND r.user_id = excluded.user_id
                                   AND r.state = 'active' AND r.watched_from > watch_state.played_at)",
                params![user_id, item.id, now()],
            )? > 0;
            changed += usize::from(first_time);
            self.clear_resume(user_id, item.id, None)?;
            if jit {
                self.sync_jit_watch_state(item.id, None)?;
            }
        }
        if changed > 0 {
            self.record(
                if watched { "watched" } else { "unwatched" },
                Some(title_id),
                None,
                Some(user_id),
                &format!(
                    "Marked {changed} {} of {} as {}",
                    if changed == 1 { "item" } else { "items" },
                    title.name,
                    if watched { "watched" } else { "not watched" }
                ),
            )?;
        }
        let requests: Vec<i64> = {
            let conn = self.db.read()?;
            let mut stmt =
                conn.prepare("SELECT id FROM request WHERE user_id = ?1 AND title_id = ?2 AND state = 'active'")?;
            stmt.query_map(params![user_id, title_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        for request_id in requests {
            self.top_up(request_id)?;
        }
        Ok(changed)
    }

    /// Forget where a person stopped in an item (all of it, or only a point older than `before`).
    fn clear_resume(&self, user_id: i64, item_id: i64, before: Option<i64>) -> LifecycleResult<()> {
        self.db.write().execute(
            "DELETE FROM play_position WHERE user_id = ?1 AND item_id = ?2 AND (?3 IS NULL OR updated_at <= ?3)",
            params![user_id, item_id, before],
        )?;
        Ok(())
    }

    /// A media server no longer shows the item as played for this user.
    pub fn record_unwatched(&self, user_id: i64, item_id: i64) -> LifecycleResult<()> {
        let removed = self
            .db
            .write()
            .execute("DELETE FROM watch_state WHERE user_id = ?1 AND item_id = ?2", params![user_id, item_id])?;
        // Not watched means from the start: no resume point either.
        self.clear_resume(user_id, item_id, None)?;
        if removed > 0 {
            self.sync_jit_watch_state(item_id, None)?;
        }
        Ok(())
    }

    /// Somebody marked the item as not watched at `at`, which may be long ago (a device that was away
    /// tells it now). What they did with it after that stays: a newer mark, a newer resume point.
    pub fn record_unwatched_at(&self, user_id: i64, item_id: i64, at: i64) -> LifecycleResult<bool> {
        let (removed, newer): (usize, bool) = {
            let conn = self.db.write();
            let removed = conn.execute(
                "DELETE FROM watch_state WHERE user_id = ?1 AND item_id = ?2 AND played_at <= ?3",
                params![user_id, item_id, at],
            )?;
            let newer = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM watch_state WHERE user_id = ?1 AND item_id = ?2)",
                params![user_id, item_id],
                |r| r.get(0),
            )?;
            (removed, newer)
        };
        self.clear_resume(user_id, item_id, Some(at))?;
        if removed > 0 {
            self.sync_jit_watch_state(item_id, None)?;
        }
        Ok(!newer)
    }

    // ----- deletion ---------------------------------------------------------

    /// Items that nobody needs any more, each since when.
    fn waiting_to_go(&self) -> LifecycleResult<Vec<(i64, i64)>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare("SELECT id, state_changed_at FROM item WHERE state = 'watched'")?;
        Ok(stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?)
    }

    /// What becomes of the file of a watched item.
    fn fate_of_watched(&self, item_id: i64, watched_at: i64, item: &ItemRow) -> LifecycleResult<WatchedFate> {
        if hands_off::item(&self.db, item_id)? {
            return Ok(WatchedFate::LeftAlone);
        }
        if !item.jit {
            // The switch or the library policy changed: the file is kept after all.
            return Ok(WatchedFate::Kept);
        }
        let delay = self.settings.get_int("jit.delete_delay_hours").max(0) * 3600;
        let waits = watched_at + delay > now()
            || self.is_item_active(item_id)
            || self.has_pending_offline_download(item_id)?
            // In a library that works a season at a time the file stays until the whole season is watched.
            || !self.season_is_finished(item_id, item)?;
        Ok(if waits { WatchedFate::Waits } else { WatchedFate::Goes })
    }

    /// The items whose files [`Self::sweep`] deletes because they were watched: now, or as soon as nothing keeps
    /// them any more. Changes nothing.
    pub fn goes_when_watched(&self) -> LifecycleResult<Vec<(i64, WatchedFate)>> {
        let mut out = Vec::new();
        for (item_id, watched_at) in self.waiting_to_go()? {
            let fate = self.fate_of_watched(item_id, watched_at, &self.item(item_id)?)?;
            if matches!(fate, WatchedFate::Goes | WatchedFate::Waits) {
                out.push((item_id, fate));
            }
        }
        Ok(out)
    }

    /// Look again at every just-in-time item with a file that somebody asks for: whether everybody has watched it. A
    /// mark does so for its own item; this is for when the rules of many titles change at once.
    pub fn settle_watched(&self, title_id: Option<i64>) -> LifecycleResult<()> {
        let items: Vec<i64> = {
            let conn = self.db.read()?;
            // For one title only its own rows are read.
            let of = if title_id.is_some() { "i.title_id = ?1 AND +i.state" } else { "?1 IS NULL AND i.state" };
            let mut stmt = conn.prepare(&format!(
                "SELECT i.id FROM item i JOIN title t ON t.id = i.title_id LEFT JOIN library l ON l.id = t.library_id
                  WHERE {of} IN ('on_disk', 'watched') AND coalesce(t.retention, l.retention, 'keep') = 'jit'
                    AND EXISTS (SELECT 1 FROM request_item ri JOIN request r ON r.id = ri.request_id
                                 WHERE ri.item_id = i.id AND r.state = 'active')",
            ))?;
            stmt.query_map([title_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        for item_id in items {
            self.sync_jit_watch_state(item_id, None)?;
        }
        Ok(())
    }

    /// Delete the files of watched items whose delay has passed. Run on a schedule.
    pub fn sweep(&self) -> LifecycleResult<SweepReport> {
        // An episode that aired since the last run may now be owed to someone.
        let mut report = SweepReport { newly_wanted: self.top_up_all(None)?, ..Default::default() };
        report.stranded = self.free_stranded()?;
        for (item_id, watched_at) in self.waiting_to_go()? {
            let item = self.item(item_id)?;
            match self.fate_of_watched(item_id, watched_at, &item)? {
                WatchedFate::LeftAlone | WatchedFate::Waits => {}
                WatchedFate::Kept => {
                    self.transition(item_id, ItemState::OnDisk, None)?;
                    report.kept_after_switch_off += 1;
                }
                WatchedFate::Goes => {
                    let (files, bytes) = self.delete_item_files(item_id, &item, "Deleted the watched file of")?;
                    report.deleted_files += files;
                    report.freed_bytes += bytes;
                }
            }
        }
        let (files, bytes) = self.make_room()?;
        report.deleted_files += files;
        report.freed_bytes += bytes;
        report.freed_for_space = bytes;
        Ok(report)
    }

    /// Items marked downloading that have no download on its way: their own downloads are all
    /// over, and the pack they waited for is over too (or gone). A pack that held less than it
    /// was taken for left them so before 0.1.11. They are wanted again and searched for. An item
    /// with a download still on its way is never touched, and one whose download ended in the
    /// last ten minutes is left to its import. Returns how many were freed.
    pub fn free_stranded(&self) -> LifecycleResult<usize> {
        let settled = now() - 600;
        let stranded: Vec<i64> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT i.id FROM item i
                  WHERE i.state = 'downloading'
                    AND NOT EXISTS (SELECT 1 FROM download d WHERE d.item_id = i.id
                                     AND (d.state NOT IN ('imported', 'failed', 'cancelled')
                                          OR coalesce(d.finished_at, 0) > ?1))
                    AND NOT EXISTS (SELECT 1 FROM download p WHERE p.id = i.pack_download_id
                                     AND (p.state NOT IN ('imported', 'failed', 'cancelled')
                                          OR coalesce(p.finished_at, 0) > ?1))",
            )?;
            stmt.query_map([settled], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        for item_id in &stranded {
            self.db.write().execute("UPDATE item SET pack_download_id = NULL WHERE id = ?1", [item_id])?;
            self.transition(*item_id, ItemState::Wanted, Some("The release it waited for did not bring it."))?;
            self.jobs.enqueue(JOB_SEARCH_ITEM, json!({"itemId": item_id}), SEARCH_REGULAR_PRIORITY)?;
        }
        if !stranded.is_empty() {
            tracing::warn!(
                count = stranded.len(),
                "episodes marked downloading had no download on its way; searching for them again"
            );
        }
        Ok(stranded.len())
    }

    /// Tie a file that is in a library folder to a movie, an episode or an album by hand: for a
    /// file the look through the folder could not recognise. The file is not moved or renamed.
    pub fn adopt_file(&self, library_id: i64, relative: &str, item_id: i64, by_user: i64) -> LifecycleResult<()> {
        let library = self.catalog.library(library_id)?;
        let root = self.catalog.library_path(&library);
        let relative = relative.trim().trim_start_matches('/');
        let path = resolve_inside(&root, relative)
            .filter(|path| path.is_file())
            .ok_or_else(|| LifecycleError::Invalid("That file is not in the library folder.".into()))?;
        let item = self.item(item_id)?;
        if item.library_id != Some(library_id) {
            return Err(LifecycleError::Invalid(format!(
                "{} is not in the library {}.",
                item.title_name, library.name
            )));
        }
        let (taken, has_file): (bool, bool) = self.db.read()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM media_file WHERE library_id = ?1 AND path = ?2 AND deleted_at IS NULL),
                    EXISTS(SELECT 1 FROM media_file WHERE item_id = ?3 AND deleted_at IS NULL)",
            params![library_id, relative, item_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if taken {
            return Err(LifecycleError::Invalid("AlphaReign knows that file already.".into()));
        }
        if has_file {
            return Err(LifecycleError::Invalid(format!(
                "{} has a file already. Delete that one first, or choose another episode.",
                item.title_name
            )));
        }
        if !item.state.can_become(ItemState::OnDisk) {
            return Err(LifecycleError::Invalid(format!(
                "{} is {} now, so a file cannot be added to it.",
                item.title_name,
                item.state.as_str().replace('_', " ")
            )));
        }
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if hands_off::library(&self.db, library_id)? {
            // The old app put it there: it is left alone like what the import brought.
            self.db.write().execute(
                "INSERT OR IGNORE INTO hands_off_item (item_id, at)
                     SELECT ?1, ?2 WHERE NOT EXISTS (SELECT 1 FROM hands_off WHERE item_id = ?1)",
                [item_id, now()],
            )?;
        }
        self.db.write().execute(
            "INSERT INTO media_file (item_id, library_id, path, size_bytes, release_name, added_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![item_id, library_id, relative, size as i64, name, now()],
        )?;
        self.transition(item_id, ItemState::OnDisk, None)?;
        self.record(
            "imported",
            Some(item.title_id),
            Some(item_id),
            Some(by_user),
            &format!("Tied the file {name} to {} by hand", item.title_name),
        )?;
        self.jobs.enqueue(JOB_LIBRARY_CHANGED, json!({"libraryId": library_id, "titleId": item.title_id}), 5)?;
        Ok(())
    }

    /// Notice files that were deleted outside AlphaReign, in Plex or by hand: the item stops counting
    /// as on disk. A library whose folder is missing or empty, or where most files are gone at
    /// once, is left alone: that is a disk that is not connected, not files that were deleted.
    pub fn forget_vanished_files(&self) -> LifecycleResult<VanishedReport> {
        let mut report = VanishedReport::default();
        for library in self.catalog.libraries()? {
            let root = self.catalog.library_path(&library);
            let has_content = std::fs::read_dir(&root).is_ok_and(|mut entries| entries.next().is_some());
            let files: Vec<(i64, String)> = {
                let conn = self.db.read()?;
                let mut stmt =
                    conn.prepare("SELECT item_id, path FROM media_file WHERE library_id = ?1 AND deleted_at IS NULL")?;
                stmt.query_map([library.id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?
            };
            if files.is_empty() {
                continue;
            }
            let mut present = std::collections::HashSet::new();
            let mut missing = std::collections::HashSet::new();
            let mut missing_files = 0usize;
            for (item_id, relative) in &files {
                if resolve_inside(&root, relative).is_some_and(|path| path.exists()) {
                    present.insert(*item_id);
                } else {
                    missing.insert(*item_id);
                    missing_files += 1;
                }
            }
            if missing_files == 0 {
                continue;
            }
            if !has_content || (missing_files > 10 && missing_files * 2 > files.len()) {
                tracing::warn!(library = %library.name, missing = missing_files, of = files.len(),
                    "many files of a library are not there; its disk may not be connected, so nothing is changed");
                report.skipped_libraries.push(library.name.clone());
                continue;
            }
            // An item with one file left (an album with a track gone) still counts as on disk.
            for item_id in missing.difference(&present).copied() {
                let _names = self.hold_names();
                // It may have got another name since.
                if self.has_a_file(item_id)? {
                    continue;
                }
                let item = self.item(item_id)?;
                if !matches!(item.state, ItemState::OnDisk | ItemState::Watched) {
                    continue;
                }
                if hands_off::item(&self.db, item_id)? {
                    // The old app renamed or replaced it. What lies beside it, and its folder, are that app's.
                    self.db.write().execute(
                        "UPDATE media_file SET deleted_at = ?1 WHERE item_id = ?2 AND deleted_at IS NULL",
                        params![now(), item_id],
                    )?;
                } else {
                    self.unlink_files(item_id, &item)?;
                }
                self.transition(item_id, ItemState::Deleted, Some("The file was deleted outside AlphaReign"))?;
                self.record(
                    "deleted",
                    Some(item.title_id),
                    Some(item_id),
                    None,
                    &format!("The file of {} was deleted outside AlphaReign", item.title_name),
                )?;
                report.gone += 1;
            }
        }
        if report.gone > 0 {
            // A request that still owes one of them asks for it again.
            report.wanted_again = self.top_up_all(None)?;
        }
        Ok(report)
    }

    /// Whether a file of an item is there now.
    fn has_a_file(&self, item_id: i64) -> LifecycleResult<bool> {
        let files: Vec<(i64, String)> = {
            let conn = self.db.read()?;
            let mut stmt =
                conn.prepare("SELECT library_id, path FROM media_file WHERE item_id = ?1 AND deleted_at IS NULL")?;
            stmt.query_map([item_id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?
        };
        for (library, path) in files {
            let root = self.catalog.library_path(&self.catalog.library(library)?);
            if resolve_inside(&root, &path).is_some_and(|path| path.exists()) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// False only for an episode in a library that works a season at a time, while an active
    /// requester still has unwatched aired episodes in that season within their request scope.
    fn season_is_finished(&self, item_id: i64, item: &ItemRow) -> LifecycleResult<bool> {
        let by_season = match item.library_id {
            Some(id) => self.catalog.library(id)?.by_season,
            None => false,
        };
        if !by_season {
            return Ok(true);
        }
        let title = self.catalog.title(item.title_id)?;
        let Some(me) = title.items.iter().find(|i| i.id == item_id && i.kind == "episode") else {
            return Ok(true);
        };
        let today = ar_catalog::today();
        for req in &self.active_requesters_of(item_id)? {
            let watched = self.watched_for(req)?;
            let unfinished = title.items.iter().any(|other| {
                other.kind == "episode"
                    && other.season_number == me.season_number
                    && req.asks_for(other)
                    && (other.has_aired(&today) || matches!(other.state.as_str(), "on_disk" | "downloading" | "wanted"))
                    && !matches!(other.state.as_str(), "watched" | "deleted")
                    && !watched.contains(&other.id)
            });
            if unfinished {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// How many bytes must go: the larger of what the free-space reserve lacks and what the
    /// libraries are over their limit by. 0 when there is room.
    pub fn space_needed(&self) -> LifecycleResult<u64> {
        const GB: u64 = 1024 * 1024 * 1024;
        let reserve = self.settings.get_int("storage.min_free_gb").max(0) as u64 * GB;
        let budget = self.settings.get_int("storage.budget_gb").max(0) as u64 * GB;
        let root = self.catalog.libraries_root();
        // A disk that cannot be measured (a folder that is not there yet) is not seen as full.
        let short = fs4::available_space(&root).map(|free| reserve.saturating_sub(free)).unwrap_or(0);
        let used: i64 = self.db.read()?.query_row(
            // Kept versions are not counted: else making one would delete an original before its time.
            "SELECT coalesce(sum(size), 0) FROM (SELECT max(size_bytes) AS size FROM media_file WHERE deleted_at IS NULL GROUP BY library_id, path)",
            [],
            |r| r.get(0),
        )?;
        let over = if budget > 0 { (used.max(0) as u64).saturating_sub(budget) } else { 0 };
        Ok(short.max(over))
    }

    /// The room that is to stay free on every disk, in bytes.
    pub fn least_free(&self) -> u64 {
        self.settings.get_int("storage.min_free_gb").max(0) as u64 * 1024 * 1024 * 1024
    }

    /// Whether a download of this size fits into a library with every replaced file still kept: beside what other
    /// downloads have yet to fetch, and with the minimum free space left. `unpacked`: it lies there twice for a while.
    pub fn fits_beside_kept_files(&self, library_id: i64, bytes: i64, unpacked: bool) -> LifecycleResult<bool> {
        let least = self.least_free();
        let to_come = self.bytes_to_come()?;
        let needed = replaced::needed(bytes, unpacked, to_come).saturating_add(least);
        let library = self.catalog.library_path(&self.catalog.library(library_id)?);
        // A disk that cannot be measured is not seen as full.
        let has_room = |folder: &Path| fs4::available_space(folder).map_or(true, |free| free >= needed);
        Ok(has_room(&self.catalog.libraries_root()) && has_room(&library))
    }

    /// What the downloads on their way still have to fetch, and what is still to be written of other files.
    fn bytes_to_come(&self) -> LifecycleResult<i64> {
        let fetched: i64 = self.db.read()?.query_row(
            "SELECT coalesce(sum(max(total_bytes - done_bytes, 0)), 0) FROM download
              WHERE state NOT IN ('imported', 'failed', 'cancelled')",
            [],
            |r| r.get(0),
        )?;
        Ok(fetched.saturating_add(i64::try_from(self.still_written(None)).unwrap_or(i64::MAX)))
    }

    /// Keep room for a file that is about to be written, such as a conversion whose original stays.
    pub fn room_for_file(&self, file: &Path, bytes: u64) -> RoomForFile {
        self.writing.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).insert(file.to_path_buf(), bytes);
        RoomForFile { writing: self.writing.clone(), file: file.to_path_buf() }
    }

    fn still_written(&self, except: Option<&Path>) -> u64 {
        let writing = self.writing.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let others = writing.iter().filter(|(file, _)| except != Some(file.as_path()));
        others.map(|(file, bytes)| bytes.saturating_sub(std::fs::metadata(file).map_or(0, |meta| meta.len()))).sum()
    }

    /// How much of the free room is not there for a file that is written beside one that stays: what is to stay free,
    /// what the downloads still fetch and unpack, and what other files that are being written still need.
    pub fn room_spoken_for(&self, own: Option<&Path>) -> LifecycleResult<u64> {
        // An archive lies there twice from its unpacking to its import.
        let downloads: i64 = self.db.read()?.query_row(
            "SELECT coalesce(sum(max(total_bytes - done_bytes, 0) + iif(protocol = 'usenet' AND state != 'importing', total_bytes, 0)), 0)
               FROM download WHERE state NOT IN ('imported', 'failed', 'cancelled')",
            [],
            |r| r.get(0),
        )?;
        Ok(self.least_free().saturating_add(downloads.max(0) as u64).saturating_add(self.still_written(own)))
    }

    /// How many bytes are free for a library beside the minimum free space and what is still to come: on its own disk or on that
    /// of the downloads, whichever has less. None when neither can be measured.
    pub fn free_beside_kept_files(&self, library_id: i64) -> LifecycleResult<Option<i64>> {
        let least = i64::try_from(self.least_free()).unwrap_or(i64::MAX);
        let taken = least.saturating_add(self.bytes_to_come()?);
        let library = self.catalog.library_path(&self.catalog.library(library_id)?);
        let free = [self.catalog.libraries_root(), library].iter().filter_map(|f| fs4::available_space(f).ok()).min();
        Ok(free.map(|free| i64::try_from(free).unwrap_or(i64::MAX).saturating_sub(taken)))
    }

    /// Delete replaced files before their 30 days are over, when a disk has less than the minimum free space or a
    /// download waits for room that they take. Never those of a library whose takeover is not done for 30 days.
    fn make_room_in_replaced(&self) -> LifecycleResult<(usize, u64)> {
        let least = self.least_free();
        // A download needs room for itself and for what is unpacked from it. A season pack for a dub has to fit beside
        // what is kept: nothing goes for it.
        let waits: i64 = self.db.read()?.query_row(
            "SELECT coalesce(max(total_bytes), 0) * 2 FROM download
              WHERE state = 'queued' AND error LIKE 'not enough disk space%'
                AND NOT EXISTS (SELECT 1 FROM pack_item p WHERE p.download_id = download.id)",
            [],
            |r| r.get(0),
        )?;
        let downloads_on = replaced::disk_of(&self.catalog.libraries_root());
        let mut rooms = Vec::new();
        for library in self.catalog.libraries()? {
            if !replaced::may_go(&self.db, library.id, now())? {
                continue;
            }
            let library_root = self.catalog.library_path(&library);
            let more = if replaced::disk_of(&library_root) == downloads_on { waits.max(0) as u64 } else { 0 };
            rooms.push(replaced::Room { library_root, least, wanted: least.saturating_add(more) });
        }
        Ok(replaced::make_room(&rooms, &|folder| fs4::available_space(folder).ok()))
    }

    /// Items whose files go first when room is needed, in that order. Whether one may go [`Self::may_go_for_room`] says.
    fn first_to_go(&self) -> LifecycleResult<Vec<i64>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT i.id FROM item i
             WHERE i.state = 'watched'
                -- A file AlphaReign fetched for a request that has since ended. A file that was never
                -- requested (one found in the folder, or kept from a season pack) is not AlphaReign's to delete.
                OR (i.state = 'on_disk'
                    AND EXISTS (SELECT 1 FROM request_item ri WHERE ri.item_id = i.id)
                    AND NOT EXISTS (
                      SELECT 1 FROM request_item ri JOIN request r ON r.id = ri.request_id
                       WHERE ri.item_id = i.id AND r.state = 'active'))
             ORDER BY (i.state != 'watched'), i.state_changed_at, i.id",
        )?;
        Ok(stmt.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    fn may_go_for_room(&self, item_id: i64, item: &ItemRow) -> LifecycleResult<bool> {
        Ok(item.jit
            && !self.is_item_active(item_id)
            && !self.has_pending_offline_download(item_id)?
            && !hands_off::item(&self.db, item_id)?
            && !self.still_to_be_asked_for(item_id)?
            // Deleting it would give no room: a torrent that seeds holds the same file.
            && !self.only_linked_files(item_id)?)
    }

    /// The takeover has reached its title, and has not asked yet for what the old app waited for (docs/takeover.md).
    fn still_to_be_asked_for(&self, item_id: i64) -> LifecycleResult<bool> {
        Ok(self.db.read()?.query_row(
            "SELECT EXISTS (SELECT 1 FROM takeover_go_title t JOIN item i ON i.title_id = t.title_id
                             WHERE i.id = ?1 AND t.state = 'free')",
            [item_id],
            |r| r.get(0),
        )?)
    }

    /// The items whose files [`Self::make_room`] deletes, besides `gone`, which free so many bytes by themselves.
    /// Changes nothing.
    pub fn goes_for_room(&self, gone: &std::collections::HashSet<i64>, freed: u64) -> LifecycleResult<Vec<i64>> {
        let needed = self.space_needed()?.saturating_sub(freed);
        let mut out = Vec::new();
        if needed == 0 || !self.settings.get_bool("jit.enabled") {
            return Ok(out);
        }
        let mut freed = 0;
        for item_id in self.first_to_go()? {
            if freed >= needed {
                break;
            }
            if gone.contains(&item_id) || !self.may_go_for_room(item_id, &self.item(item_id)?)? {
                continue;
            }
            let bytes: i64 = self.db.read()?.query_row(
                "SELECT coalesce(sum(size_bytes), 0) FROM media_file WHERE item_id = ?1 AND deleted_at IS NULL",
                [item_id],
                |r| r.get(0),
            )?;
            freed += bytes.max(0) as u64;
            out.push(item_id);
        }
        Ok(out)
    }

    /// Make room when the disk is too full or the libraries are over their limit: first replaced files that are
    /// kept for a while, in every library, when the disk is too full. Then only files in
    /// just-in-time libraries go, in this order: files that were watched and wait out the delete
    /// delay, then files nobody asks for any more, each oldest first. Returns files and bytes freed.
    pub fn make_room(&self) -> LifecycleResult<(usize, u64)> {
        // Before anything else, files that were replaced and are only kept for a while.
        let (files, freed) = self.make_room_in_replaced()?;
        if files > 0 {
            // Some disks count the room only a little later: the next run sees whether more is needed.
            return Ok((files, freed));
        }
        let needed = self.space_needed()?;
        if needed == 0 || !self.settings.get_bool("jit.enabled") {
            return Ok((0, 0));
        }
        let (mut files, mut freed) = (0usize, 0u64);
        for item_id in self.first_to_go()? {
            if freed >= needed {
                break;
            }
            let item = self.item(item_id)?;
            if !self.may_go_for_room(item_id, &item)? {
                continue;
            }
            let (count, bytes) = self.delete_item_files(item_id, &item, "Made room: deleted the file of")?;
            files += count;
            freed += bytes;
        }
        if freed < needed {
            tracing::warn!(
                needed_mb = needed / 1_048_576,
                freed_mb = freed / 1_048_576,
                "the disk is too full and nothing more may be deleted: the rest is kept files or files someone waits to watch"
            );
        }
        Ok((files, freed))
    }

    /// An admin removes an item's file by hand, for example because it is a bad copy.
    ///
    /// With `block` the release the file came from is put on the blocklist, so it is not taken
    /// again. With `search_again` the item is wanted again and searched for at once.
    /// Returns the bytes freed.
    pub fn remove_file(&self, item_id: i64, by_user: i64, search_again: bool, block: bool) -> LifecycleResult<u64> {
        let item = self.item(item_id)?;
        if !matches!(item.state, ItemState::OnDisk | ItemState::Watched) {
            return Err(LifecycleError::Invalid("There is no file to delete.".into()));
        }
        if hands_off::item(&self.db, item_id)? {
            return Err(LifecycleError::Invalid(hands_off::reason(&item.title_name)));
        }
        // Before anything is changed: the release must not end up blocked while its file stays.
        if self.is_item_active(item_id) {
            return Err(LifecycleError::Invalid(
                "Someone is watching this right now. Stop that playback first, or try again later.".into(),
            ));
        }
        if block {
            self.db.write().execute(
                "INSERT INTO blocklist (item_id, guid, release_title, reason, at, protocol)
                 SELECT r.item_id, r.guid, r.title, 'Removed by hand', ?1, r.protocol
                   FROM release r JOIN media_file f ON f.item_id = r.item_id AND f.release_name = r.title
                  WHERE r.item_id = ?2 AND f.deleted_at IS NULL
                    AND NOT EXISTS (SELECT 1 FROM blocklist b WHERE b.guid = r.guid)
                  GROUP BY r.guid",
                params![now(), item_id],
            )?;
            self.db.write().execute(
                "UPDATE release SET rejected_reason = 'It was removed by hand'
                  WHERE item_id = ?1 AND title IN (SELECT release_name FROM media_file
                                                    WHERE item_id = ?1 AND deleted_at IS NULL)",
                [item_id],
            )?;
        }
        let (_, bytes, complete, library_id) = self.unlink_files(item_id, &item)?;
        if !complete {
            return Err(LifecycleError::Invalid(
                "The file could not be deleted. The reason is shown at the item and in the log.".into(),
            ));
        }
        self.transition(item_id, ItemState::Deleted, None)?;
        let episode: Option<(i64, i64)> = self
            .db
            .read()?
            .query_row(
                "SELECT season_number, episode_number FROM item WHERE id = ?1 AND kind = 'episode'",
                [item_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let what = match episode {
            Some((season, number)) => format!("{} S{season:02}E{number:02}", item.title_name),
            None => item.title_name.clone(),
        };
        self.record(
            "deleted",
            Some(item.title_id),
            Some(item_id),
            Some(by_user),
            &format!("Removed the file of {what} by hand ({} MB freed)", bytes / 1_048_576),
        )?;
        self.jobs.enqueue(JOB_LIBRARY_CHANGED, json!({"libraryId": library_id, "titleId": item.title_id}), 5)?;
        if search_again {
            self.transition(item_id, ItemState::Wanted, None)?;
            self.jobs.enqueue(JOB_SEARCH_ITEM, json!({"itemId": item_id}), 20)?;
        }
        Ok(bytes)
    }

    /// Keep in the history that a person had the folders of a title made. Nobody is notified of it.
    pub fn record_folders_made(&self, title_id: i64, by_user: Option<i64>, message: &str) -> LifecycleResult<()> {
        self.db.write().execute(
            "INSERT INTO history (at, kind, title_id, user_id, message) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![now(), FOLDERS_MADE, title_id, by_user, message],
        )?;
        Ok(())
    }

    /// Whether the folders of a title stay when they are empty: a person had them made to put files
    /// in, at most [`KEEP_MADE_FOLDERS_DAYS`] days ago.
    pub fn keeps_empty_folders(&self, title_id: i64) -> LifecycleResult<bool> {
        Ok(self.db.read()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM history WHERE title_id = ?1 AND kind = ?2 AND at > ?3)",
            params![title_id, FOLDERS_MADE, now() - KEEP_MADE_FOLDERS_DAYS * 86_400],
            |r| r.get(0),
        )?)
    }

    /// Move a title to another library that can hold its kind: a movie to another movie
    /// library, a series to a series or anime library, an artist to another music library.
    ///
    /// Its files go to the same place in the new library's folder, and from then on the title
    /// follows the new library: its quality, its preferences, and whether files are kept.
    /// Nothing is changed when a file cannot be moved. Returns how many files or folders moved.
    pub fn move_title(&self, title_id: i64, to_library_id: i64, by_user: i64) -> LifecycleResult<usize> {
        let (kind, name, from_id): (String, String, Option<i64>) = self
            .db
            .read()?
            .query_row("SELECT kind, name, library_id FROM title WHERE id = ?1", [title_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()?
            .ok_or(LifecycleError::NotFound("The title"))?;
        let to = self.catalog.library(to_library_id)?;
        if from_id == Some(to.id) {
            return Err(LifecycleError::Invalid(format!("{name} is already in {}.", to.name)));
        }
        if let Some(why) = hands_off::title(&self.db, title_id)? {
            return Err(LifecycleError::Invalid(why));
        }
        if !Catalog::library_fits(&kind, &to.kind) {
            return Err(LifecycleError::Invalid(format!(
                "{name} cannot go in {}: that library holds another kind.",
                to.name
            )));
        }
        // A file that is being put in place right now would land in the folder the title just left.
        let importing: bool = self.db.read()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM download d JOIN item i ON i.id = d.item_id
                            WHERE i.title_id = ?1 AND d.state = 'importing')",
            [title_id],
            |r| r.get(0),
        )?;
        if importing {
            return Err(LifecycleError::Invalid(format!(
                "A download of {name} is being put in its folder right now. Try again in a moment."
            )));
        }

        let from = from_id.map(|id| self.catalog.library(id)).transpose()?;
        let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut moved_versions: Vec<(PathBuf, PathBuf)> = Vec::new();
        if let Some(from) = &from {
            let from_root = self.catalog.library_path(from);
            let to_root = self.catalog.library_path(&to);
            let plan = self.plan_move(title_id, from.id, &from_root, &to_root, &to.name)?;
            for (source, target) in plan {
                if let Err(error) = move_path(&source, &target) {
                    // Put back what was moved already, so the title is whole in one place.
                    for (source, target) in moved.iter().rev() {
                        let _ = move_path(target, source);
                    }
                    return Err(LifecycleError::Invalid(format!(
                        "{} could not be moved to {}: {error}. Nothing was changed.",
                        source.display(),
                        to.name
                    )));
                }
                moved.push((source, target));
            }
            // Move kept versions (.alphareign-versions/<file>-<profile>) alongside the title.
            let version_folders: Vec<String> = {
                let conn = self.db.read()?;
                let mut stmt = conn.prepare(
                    "SELECT folder FROM media_version
                      WHERE folder IS NOT NULL
                        AND media_file_id IN (SELECT id FROM media_file WHERE item_id IN (SELECT id FROM item WHERE title_id = ?1))",
                )?;
                stmt.query_map([title_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
            };
            for folder in version_folders {
                let source = from_root.join(&folder);
                let target = to_root.join(&folder);
                if source.exists() && source != target {
                    if let Err(error) = move_path(&source, &target) {
                        for (s, t) in moved_versions.iter().rev() {
                            let _ = move_path(t, s);
                        }
                        for (s, t) in moved.iter().rev() {
                            let _ = move_path(t, s);
                        }
                        return Err(LifecycleError::Invalid(format!(
                            "{} could not be moved to {}: {error}. Nothing was changed.",
                            source.display(),
                            to.name
                        )));
                    }
                    moved_versions.push((source, target));
                }
            }
            if !moved_versions.is_empty() {
                ar_db::hide_folder(&to_root.join(".alphareign-versions"));
                ar_db::remove_hidden_folder(&from_root.join(".alphareign-versions"));
            }
            for (source, _) in &moved {
                remove_empty_parents(source, &from_root);
            }
        }

        {
            let mut conn = self.db.write();
            let tx = conn.transaction()?;
            tx.execute("UPDATE title SET library_id = ?1 WHERE id = ?2", params![to.id, title_id])?;
            // The rows of files that were deleted earlier go too: they are the title's history.
            tx.execute(
                "UPDATE media_file SET library_id = ?1 WHERE item_id IN (SELECT id FROM item WHERE title_id = ?2)",
                params![to.id, title_id],
            )?;
            tx.execute(
                "UPDATE media_version SET library_id = ?1
                  WHERE media_file_id IN (SELECT id FROM media_file WHERE item_id IN (SELECT id FROM item WHERE title_id = ?2))",
                params![to.id, title_id],
            )?;
            tx.commit()?;
        }
        let from_name = from.as_ref().map_or("no library", |library| library.name.as_str());
        self.record(
            "moved",
            Some(title_id),
            None,
            Some(by_user),
            &format!("Moved {name} from {from_name} to {}", to.name),
        )?;
        // The media servers look at both folders again.
        if let Some(from) = &from {
            self.jobs.enqueue(JOB_LIBRARY_CHANGED, json!({"libraryId": from.id, "titleId": title_id}), 5)?;
        }
        self.jobs.enqueue(JOB_LIBRARY_CHANGED, json!({"libraryId": to.id, "titleId": title_id}), 5)?;
        // The new library may keep more ahead, or keep everything.
        self.top_up_all(Some(title_id))?;
        Ok(moved.len())
    }

    /// What has to be renamed to take a title's files from one library folder to another:
    /// pairs of (from, to). The title's own folder goes as a whole, with everything in it, when
    /// no other title has files there and the new library has no folder of that name. Otherwise
    /// each file goes by itself, with its subtitle files. An error when a file is in the way.
    fn plan_move(
        &self,
        title_id: i64,
        from_library: i64,
        from_root: &Path,
        to_root: &Path,
        to_name: &str,
    ) -> LifecycleResult<Vec<(PathBuf, PathBuf)>> {
        let (own, others): (Vec<String>, Vec<String>) = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT DISTINCT f.path, i.title_id = ?1 FROM media_file f JOIN item i ON i.id = f.item_id
                  WHERE f.library_id = ?2 AND f.deleted_at IS NULL",
            )?;
            let rows: Vec<(String, bool)> = stmt
                .query_map(params![title_id, from_library], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let (own, others): (Vec<_>, Vec<_>) = rows.into_iter().partition(|(_, mine)| *mine);
            (own.into_iter().map(|(path, _)| path).collect(), others.into_iter().map(|(path, _)| path).collect())
        };
        let top = |path: &str| path.split('/').next().unwrap_or(path).to_string();
        let mut plan: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut folders_done: Vec<String> = Vec::new();
        for relative in &own {
            let folder = top(relative);
            let in_folder = relative.contains('/');
            if in_folder && folders_done.contains(&folder) {
                continue;
            }
            let (Some(source), Some(target)) = (resolve_inside(from_root, relative), resolve_inside(to_root, relative))
            else {
                continue;
            };
            let shared = others.iter().any(|other| other.contains('/') && top(other) == folder);
            if in_folder
                && !shared
                && let (Some(source_folder), Some(target_folder)) =
                    (resolve_inside(from_root, &folder), resolve_inside(to_root, &folder))
                && source_folder.is_dir()
                && !target_folder.exists()
            {
                folders_done.push(folder);
                plan.push((source_folder, target_folder));
                continue;
            }
            // A file that is gone from disk has nothing to move; the hourly check will notice it.
            if !source.exists() {
                continue;
            }
            let Some(target_folder) = target.parent() else { continue };
            for file in std::iter::once(source.clone()).chain(ar_catalog::subtitle_siblings(&source)) {
                let Some(file_name) = file.file_name() else { continue };
                let target = target_folder.join(file_name);
                if target.exists() {
                    return Err(LifecycleError::Invalid(format!(
                        "{to_name} already has a file at {}. Move or remove that file first.",
                        target.display()
                    )));
                }
                plan.push((file, target));
            }
        }
        Ok(plan)
    }

    /// Make items wanted and search for them at once: an admin asked for them by hand.
    /// Items that have a file or a download are left alone. Returns how many are searched for.
    pub fn search_items(&self, item_ids: &[i64]) -> LifecycleResult<usize> {
        let mut started = 0;
        for &item_id in item_ids {
            if !self.want_item(item_id)? {
                continue;
            }
            self.jobs.enqueue(JOB_SEARCH_ITEM, json!({"itemId": item_id}), 20)?;
            started += 1;
        }
        Ok(started)
    }

    /// Make one item wanted, for a search somebody starts by hand. False when it has a file or a
    /// download, which stay as they are.
    pub fn want_item(&self, item_id: i64) -> LifecycleResult<bool> {
        let item = self.item(item_id)?;
        if hands_off::item(&self.db, item_id)? {
            self.may_be_asked_for(item.title_id)?;
            return Ok(false);
        }
        match item.state {
            ItemState::NotOnDisk | ItemState::Deleted | ItemState::Unavailable => {
                self.transition(item_id, ItemState::Wanted, None)?;
                Ok(true)
            }
            state => Ok(state == ItemState::Wanted),
        }
    }

    /// True when the item has files and each of them has another name on the disk (a hard link).
    fn only_linked_files(&self, item_id: i64) -> LifecycleResult<bool> {
        let files: Vec<(i64, String)> = {
            let conn = self.db.read()?;
            let mut stmt =
                conn.prepare("SELECT library_id, path FROM media_file WHERE item_id = ?1 AND deleted_at IS NULL")?;
            stmt.query_map([item_id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?
        };
        for (library_id, relative) in &files {
            let root = self.catalog.library_path(&self.catalog.library(*library_id)?);
            if !resolve_inside(&root, relative).is_some_and(|path| has_other_links(&path)) {
                return Ok(false);
            }
        }
        Ok(!files.is_empty())
    }

    /// Take an item's files off the disk and mark them deleted. Gives the number of files, the
    /// bytes freed, whether every file could be deleted, and the library.
    fn unlink_files(&self, item_id: i64, item: &ItemRow) -> LifecycleResult<(usize, u64, bool, i64)> {
        let Some(library_id) = item.library_id else {
            return Err(LifecycleError::Invalid(format!("{} is not in a library.", item.title_name)));
        };
        if hands_off::item(&self.db, item_id)? {
            return Err(LifecycleError::Invalid(hands_off::reason(&item.title_name)));
        }
        let library = self.catalog.library(library_id)?;
        let root = self.catalog.library_path(&library);
        let files: Vec<(i64, String, i64)> = {
            let conn = self.db.read()?;
            let mut stmt =
                conn.prepare("SELECT id, path, size_bytes FROM media_file WHERE item_id = ?1 AND deleted_at IS NULL")?;
            stmt.query_map([item_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?
        };

        let (mut count, mut bytes) = (0usize, 0u64);
        for (file_id, relative, size) in files {
            // Do not delete a file while anyone is streaming any item backed by it.
            let shared_items: Vec<i64> = {
                let conn = self.db.read()?;
                let mut stmt = conn.prepare(
                    "SELECT DISTINCT item_id FROM media_file WHERE path = ?1 AND library_id = ?2 AND deleted_at IS NULL",
                )?;
                stmt.query_map(params![relative, library_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
            };
            if shared_items.iter().any(|id| self.is_item_active(*id)) {
                return Ok((count, bytes, false, library_id));
            }
            // A file that holds two episodes stays on disk until the other one is done with it too.
            let shared = shared_items.iter().filter(|&&id| id != item_id).count();
            if shared > 0 {
                self.db
                    .write()
                    .execute("UPDATE media_file SET deleted_at = ?1 WHERE id = ?2", params![now(), file_id])?;
                continue;
            }
            let mut freed = size.max(0) as u64;
            match resolve_inside(&root, &relative) {
                Some(path) => {
                    if has_other_links(&path) {
                        freed = 0;
                    }
                    // The subtitle files of the video go with it.
                    for subtitle in ar_catalog::subtitle_siblings(&path) {
                        let _ = std::fs::remove_file(subtitle);
                    }
                    match std::fs::remove_file(&path) {
                        Ok(()) => {}
                        // Already gone is the result we wanted.
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                        Err(e) => {
                            tracing::error!(path = %path.display(), error = %e, "could not delete a watched file");
                            self.db.write().execute(
                                "UPDATE item SET state_detail = ?1 WHERE id = ?2",
                                params![format!("Could not delete the file: {e}"), item_id],
                            )?;
                            return Ok((count, bytes, false, library_id));
                        }
                    }
                    remove_album_leftovers(&path, &root);
                    if !self.keeps_empty_folders(item.title_id)? {
                        remove_empty_parents(&path, &root);
                    }
                }
                None => {
                    tracing::error!(file = file_id, path = %relative, "refusing to delete a path outside its library")
                }
            }
            self.db.write().execute("UPDATE media_file SET deleted_at = ?1 WHERE id = ?2", params![now(), file_id])?;
            count += 1;
            bytes += freed;
        }
        Ok((count, bytes, true, library_id))
    }

    /// Remove an item's files from disk and close its requester's request. Metadata stays.
    fn delete_item_files(&self, item_id: i64, item: &ItemRow, what: &str) -> LifecycleResult<(usize, u64)> {
        let (count, bytes, complete, library_id) = self.unlink_files(item_id, item)?;
        if !complete {
            return Ok((count, bytes));
        }

        self.transition(item_id, ItemState::Deleted, None)?;
        let is_movie: bool =
            self.db.read()?.query_row("SELECT kind = 'movie' FROM item WHERE id = ?1", [item_id], |r| r.get(0))?;
        // A series request stays open: it follows the series until it is cancelled or all is watched.
        // For a movie, close every active request on it once none of its items remains wanted or on disk.
        if is_movie {
            let movie_requests: Vec<i64> = {
                let conn = self.db.read()?;
                let mut stmt = conn.prepare(
                    "SELECT DISTINCT r.id FROM request r JOIN request_item ri ON ri.request_id = r.id
                      WHERE ri.item_id = ?1 AND r.state = 'active'",
                )?;
                stmt.query_map([item_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
            };
            for request_id in movie_requests {
                let open: i64 = self.db.read()?.query_row(
                    "SELECT count(*) FROM request_item ri JOIN item i ON i.id = ri.item_id
                     WHERE ri.request_id = ?1 AND i.state NOT IN ('deleted', 'not_on_disk')",
                    [request_id],
                    |r| r.get(0),
                )?;
                if open == 0 {
                    self.db.write().execute(
                        "UPDATE request SET state = 'done', closed_at = ?1 WHERE id = ?2",
                        params![now(), request_id],
                    )?;
                }
            }
        }
        self.record(
            "deleted",
            Some(item.title_id),
            Some(item_id),
            None,
            &format!("{what} {} ({} MB freed)", item.title_name, bytes / 1_048_576),
        )?;
        self.jobs.enqueue(JOB_LIBRARY_CHANGED, json!({"libraryId": library_id, "titleId": item.title_id}), 5)?;
        Ok((count, bytes))
    }
}

/// The free room on the disk of a folder. None when it cannot be told.
pub fn free_room(folder: &Path) -> Option<u64> {
    fs4::available_space(folder).ok()
}

/// Whether the file has another name on the disk, so that deleting this one frees nothing.
fn has_other_links(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(path).is_ok_and(|m| m.nlink() > 1)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
}

/// Copy a single file atomically via a sibling `.part` file, removing any partial write on error.
fn copy_file_atomic(source: &Path, target: &Path) -> std::io::Result<()> {
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    let part = target.with_file_name(format!(".{name}.alphareign-move.part"));
    if let Err(err) = std::fs::copy(source, &part) {
        let _ = std::fs::remove_file(&part);
        return Err(err);
    }
    if let Err(err) = ar_db::names::rename_new(&part, target) {
        let _ = std::fs::remove_file(&part);
        return Err(err);
    }
    Ok(())
}

fn copy_dir_recursive(source: &Path, target: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(target)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let src_path = entry.path();
        let meta = std::fs::symlink_metadata(&src_path)?;
        if meta.file_type().is_symlink() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "refusing to copy a symbolic link across libraries",
            ));
        }
        let dst_path = target.join(entry.file_name());
        if meta.is_dir() {
            copy_dir_recursive(&src_path, &dst_path)?;
        } else {
            copy_file_atomic(&src_path, &dst_path)?;
        }
    }
    Ok(())
}

/// Move a file or a folder. Libraries share one media folder, so this is a rename; across disks
/// (`EXDEV`) files and folders are copied safely and removed once whole. What is at `target` is never written over.
fn move_path(source: &Path, target: &Path) -> std::io::Result<()> {
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match ar_db::names::rename_new(source, target) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Err(error),
        Err(_) if source.is_file() => {
            copy_file_atomic(source, target)?;
            std::fs::remove_file(source)
        }
        // Never into a folder that is there: clearing up after a failed copy would take its files too.
        Err(_) if source.is_dir() && !target.exists() => {
            if let Err(err) = copy_dir_recursive(source, target) {
                let _ = std::fs::remove_dir_all(target);
                return Err(err);
            }
            // The copy is whole. Leftovers of the old folder are no reason to go back.
            if let Err(error) = std::fs::remove_dir_all(source) {
                tracing::warn!(folder = %source.display(), %error, "the old folder could not be removed after its move");
            }
            Ok(())
        }
        Err(error) => Err(error),
    }
}

/// Whether a request may make an item wanted and search for it: only an item with no file and
/// no download. Not `ItemState::can_become`, which lists every move the states allow, among them
/// downloading -> wanted for a download that failed: taken here, each sweep made an episode that
/// was downloading wanted again, and another release of it was grabbed.
fn may_become_wanted(state: ItemState, again: bool) -> bool {
    match state {
        ItemState::NotOnDisk | ItemState::Deleted => true,
        ItemState::Unavailable => again,
        ItemState::Wanted | ItemState::Downloading | ItemState::OnDisk | ItemState::Watched => false,
    }
}

/// `relative` joined to `root`, or `None` when the result would leave `root`. A link inside the
/// library is followed: people keep folders of a library on another disk that way.
fn resolve_inside(root: &Path, relative: &str) -> Option<PathBuf> {
    let relative = Path::new(relative);
    if relative.is_absolute() {
        return None;
    }
    let mut path = root.to_path_buf();
    for part in relative.components() {
        match part {
            std::path::Component::Normal(name) => path.push(name),
            std::path::Component::CurDir => {}
            _ => return None,
        }
    }
    (path != root).then_some(path)
}

/// Remove the folders a deleted file leaves empty, up to but not including `root`.
/// After the last sound file of an album folder is gone, remove what came with the album:
/// the cover, booklet pictures, cue sheets and logs. A folder that still holds a sound file,
/// a video or anything else is left as it is.
fn remove_album_leftovers(file: &Path, root: &Path) {
    const SOUND: &[&str] = &["flac", "mp3", "m4a", "ogg", "opus", "wav", "ape", "wv", "alac", "aac", "wma"];
    const LEFTOVER: &[&str] = &["jpg", "jpeg", "png", "cue", "log", "m3u", "m3u8", "nfo", "sfv", "txt"];
    let ending = |path: &Path| path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if !SOUND.contains(&ending(file).as_str()) {
        return;
    }
    let clean_dir = |folder: &Path| -> bool {
        let Ok(entries) = std::fs::read_dir(folder) else { return false };
        let entries: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
        if entries.iter().all(|path| path.is_file() && LEFTOVER.contains(&ending(path).as_str())) {
            for path in entries {
                let _ = std::fs::remove_file(path);
            }
            true
        } else {
            false
        }
    };
    let Some(folder) = file.parent() else { return };
    if folder != root && clean_dir(folder) {
        let _ = std::fs::remove_dir(folder);
        // For multi-disc albums (`Artist/Album/Disc 1/track.flac`), once the last disc folder is
        // gone, also clean cover/cue/log leftovers in the parent album folder (never in `Artist` or `root`).
        if let Some(album_dir) = folder.parent()
            && album_dir.starts_with(root)
            && album_dir != root
            && album_dir.parent() != Some(root)
        {
            clean_dir(album_dir);
        }
    }
}

fn remove_empty_parents(file: &Path, root: &Path) {
    let mut dir = file.parent();
    while let Some(current) = dir {
        if current == root || !current.starts_with(root) {
            break;
        }
        // remove_dir only succeeds on an empty folder.
        if std::fs::remove_dir(current).is_err() {
            break;
        }
        dir = current.parent();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_inside_the_library() {
        let root = Path::new("/data/libraries/Movies");
        assert_eq!(resolve_inside(root, "The Matrix (1999)/m.mkv"), Some(root.join("The Matrix (1999)/m.mkv")));
        assert_eq!(resolve_inside(root, "../Other/x.mkv"), None);
        assert_eq!(resolve_inside(root, "/etc/passwd"), None);
        assert_eq!(resolve_inside(root, "a/../../x"), None);
        assert_eq!(resolve_inside(root, ""), None);
    }
}
