//! Moving over from Plex, Jellyfin, Sonarr and Radarr, part 1: the import (docs/takeover.md).
//!
//! A preview reads the apps and the folders and writes down a plan, line by line. The import carries it out, and
//! checks each line again when its turn comes. Files are taken where they are; the other apps are only read. What
//! comes in is left alone until its takeover, which `ar_db::hands_off` decides.

mod apps;
mod carry;
mod disk;
pub mod done;
pub mod go;
mod gone;
mod hands;
pub mod into;
pub mod list;
mod marks;
pub mod mount;
mod moves;
mod plan;
pub mod rules;
mod titles;

use ar_catalog::{Catalog, CatalogError};
use ar_db::rusqlite::{self, OptionalExtension, params};
use ar_db::{Db, DbError, now, thousands};
use ar_import::{ImportError, Importer};
use ar_lifecycle::{Lifecycle, LifecycleError};
use ar_mediaservers::{MediaServerError, MediaServers};
use ar_sources::{Connections, SourceError};
use serde::{Deserialize, Serialize};

pub use marks::{Mark, Resume};
pub use titles::{Episode, TitleRef};

/// Job that makes a preview or carries one out. Payload: `runId`. Which of the two the run itself says, so a job
/// that the server broke off goes on with what is open.
pub const JOB_TAKEOVER: &str = "takeover_import";

/// So many imports are kept to look at.
const KEEP_RUNS: i64 = 10;

/// "1 file", "2,502 files".
pub(crate) fn counted(many: usize, one: &str) -> String {
    format!("{} {one}{}", thousands(many as i64), if many == 1 { "" } else { "s" })
}

#[derive(Debug, thiserror::Error)]
pub enum TakeoverError {
    #[error(transparent)]
    Db(#[from] DbError),
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Catalog(#[from] CatalogError),
    #[error(transparent)]
    Lifecycle(#[from] LifecycleError),
    #[error(transparent)]
    Import(#[from] ImportError),
    #[error(transparent)]
    Source(#[from] SourceError),
    #[error(transparent)]
    Server(#[from] MediaServerError),
    #[error(transparent)]
    Indexer(#[from] ar_indexers::IndexerError),
    #[error(transparent)]
    Rule(#[from] ar_rules::RuleError),
    #[error("{0}")]
    Invalid(String),
    #[error("{0} was not found")]
    NotFound(&'static str),
    /// It cannot go on, with the reason for the person.
    #[error("{0}")]
    Stopped(String),
    /// A test broke it off, as a kill does.
    #[error("It was broken off.")]
    BrokenOff,
    /// Somebody pressed Stop.
    #[error("It was stopped.")]
    ByHand,
}

pub type TakeoverResult<T> = Result<T, TakeoverError>;

/// The apps that are read, by the ids of their connections.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    /// Sonarr and Radarr.
    #[serde(default)]
    pub apps: Vec<i64>,
    /// Plex and Jellyfin.
    #[serde(default)]
    pub servers: Vec<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Part {
    Library,
    Title,
    File,
    Mark,
}

/// What the preview says about a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Plan {
    /// It comes in.
    Take,
    /// AlphaReign has it already.
    Here,
    /// It is not taken, and the line says why.
    Skip,
}

impl Part {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Library => "library",
            Self::Title => "title",
            Self::File => "file",
            Self::Mark => "mark",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [Self::Library, Self::Title, Self::File, Self::Mark].into_iter().find(|part| part.as_str() == s)
    }
}

impl Plan {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Take => "take",
            Self::Here => "here",
            Self::Skip => "skip",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [Self::Take, Self::Here, Self::Skip].into_iter().find(|plan| plan.as_str() == s)
    }
}

/// Folders are library folders inside the media folder, such as `Kids/Movies`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct LibraryData {
    folder: String,
    kind: String,
    name: String,
    /// The libraries of media servers that show it: server and key.
    links: Vec<(i64, String)>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct TitleData {
    title: TitleRef,
    folder: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct FileData {
    title: TitleRef,
    folder: String,
    /// Inside the library folder.
    path: String,
    size: u64,
    added_at: i64,
    episodes: Vec<Episode>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct MarkData {
    user_id: i64,
    title: TitleRef,
    marks: Vec<Mark>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Data {
    None,
    Library(LibraryData),
    Title(TitleData),
    File(FileData),
    Mark(MarkData),
    Unseen(UnseenData),
}

/// A title of an old app that did not come in, with what the app has of it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct UnseenData {
    /// The app. None: Plex or Jellyfin.
    pub source: Option<i64>,
    /// Files of it that are not in the media folder.
    pub files: usize,
    /// The folder the app keeps it in.
    pub root: Option<String>,
}

/// A line of the plan before it is written down.
#[derive(Debug, Clone)]
pub(crate) struct Line {
    part: Part,
    plan: Plan,
    label: String,
    why: Option<String>,
    shown: String,
    data: Data,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    pub id: i64,
    /// `previewing`, `previewed`, `importing`, `stopped`, `done` or `failed`.
    pub state: String,
    pub sources: Choice,
    pub created_at: i64,
    pub previewed_at: Option<i64>,
    pub finished_at: Option<i64>,
    /// What is being done right now.
    pub step: Option<String>,
    pub error: Option<String>,
}

/// How many lines of one part came out one way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Count {
    pub part: String,
    pub plan: String,
    /// `done` or `skipped` once its turn has come.
    pub result: Option<String>,
    /// The library, or the person for watch marks.
    pub shown: String,
    pub lines: i64,
    pub bytes: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShownLine {
    pub id: i64,
    pub part: String,
    pub plan: String,
    pub label: String,
    pub why: Option<String>,
    pub shown: String,
    pub result: Option<String>,
    pub note: Option<String>,
    /// For a file.
    pub size: Option<i64>,
    pub added_at: Option<i64>,
}

/// Which lines to show.
#[derive(Debug, Clone, Default)]
pub struct Filter {
    pub part: Option<Part>,
    pub plan: Option<Plan>,
    /// Lines that were to be done and could not be.
    pub failed: bool,
    /// Only lines after this one, for the next page.
    pub after: i64,
    pub limit: i64,
}

#[derive(Clone)]
pub struct Takeover {
    db: Db,
    catalog: Catalog,
    lifecycle: Lifecycle,
    importer: Importer,
    connections: Connections,
    servers: MediaServers,
}

/// What the web asks of an import: needs only the database.
#[derive(Clone)]
pub struct Runs {
    db: Db,
}

impl Runs {
    pub fn new(db: Db) -> Self {
        Self { db }
    }

    /// Every import that is kept, newest first.
    pub fn list(&self) -> TakeoverResult<Vec<Run>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT id, state, sources, created_at, previewed_at, finished_at, step, error FROM takeover_run ORDER BY id DESC",
        )?;
        let runs = stmt
            .query_map([], |r| {
                Ok(Run {
                    id: r.get(0)?,
                    state: r.get(1)?,
                    sources: serde_json::from_str(&r.get::<_, String>(2)?).unwrap_or_default(),
                    created_at: r.get(3)?,
                    previewed_at: r.get(4)?,
                    finished_at: r.get(5)?,
                    step: r.get(6)?,
                    error: r.get(7)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(runs)
    }

    pub fn get(&self, id: i64) -> TakeoverResult<Run> {
        self.list()?.into_iter().find(|run| run.id == id).ok_or(TakeoverError::NotFound("The import"))
    }

    /// Begin a preview. Only one import runs at a time.
    pub fn preview(&self, user_id: i64, choice: &Choice) -> TakeoverResult<Run> {
        if choice.apps.is_empty() && choice.servers.is_empty() {
            return Err(TakeoverError::Invalid("Choose at least one app to import from.".into()));
        }
        for id in &choice.apps {
            let kind: Option<String> = self
                .db
                .read()?
                .query_row("SELECT kind FROM import_source WHERE id = ?1", [id], |r| r.get(0))
                .optional()?;
            match kind.as_deref() {
                Some("sonarr" | "radarr") => {}
                Some(_) => return Err(TakeoverError::Invalid("Only Sonarr and Radarr are asked about files.".into())),
                None => return Err(TakeoverError::NotFound("The app")),
            }
        }
        for id in &choice.servers {
            let there: bool =
                self.db
                    .read()?
                    .query_row("SELECT EXISTS (SELECT 1 FROM media_server WHERE id = ?1)", [id], |r| r.get(0))?;
            if !there {
                return Err(TakeoverError::NotFound("The media server"));
            }
        }
        let id = {
            let conn = self.db.write();
            let made = conn.execute(
                "INSERT INTO takeover_run (user_id, state, sources, created_at)
                 SELECT ?1, 'previewing', ?2, ?3
                  WHERE NOT EXISTS (SELECT 1 FROM takeover_run WHERE state IN ('previewing', 'importing'))
                    AND NOT EXISTS (SELECT 1 FROM takeover_go WHERE state IN ('going', 'paused'))",
                params![user_id, serde_json::to_string(choice).unwrap_or_default(), now()],
            )?;
            if made == 0 {
                return Err(TakeoverError::Invalid("An import or the takeover itself is going on already.".into()));
            }
            let id = conn.last_insert_rowid();
            conn.execute(
                "DELETE FROM takeover_run WHERE id NOT IN (SELECT id FROM takeover_run ORDER BY id DESC LIMIT ?1)",
                [KEEP_RUNS],
            )?;
            id
        };
        self.get(id)
    }

    /// Carry out the newest preview, or go on with it after it was stopped.
    pub fn start(&self, id: i64) -> TakeoverResult<Run> {
        let run = self.get(id)?;
        let started = self.db.write().execute(
            "UPDATE takeover_run SET state = 'importing', error = NULL, finished_at = NULL, step = 'Beginning'
              WHERE id = ?1 AND state IN ('previewed', 'stopped') AND previewed_at IS NOT NULL
                AND id = (SELECT max(id) FROM takeover_run)
                AND NOT EXISTS (SELECT 1 FROM takeover_go WHERE state IN ('going', 'paused'))",
            [id],
        )?;
        if started == 0 {
            return Err(TakeoverError::Invalid(match run.state.as_str() {
                "importing" => "This import is going on already.".into(),
                "previewing" => "The preview is not finished.".into(),
                "previewed" | "stopped" if self.get(id)?.id < self.list()?.first().map_or(0, |run| run.id) => {
                    "There is a newer preview. Use that one.".into()
                }
                "previewed" | "stopped" => "The takeover is going on. Wait until it is over, or stop it.".into(),
                _ => "This import is over. Make a new preview.".into(),
            }));
        }
        self.get(id)
    }

    /// Stop a preview, or an import after the line it is at. An import can go on later.
    pub fn stop(&self, id: i64) -> TakeoverResult<Run> {
        self.db.write().execute(
            "UPDATE takeover_run SET step = NULL, finished_at = ?2,
                    error = iif(state = 'previewing', 'The preview was stopped.', NULL),
                    state = iif(state = 'previewing', 'failed', 'stopped')
              WHERE id = ?1 AND state IN ('previewing', 'importing')",
            params![id, now()],
        )?;
        self.get(id)
    }

    pub fn counts(&self, id: i64) -> TakeoverResult<Vec<Count>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT part, plan, result, shown, count(*), coalesce(sum(json_extract(data, '$.file.size')), 0)
               FROM takeover_line WHERE run_id = ?1 GROUP BY part, plan, result, shown ORDER BY part, plan, shown",
        )?;
        let counts = stmt
            .query_map([id], |r| {
                Ok(Count {
                    part: r.get(0)?,
                    plan: r.get(1)?,
                    result: r.get(2)?,
                    shown: r.get(3)?,
                    lines: r.get(4)?,
                    bytes: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(counts)
    }

    pub fn lines(&self, id: i64, filter: &Filter) -> TakeoverResult<Vec<ShownLine>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT id, part, plan, label, why, shown, result, note, json_extract(data, '$.file.size'),
                    json_extract(data, '$.file.added_at')
               FROM takeover_line
              WHERE run_id = ?1 AND (?2 IS NULL OR part = ?2) AND (?3 IS NULL OR plan = ?3)
                AND (?4 = 0 OR result = 'skipped') AND id > ?5
              ORDER BY id LIMIT ?6",
        )?;
        let lines = stmt
            .query_map(
                params![
                    id,
                    filter.part.map(Part::as_str),
                    filter.plan.map(Plan::as_str),
                    filter.failed,
                    filter.after,
                    filter.limit.clamp(1, 500)
                ],
                |r| {
                    Ok(ShownLine {
                        id: r.get(0)?,
                        part: r.get(1)?,
                        plan: r.get(2)?,
                        label: r.get(3)?,
                        why: r.get(4)?,
                        shown: r.get(5)?,
                        result: r.get(6)?,
                        note: r.get(7)?,
                        size: r.get(8)?,
                        added_at: r.get(9)?,
                    })
                },
            )?
            .collect::<rusqlite::Result<_>>()?;
        Ok(lines)
    }
}

impl Takeover {
    pub fn new(db: Db, catalog: Catalog, lifecycle: Lifecycle, importer: Importer, servers: MediaServers) -> Self {
        let connections = Connections::new(db.clone());
        Self { db, catalog, lifecycle, importer, connections, servers }
    }

    /// The work of the job: makes the preview of a run, or carries it out, whichever it is at.
    pub async fn work(&self, run_id: i64) -> TakeoverResult<Run> {
        let runs = Runs::new(self.db.clone());
        let run = runs.get(run_id)?;
        let outcome = match run.state.as_str() {
            "previewing" => self.make_preview(run_id, &run.sources).await,
            "importing" => self.carry_out(run_id).await,
            _ => return Ok(run),
        };
        if let Err(error) = outcome
            && !matches!(error, TakeoverError::ByHand)
        {
            tracing::warn!(run = run_id, %error, "the import of files and watch marks did not finish");
            self.db.write().execute(
                "UPDATE takeover_run SET state = iif(state = 'previewing', 'failed', 'stopped'), error = ?2, step = NULL,
                        finished_at = ?3
                  WHERE id = ?1 AND state IN ('previewing', 'importing')",
                params![run_id, error.to_string(), now()],
            )?;
        }
        runs.get(run_id)
    }

    async fn make_preview(&self, run_id: i64, choice: &Choice) -> TakeoverResult<()> {
        // One that the server broke off begins again.
        self.db.write().execute("DELETE FROM takeover_line WHERE run_id = ?1", [run_id])?;
        let lines = plan::Planner::new(self, run_id)?.plan(choice).await?;
        for some in lines.chunks(500) {
            let mut conn = self.db.write();
            let tx = conn.transaction()?;
            {
                let mut stmt = tx.prepare(
                    "INSERT INTO takeover_line (run_id, part, plan, label, why, shown, data)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                )?;
                for line in some {
                    stmt.execute(params![
                        run_id,
                        line.part.as_str(),
                        line.plan.as_str(),
                        line.label,
                        line.why,
                        line.shown,
                        serde_json::to_string(&line.data).unwrap_or_else(|_| "\"none\"".into())
                    ])?;
                }
            }
            tx.commit()?;
        }
        self.db.write().execute(
            "UPDATE takeover_run SET state = 'previewed', step = NULL, previewed_at = ?2 WHERE id = ?1 AND state = 'previewing'",
            params![run_id, now()],
        )?;
        Ok(())
    }

    /// Say what is being done. Fails when the run was stopped meanwhile.
    fn step(&self, run_id: i64, state: &str, what: &str) -> TakeoverResult<()> {
        let going = self
            .db
            .write()
            .execute("UPDATE takeover_run SET step = ?3 WHERE id = ?1 AND state = ?2", params![run_id, state, what])?;
        if going == 0 { Err(TakeoverError::ByHand) } else { Ok(()) }
    }
}
