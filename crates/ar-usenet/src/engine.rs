//! Runs a Usenet download from start to finish and keeps its row in the database current.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ar_db::rusqlite::{self, OptionalExtension, params};
use ar_db::{Db, DbError, Settings, now};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::{broadcast, watch};

use crate::content::{self, Beginning, Look};
use crate::fetch::{FetchReport, fetch};
use crate::nntp::{self, Server};
use crate::nzb::{self, Nzb, NzbFile, safe_file_name};
use crate::{UsenetError, post};

const MAX_NZB_BYTES: usize = 200 * 1024 * 1024;
/// So often a download that came incomplete waits for a server that does not answer: about an hour.
const SHORT_TRIES: u32 = 6;
/// So often a download is fetched when a helper program was ended or crashed while it unpacked or repaired it.
const BROKE_OFF_TRIES: u32 = 3;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerInfo {
    pub id: i64,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub tls: bool,
    pub username: String,
    /// The password itself is never sent to a browser.
    pub has_password: bool,
    pub connections: usize,
    pub priority: i64,
    pub enabled: bool,
}

#[derive(Debug, Clone)]
pub struct ServerInput {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub tls: bool,
    pub username: String,
    /// `None` keeps the saved password on an update.
    pub password: Option<String>,
    pub connections: usize,
    pub priority: i64,
    pub enabled: bool,
}

/// What the download line looks like as a whole. See [`Usenet::queue_summary`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueSummary {
    /// How many downloads, Usenet and torrents, are at each step that is not over: queued,
    /// downloading, verifying, repairing, unpacking, importing, paused.
    pub steps: std::collections::BTreeMap<String, i64>,
    /// Downloads that wait for their turn.
    pub waiting: i64,
    /// Their size, as far as it is known.
    pub waiting_bytes: i64,
    /// The size of the Usenet downloads that wait.
    pub usenet_waiting_bytes: i64,
    /// The pace of the last Usenet downloads, from start to imported. None before there are any.
    pub usenet_bytes_a_second: Option<i64>,
    /// A rough time for the Usenet line at that pace.
    pub usenet_seconds_left: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Download {
    pub id: i64,
    pub item_id: i64,
    pub title_id: i64,
    pub title_name: String,
    pub protocol: String,
    pub name: String,
    pub state: String,
    pub total_bytes: i64,
    pub done_bytes: i64,
    pub error: Option<String>,
    pub created_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    /// Bytes per second right now. Only set for a running download.
    pub speed: Option<u64>,
    /// A torrent whose files are in the library and that still gives back to other peers.
    pub seeding: bool,
    pub uploaded_bytes: i64,
}

/// How a download ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The files are in `folder`, repaired and unpacked, ready to import.
    Ready {
        folder: PathBuf,
    },
    /// It cannot be completed from this release. The reason is for the admin. `lasting` is
    /// true when the release itself is bad (an incomplete post, a broken archive, a bad NZB),
    /// false when it may have been the moment (the NZB could not be fetched, a file error).
    Failed {
        reason: String,
        lasting: bool,
    },
    /// As `Failed`, and not lasting: its indexer gives no more files for now.
    IndexerLimit {
        reason: String,
    },
    Cancelled,
    /// Nothing is wrong with the release: the disk is too full or no server answers. The
    /// download is queued again with what it has, and is to be tried later.
    Waiting {
        reason: String,
    },
}

/// Told how many video files a download holds once that is known, before it is fetched: the
/// download's id and the count. A "season pack" that holds one video is one episode.
pub type FilesKnown = Arc<dyn Fn(i64, usize) + Send + Sync>;

/// Asked with the names of the videos a download holds, before they are fetched: the reason to stop when they are
/// all other episodes than those it was taken for.
pub type FilesCheck = Arc<dyn Fn(i64, &[String]) -> Option<String> + Send + Sync>;

/// A task that ends when this is dropped, however that comes about.
struct StopWithMe(tokio::task::JoinHandle<()>);

impl Drop for StopWithMe {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// What a future gives, or what a panic in it said.
async fn or_fault<T>(work: impl Future<Output = T>) -> Result<T, String> {
    let mut work = std::pin::pin!(work);
    std::future::poll_fn(|cx| match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work.as_mut().poll(cx))) {
        Ok(ready) => ready.map(Ok),
        Err(panic) => {
            let said = panic.downcast_ref::<String>().cloned();
            let said = said.or_else(|| panic.downcast_ref::<&str>().map(|text| text.to_string()));
            std::task::Poll::Ready(Err(said.unwrap_or_else(|| "it did not say what".into())))
        }
    })
    .await
}

#[derive(Clone)]
pub struct Usenet {
    db: Db,
    settings: Settings,
    /// Where downloads live when no media folder is set.
    default_root: PathBuf,
    /// The folder in the media folder that the downloads are in, when that is mounted higher than it was.
    inside: Option<String>,
    /// A downloads folder given at start. It wins over the setting.
    fixed_root: Option<PathBuf>,
    http: reqwest::Client,
    cancels: Arc<Mutex<HashMap<i64, watch::Sender<bool>>>>,
    speeds: Arc<Mutex<HashMap<i64, u64>>>,
    /// The bytes each running download has, kept here every second for the page. The database
    /// gets them every `PROGRESS_WRITE_SECS` and when a download changes step.
    live: Arc<Mutex<HashMap<i64, u64>>>,
    /// Downloads that went on from a run cut off by a stop of AlphaReign. A fault found after
    /// such a download may be AlphaReign's and not the release's.
    resumed: Arc<Mutex<std::collections::HashSet<i64>>>,
    /// How often a download came incomplete while a server did not answer. See [`Usenet::later_or_lost`].
    short: Arc<Mutex<HashMap<i64, u32>>>,
    /// How often a helper program did not end by itself at a download.
    broke_off: Arc<Mutex<HashMap<i64, u32>>>,
    files_known: Option<FilesKnown>,
    files_check: Option<FilesCheck>,
    events: broadcast::Sender<Value>,
    /// Held by the one download that is fetching articles, so it has every connection the
    /// servers allow. Repair and unpacking need no connection and do not hold it.
    fetch_slot: Arc<tokio::sync::Mutex<()>>,
    /// Downloads that have started and do not have the fetch slot yet: getting their NZB.
    starting: Arc<AtomicUsize>,
    /// Downloads past fetching: being repaired or unpacked. They need no connection.
    processing: Arc<AtomicUsize>,
}

fn not_unpacked(reason: String) -> UsenetError {
    if post::broke_off(&reason) { UsenetError::BrokeOff(reason) } else { UsenetError::Unpack(reason) }
}

/// Counts a download in a stage (starting, or past fetching) while it is there.
struct Starting(Arc<AtomicUsize>);

impl Starting {
    fn new(count: &Arc<AtomicUsize>) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Self(count.clone())
    }
}

impl Drop for Starting {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Usenet {
    pub fn new(db: Db, settings: Settings, data_dir: &Path) -> Self {
        let http = reqwest::Client::builder()
            .user_agent(concat!("AlphaReign/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(60))
            .build()
            .unwrap_or_default();
        let (events, _) = broadcast::channel(256);
        Self {
            db,
            settings,
            inside: None,
            default_root: data_dir.join("downloads").join("usenet"),
            fixed_root: None,
            http,
            cancels: Arc::default(),
            speeds: Arc::default(),
            live: Arc::default(),
            resumed: Arc::default(),
            short: Arc::default(),
            broke_off: Arc::default(),
            files_known: None,
            files_check: None,
            events,
            fetch_slot: Arc::default(),
            starting: Arc::default(),
            processing: Arc::default(),
        }
    }

    /// Whether a queued download could start fetching now, with `running` downloads started
    /// already: none fetches and none is about to, so every one that runs is being repaired or
    /// unpacked (those need no connection). A download that started otherwise would only wait
    /// for its turn, holding a worker.
    pub fn can_start(&self, running: usize) -> bool {
        self.starting.load(Ordering::SeqCst) == 0
            && running <= self.processing.load(Ordering::SeqCst)
            && self.fetch_slot.try_lock().is_ok()
    }

    /// The folder downloads are made in: beside the libraries when a media folder is set,
    /// so that an import is a move and not a copy.
    pub fn downloads_root(&self) -> PathBuf {
        if let Some(fixed) = &self.fixed_root {
            return fixed.clone();
        }
        let set = self.settings.get_text("storage.media_dir");
        if set.trim().is_empty() {
            self.default_root.clone()
        } else {
            ar_db::media::downloads(Path::new(set.trim()), self.inside.as_deref()).join("usenet")
        }
    }

    /// Where downloads are made when no media folder is given at start or set in the app.
    /// Be told how many videos a download holds once its file list is known.
    pub fn with_files_known(mut self, told: FilesKnown) -> Self {
        self.files_known = Some(told);
        self
    }

    /// Be asked whether a download whose videos have these names may go on.
    pub fn with_files_check(mut self, check: FilesCheck) -> Self {
        self.files_check = Some(check);
        self
    }

    /// Whether a download goes on after the beginnings of its files were looked at.
    fn judge(&self, id: i64, look: &Look) -> Result<(), UsenetError> {
        if let Some(why) = &look.useless {
            return Err(UsenetError::Useless(why.clone()));
        }
        if !look.all_known {
            return Ok(());
        }
        if let Some(why) = self.files_check.as_ref().and_then(|check| check(id, &look.videos)) {
            return Err(UsenetError::OtherEpisodes(why));
        }
        // Without archives, its videos are what it holds.
        if let Some(told) = &self.files_known {
            told(id, look.videos.len());
        }
        Ok(())
    }

    pub fn with_default_downloads_root(mut self, root: PathBuf) -> Self {
        self.default_root = root;
        self
    }

    /// The downloads are in this folder of a media folder that is set in the app.
    pub fn with_inside(mut self, inside: Option<String>) -> Self {
        self.inside = inside;
        self
    }

    /// Keep download folders in `root` and not under the data folder.
    pub fn with_downloads_root(mut self, root: PathBuf) -> Self {
        self.fixed_root = Some(root);
        self
    }

    /// Progress and state changes, for the live update channel.
    pub fn subscribe(&self) -> broadcast::Receiver<Value> {
        self.events.subscribe()
    }

    // ----- servers ----------------------------------------------------------

    fn load_servers(&self, only_enabled: bool) -> Result<Vec<(Server, bool)>, DbError> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT id, name, host, port, tls, username, password, connections, priority, enabled
             FROM usenet_server ORDER BY priority, name COLLATE NOCASE",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    Server {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        host: r.get(2)?,
                        port: r.get::<_, i64>(3)? as u16,
                        tls: r.get(4)?,
                        username: r.get(5)?,
                        password: r.get(6)?,
                        connections: r.get::<_, i64>(7)?.max(1) as usize,
                        priority: r.get(8)?,
                    },
                    r.get::<_, bool>(9)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows.into_iter().filter(|(_, enabled)| *enabled || !only_enabled).collect())
    }

    pub fn servers(&self) -> Result<Vec<ServerInfo>, UsenetError> {
        Ok(self
            .load_servers(false)?
            .into_iter()
            .map(|(s, enabled)| ServerInfo {
                id: s.id,
                name: s.name,
                host: s.host,
                port: s.port,
                tls: s.tls,
                username: s.username,
                has_password: !s.password.is_empty(),
                connections: s.connections,
                priority: s.priority,
                enabled,
            })
            .collect())
    }

    fn check(input: &ServerInput) -> Result<(), UsenetError> {
        let invalid = |m: &str| Err(UsenetError::Invalid(m.into()));
        if input.name.trim().is_empty() || input.name.chars().count() > 64 {
            return invalid("The server name must be 1 to 64 characters.");
        }
        let host = input.host.trim();
        if host.is_empty() || host.contains(|c: char| c.is_whitespace() || c == '/') {
            return invalid("The host is a name such as news.example.com, without http:// or a path.");
        }
        if input.port == 0 {
            return invalid("The port must be 1 to 65535.");
        }
        if !(1..=100).contains(&input.connections) {
            return invalid("Connections must be 1 to 100.");
        }
        if !(0..=99).contains(&input.priority) {
            return invalid("Priority must be 0 to 99.");
        }
        Ok(())
    }

    fn as_server(&self, id: Option<i64>, input: &ServerInput) -> Result<Server, UsenetError> {
        let provided_password = input.password.clone().filter(|p| !p.is_empty());
        let saved_password = match id {
            Some(id) if provided_password.is_none() => {
                if let Some((saved, _)) = self.load_servers(false)?.into_iter().find(|(s, _)| s.id == id) {
                    if !saved.password.is_empty() && !saved.host.eq_ignore_ascii_case(input.host.trim()) {
                        return Err(UsenetError::Invalid(
                            "Enter the password again when changing the server host.".into(),
                        ));
                    }
                    Some(saved.password)
                } else {
                    None
                }
            }
            _ => None,
        };
        Ok(Server {
            id: id.unwrap_or(0),
            name: input.name.trim().to_string(),
            host: input.host.trim().to_string(),
            port: input.port,
            tls: input.tls,
            username: input.username.trim().to_string(),
            password: provided_password.or(saved_password).unwrap_or_default(),
            connections: input.connections,
            priority: input.priority,
        })
    }

    /// Check that a server accepts the connection and the sign-in, without saving it.
    /// `id` names a saved server whose password is used when none is given.
    pub async fn test_server(&self, id: Option<i64>, input: &ServerInput) -> Result<(), UsenetError> {
        Self::check(input)?;
        let server = self.as_server(id, input)?;
        nntp::test(&server).await.map_err(|e| UsenetError::Server(e.to_string()))
    }

    pub fn save_server(&self, id: Option<i64>, input: &ServerInput) -> Result<ServerInfo, UsenetError> {
        Self::check(input)?;
        let server = self.as_server(id, input)?;
        let saved_id = {
            let conn = self.db.write();
            let clash: i64 = conn.query_row(
                "SELECT count(*) FROM usenet_server WHERE name = ?1 COLLATE NOCASE AND id != ?2",
                params![server.name, id.unwrap_or(0)],
                |r| r.get(0),
            )?;
            if clash > 0 {
                return Err(UsenetError::Invalid("A server with that name already exists.".into()));
            }
            match id {
                Some(id) => {
                    let changed = conn.execute(
                        "UPDATE usenet_server SET name = ?1, host = ?2, port = ?3, tls = ?4, username = ?5, password = ?6,
                                connections = ?7, priority = ?8, enabled = ?9 WHERE id = ?10",
                        params![
                            server.name,
                            server.host,
                            server.port,
                            server.tls,
                            server.username,
                            server.password,
                            server.connections as i64,
                            server.priority,
                            input.enabled,
                            id
                        ],
                    )?;
                    if changed == 0 {
                        return Err(UsenetError::NotFound("The server"));
                    }
                    id
                }
                None => {
                    conn.execute(
                        "INSERT INTO usenet_server (name, host, port, tls, username, password, connections, priority, enabled, created_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                        params![
                            server.name,
                            server.host,
                            server.port,
                            server.tls,
                            server.username,
                            server.password,
                            server.connections as i64,
                            server.priority,
                            input.enabled,
                            now()
                        ],
                    )?;
                    conn.last_insert_rowid()
                }
            }
        };
        self.servers()?.into_iter().find(|s| s.id == saved_id).ok_or(UsenetError::NotFound("The server"))
    }

    pub fn delete_server(&self, id: i64) -> Result<(), UsenetError> {
        if self.db.write().execute("DELETE FROM usenet_server WHERE id = ?1", [id])? == 0 {
            return Err(UsenetError::NotFound("The server"));
        }
        Ok(())
    }

    // ----- downloads --------------------------------------------------------

    pub fn downloads(&self, limit: i64) -> Result<Vec<Download>, UsenetError> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT d.id, d.item_id, t.id, t.name, d.protocol, d.name, d.state, d.total_bytes, d.done_bytes, d.error,
                    d.created_at, d.started_at, d.finished_at, d.seeding, d.uploaded_bytes
             FROM download d JOIN item i ON i.id = d.item_id JOIN title t ON t.id = i.title_id
             -- What is being worked on first, then the line in the order it runs, then the past,
             -- the newest first. A long line must not push the download at work off the list.
             ORDER BY CASE WHEN d.state IN ('queued', 'paused') THEN 1
                           WHEN d.state IN ('imported', 'failed', 'cancelled') THEN 2 ELSE 0 END,
                      CASE WHEN d.state IN ('queued', 'paused') THEN d.id END,
                      d.seeding DESC, d.id DESC
             LIMIT ?1",
        )?;
        let speeds = self.speeds.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let live = self.live.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let rows = stmt
            .query_map([limit], |r| {
                let id: i64 = r.get(0)?;
                Ok(Download {
                    id,
                    item_id: r.get(1)?,
                    title_id: r.get(2)?,
                    title_name: r.get(3)?,
                    protocol: r.get(4)?,
                    name: r.get(5)?,
                    state: r.get(6)?,
                    total_bytes: r.get(7)?,
                    // A running download's bytes of this second, else the last written ones.
                    done_bytes: live.get(&id).map_or(r.get(8)?, |done| (*done).min(i64::MAX as u64) as i64),
                    error: r.get(9)?,
                    created_at: r.get(10)?,
                    started_at: r.get(11)?,
                    finished_at: r.get(12)?,
                    speed: speeds.get(&id).copied(),
                    seeding: r.get(13)?,
                    uploaded_bytes: r.get(14)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// How many downloads are at each step, how many wait and how big they are, and a rough
    /// time for the Usenet line at the pace of the last downloads. Over every download, not
    /// only the ones a list shows.
    pub fn queue_summary(&self) -> Result<QueueSummary, UsenetError> {
        let conn = self.db.read()?;
        let mut summary = QueueSummary::default();
        let mut stmt = conn.prepare(
            "SELECT state, protocol, count(*), coalesce(sum(max(total_bytes - done_bytes, 0)), 0) FROM download
              WHERE state NOT IN ('imported', 'failed', 'cancelled') GROUP BY state, protocol",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?))
        })?;
        for row in rows {
            let (state, protocol, count, left) = row?;
            *summary.steps.entry(state.clone()).or_default() += count;
            if state == "queued" || state == "paused" {
                summary.waiting += count;
                summary.waiting_bytes += left;
                if protocol == "usenet" {
                    summary.usenet_waiting_bytes += left;
                }
            }
        }
        // The pace of the line: bytes over the time from start to imported, over the last Usenet
        // downloads. Checking and unpacking are in it, as they are for the ones that wait.
        let (bytes, seconds): (i64, i64) = conn.query_row(
            "SELECT coalesce(sum(total_bytes), 0), coalesce(sum(finished_at - started_at), 0) FROM (
                SELECT total_bytes, started_at, finished_at FROM download
                 WHERE protocol = 'usenet' AND state = 'imported' AND started_at IS NOT NULL
                   AND finished_at > started_at
                 ORDER BY finished_at DESC LIMIT 20)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if bytes > 0 && seconds > 0 {
            summary.usenet_bytes_a_second = Some(bytes / seconds);
            summary.usenet_seconds_left = Some(summary.usenet_waiting_bytes.saturating_mul(seconds) / bytes);
        }
        Ok(summary)
    }

    fn set_state(&self, id: i64, state: &str, error: Option<&str>) -> Result<(), UsenetError> {
        let finished = matches!(state, "failed" | "cancelled" | "imported").then(now);
        self.db.write().execute(
            "UPDATE download SET state = ?1, error = ?2, finished_at = coalesce(?3, finished_at) WHERE id = ?4",
            params![state, error, finished, id],
        )?;
        let _ = self.events.send(json!({"id": id, "state": state}));
        Ok(())
    }

    /// Mark a download as handed over to import, or as imported. Used by the import step.
    pub fn mark(&self, id: i64, state: &str, error: Option<&str>) -> Result<(), UsenetError> {
        self.set_state(id, state, error)
    }

    /// The folder a download's files are in, when it has one.
    pub fn folder_of(&self, id: i64) -> Result<Option<PathBuf>, UsenetError> {
        let folder: Option<Option<String>> =
            self.db.read()?.query_row("SELECT folder FROM download WHERE id = ?1", [id], |r| r.get(0)).optional()?;
        Ok(folder.flatten().map(|f| self.downloads_root().join(f)))
    }

    /// Stop the running or waiting downloads of an item and remove their files.
    pub fn cancel_item(&self, item_id: i64) -> Result<usize, UsenetError> {
        let ids: Vec<i64> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT id FROM download WHERE item_id = ?1 AND protocol = 'usenet'
                   AND state NOT IN ('imported', 'failed', 'cancelled')",
            )?;
            stmt.query_map([item_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        for id in &ids {
            self.cancel(*id)?;
        }
        Ok(ids.len())
    }

    pub fn cancel(&self, id: i64) -> Result<(), UsenetError> {
        let running =
            self.cancels.lock().unwrap_or_else(|p| p.into_inner()).get(&id).map(|stop| stop.send(true).is_ok());
        if running != Some(true) {
            // Not running: nothing will notice the signal, so finish it here.
            self.remove_folder(id);
            self.set_state(id, "cancelled", None)?;
        }
        Ok(())
    }

    /// Put downloads that the last shutdown interrupted back in the queue.
    ///
    /// Call once at start, before the job queue runs. A download that was fetching goes on with
    /// what it has on disk; one that was being checked or unpacked starts again. Returns the ids, so the caller can queue a job for each.
    pub fn recover_interrupted(&self) -> Result<Vec<i64>, UsenetError> {
        let ids: Vec<i64> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT id FROM download WHERE protocol = 'usenet'
                   AND state IN ('downloading', 'verifying', 'repairing', 'unpacking') ORDER BY id",
            )?;
            stmt.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?
        };
        for id in &ids {
            // The folder stays: a download that was fetching goes on from the note in it.
            // One that was past fetching starts again, and its folder is emptied then.
            self.db.write().execute(
                "UPDATE download SET state = 'queued', done_bytes = 0, started_at = NULL, error = NULL WHERE id = ?1",
                [id],
            )?;
        }
        Ok(ids)
    }

    /// Delete a download's folder. Only ever a folder directly under the downloads root.
    /// Whether this download went on from a run that a stop of AlphaReign cut off.
    pub fn was_resumed(&self, id: i64) -> bool {
        self.resumed.lock().unwrap_or_else(|p| p.into_inner()).contains(&id)
    }

    /// Write what the download's folder holds to the log, so a failure can be read afterwards.
    /// Called before the folder is removed.
    pub fn log_folder(&self, id: i64, why: &str) {
        if let Ok(Some(folder)) = self.folder_of(id) {
            tracing::warn!(download = id, why, files = %post::folder_listing(&folder), "what the download folder held");
        }
    }

    pub fn remove_folder(&self, id: i64) {
        if let Ok(Some(folder)) = self.folder_of(id)
            && folder.parent() == Some(self.downloads_root().as_path())
            && folder.is_dir()
        {
            let _ = std::fs::remove_dir_all(&folder);
        }
    }

    async fn fetch_nzb(&self, url: &str) -> Result<Nzb, UsenetError> {
        // The address usually holds the indexer's API key, so errors leave it out.
        let response = self
            .http
            .get(url)
            .send()
            .await
            .map_err(|e| UsenetError::Nzb(format!("could not be fetched: {}", e.without_url())))?;
        if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Err(UsenetError::IndexerLimit("it was asked too often".into()));
        }
        if !response.status().is_success() {
            return Err(UsenetError::Nzb(format!("the indexer answered {}", response.status())));
        }
        if response.content_length().is_some_and(|len| len > MAX_NZB_BYTES as u64) {
            return Err(UsenetError::Nzb("it is too large".into()));
        }
        let mut response = response;
        let mut bytes = Vec::new();
        while let Some(chunk) =
            response.chunk().await.map_err(|e| UsenetError::Nzb(format!("could not be read: {}", e.without_url())))?
        {
            if bytes.len().saturating_add(chunk.len()) > MAX_NZB_BYTES {
                return Err(UsenetError::Nzb("it is too large".into()));
            }
            bytes.extend_from_slice(&chunk);
        }
        let text = String::from_utf8_lossy(&bytes);
        if let Some(why) = limit_error(&text) {
            return Err(UsenetError::IndexerLimit(why));
        }
        nzb::parse(&text)
    }

    /// Run one queued download to its end.
    pub async fn run(&self, id: i64) -> Result<Outcome, UsenetError> {
        let row: Option<(String, String, Option<String>)> = self
            .db
            .read()?
            .query_row(
                "SELECT d.state, d.name, r.download_url FROM download d LEFT JOIN release r ON r.id = d.release_id WHERE d.id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((state, name, url)) = row else { return Err(UsenetError::NotFound("The download")) };
        if state != "queued" {
            // Cancelled while it waited, or already handled.
            return Ok(Outcome::Cancelled);
        }
        let (stop, cancel) = watch::channel(false);
        self.cancels.lock().unwrap_or_else(|p| p.into_inner()).insert(id, stop);
        // A fault in the code ends this download and no other: without this it would stay half done, and meet the same
        // fault after each start.
        let result = or_fault(self.run_inner(id, &name, url.as_deref(), cancel)).await.unwrap_or_else(|fault| {
            tracing::error!(download = id, %fault, "a fault in the code ended a download");
            Err(UsenetError::Fault(fault))
        });
        self.cancels.lock().unwrap_or_else(|p| p.into_inner()).remove(&id);
        self.speeds.lock().unwrap_or_else(|p| p.into_inner()).remove(&id);
        self.live.lock().unwrap_or_else(|p| p.into_inner()).remove(&id);

        if !matches!(result, Err(UsenetError::ServersDown(_) | UsenetError::NoSpace { .. })) {
            self.short.lock().unwrap_or_else(|p| p.into_inner()).remove(&id);
        }

        let again = matches!(result, Err(UsenetError::BrokeOff(_))) && {
            let mut broke_off = self.broke_off.lock().unwrap_or_else(|p| p.into_inner());
            let tries = broke_off.entry(id).or_default();
            *tries += 1;
            *tries < BROKE_OFF_TRIES
        };
        if !again {
            self.broke_off.lock().unwrap_or_else(|p| p.into_inner()).remove(&id);
        }

        match result {
            Err(UsenetError::BrokeOff(reason)) if again => {
                self.set_state(id, "queued", Some(&reason))?;
                Ok(Outcome::Waiting { reason })
            }
            Ok(folder) => {
                self.set_state(id, "importing", None)?;
                Ok(Outcome::Ready { folder })
            }
            Err(UsenetError::Cancelled) => {
                self.remove_folder(id);
                self.set_state(id, "cancelled", None)?;
                Ok(Outcome::Cancelled)
            }
            Err(error @ (UsenetError::Db(_) | UsenetError::Sqlite(_))) => Err(error),
            Err(error @ (UsenetError::NoSpace { .. } | UsenetError::ServersDown(_) | UsenetError::NoServer)) => {
                // The fault is here or at the provider, so the release is kept and tried again.
                let reason = error.to_string();
                self.set_state(id, "queued", Some(&reason))?;
                Ok(Outcome::Waiting { reason })
            }
            Err(error) => {
                let reason = error.to_string();
                let lasting = matches!(
                    error,
                    UsenetError::Incomplete(_)
                        | UsenetError::Unpack(_)
                        | UsenetError::Useless(_)
                        | UsenetError::BadNzb(_)
                        | UsenetError::BadArticle(_)
                        | UsenetError::Invalid(_)
                );
                if matches!(error, UsenetError::Unpack(_) | UsenetError::Fault(_)) {
                    self.log_folder(id, &reason);
                }
                self.remove_folder(id);
                self.set_state(id, "failed", Some(&reason))?;
                Ok(match error {
                    UsenetError::IndexerLimit(_) => Outcome::IndexerLimit { reason },
                    _ => Outcome::Failed { reason, lasting },
                })
            }
        }
    }

    async fn run_inner(
        &self,
        id: i64,
        name: &str,
        url: Option<&str>,
        cancel: watch::Receiver<bool>,
    ) -> Result<PathBuf, UsenetError> {
        // Until it has the fetch slot, no other download is let start: see `can_start`.
        let starting = Starting::new(&self.starting);
        let url = url.ok_or_else(|| UsenetError::Nzb("the release is gone from the database".into()))?;
        let servers: Vec<Server> = self.load_servers(true)?.into_iter().map(|(s, _)| s).collect();
        if servers.is_empty() {
            return Err(UsenetError::NoServer);
        }
        let nzb = self.fetch_nzb(url).await?;
        // One download fetches at a time. Waiting for the turn can be cancelled.
        let slot = {
            let mut stop = cancel.clone();
            tokio::select! {
                slot = self.fetch_slot.clone().lock_owned() => slot,
                _ = stop.wait_for(|stop| *stop) => return Err(UsenetError::Cancelled),
            }
        };
        drop(starting);

        let folder_name = format!("{id}-{}", safe_file_name(name).unwrap_or_else(|| "download".into()));
        let folder_name: String = folder_name.chars().take(120).collect();
        let folder = self.downloads_root().join(&folder_name);
        std::fs::create_dir_all(&folder)?;
        let total = nzb.bytes();
        self.db.write().execute(
            "UPDATE download SET state = 'downloading', folder = ?1, total_bytes = ?2, done_bytes = 0, started_at = ?3 WHERE id = ?4",
            params![folder_name, total as i64, now(), id],
        )?;
        let _ = self.events.send(json!({"id": id, "state": "downloading"}));

        // Room for the download, the unpacked copy, and the reserve the admin asked for.
        let reserve = self.settings.get_int("storage.min_free_gb").max(0) as u64 * 1024 * 1024 * 1024;
        if let Ok(free) = fs4::available_space(&folder)
            && free < total.saturating_mul(2).saturating_add(reserve)
        {
            return Err(UsenetError::NoSpace { needed: total.saturating_mul(2).saturating_add(reserve), free });
        }

        let (recovery, main) = split_recovery(nzb.files);

        let progress = Arc::new(AtomicU64::new(0));
        crate::fetch::set_pace(self.settings.get_bool("downloads.paused"), self.speed_limit());
        let ticker = StopWithMe(tokio::spawn(self.clone().report_progress(id, progress.clone())));
        // A folder with no usable note of an earlier run is emptied, so nothing old gets mixed in.
        if crate::fetch::can_resume(&main, &folder) {
            self.resumed.lock().unwrap_or_else(|p| p.into_inner()).insert(id);
        } else {
            self.resumed.lock().unwrap_or_else(|p| p.into_inner()).remove(&id);
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(&folder)?;
        }
        // Stop early when more is missing than the recovery files can make good, or when the
        // first part of the archive shows a password or a fake.
        let first_look = {
            let (engine, release, has_password) = (self.clone(), name.to_string(), nzb.password.is_some());
            Arc::new(move |files: Vec<Beginning>| engine.judge(id, &content::look(&files, &release, has_password)))
        };
        let checks = crate::fetch::Checks {
            first_look: Some(first_look),
            allowance: Some(recovery.iter().map(NzbFile::bytes).sum()),
            inspect_archive: true,
            has_password: nzb.password.is_some(),
            keep_note_on_finish: true,
        };
        let fetched = crate::fetch::fetch_checked(&main, &servers, &folder, &progress, cancel.clone(), &checks).await;
        // The articles are here: the next download can start while this one is repaired and unpacked.
        drop(slot);
        let _processing = Starting::new(&self.processing);
        let report = match fetched {
            Ok(report) => report,
            Err(error) => return Err(error),
        };
        let outcome = self
            .finish(id, name, &folder, report, &recovery, &servers, &progress, cancel, nzb.password.as_deref())
            .await;
        drop(ticker);
        self.db.write().execute(
            "UPDATE download SET done_bytes = ?1 WHERE id = ?2",
            params![progress.load(Ordering::Relaxed).min(i64::MAX as u64) as i64, id],
        )?;
        outcome.map(|()| folder)
    }

    /// It came incomplete. When a server did not answer, that one may have the rest, so it waits for it, but
    /// not for ever: one that is always away would keep a release nobody has from giving way to the next.
    fn later_or_lost(&self, id: i64, reports: &[&FetchReport], lost: String) -> UsenetError {
        let Some(error) = reports.iter().find_map(|r| r.server_errors.first()) else {
            return UsenetError::Incomplete(lost);
        };
        let mut short = self.short.lock().unwrap_or_else(|p| p.into_inner());
        let tries = short.entry(id).or_default();
        *tries += 1;
        if *tries < SHORT_TRIES { UsenetError::ServersDown(error.clone()) } else { UsenetError::Incomplete(lost) }
    }

    #[allow(clippy::too_many_arguments)]
    async fn finish(
        &self,
        id: i64,
        release: &str,
        folder: &Path,
        report: FetchReport,
        recovery: &[NzbFile],
        servers: &[Server],
        progress: &AtomicU64,
        cancel: watch::Receiver<bool>,
        password: Option<&str>,
    ) -> Result<(), UsenetError> {
        if report.total_articles() > 0 && report.bad_articles() == report.total_articles() {
            // Nothing arrived at all: say what the servers said instead of "needs repair".
            return Err(match report.server_errors.first() {
                Some(error) => UsenetError::ServersDown(error.clone()),
                None => UsenetError::Incomplete("none of its articles are on the server any more".into()),
            });
        }
        // A broken release note or checksum list is dropped; it never fails a release.
        for extra in report.bad_extra_files() {
            tracing::info!(download = id, file = %extra.name, "an extra file did not arrive whole and is left out");
            if let Some(path) = &extra.path {
                let _ = std::fs::remove_file(path);
            }
        }
        // The names in the articles, by those on disk.
        let inner: HashMap<String, String> = report
            .files
            .iter()
            .filter_map(|f| Some((f.path.as_ref()?.file_name()?.to_string_lossy().into_owned(), f.inner.clone()?)))
            .collect();
        // Hidden names are put right first: repair and unpacking go by the names.
        let renamed = content::name_recovery(folder) + post::restore_names(folder);
        if renamed > 0 {
            // The note names files that are gone now: a restart from here begins anew.
            crate::fetch::clear_resume_note(folder);
            tracing::info!(download = id, renamed, "files got their real names back from the par2 set");
        }
        let mut repaired = false;
        // A whole file the par2 set names and the folder lacks: every article that came passed its
        // check, and still an archive part is missing. Unpacking would end in "Missing volume".
        let missing = post::missing_from_set(folder);
        if !missing.is_empty() {
            tracing::warn!(download = id, files = ?missing, "files of the post are missing; repairing with par2");
        }
        if !report.bad_needed_files().is_empty() || !missing.is_empty() {
            let bad = report.bad_articles();
            let total = report.total_articles();
            let only_par2_bad = missing.is_empty()
                && report.bad_needed_files().iter().all(|f| f.name.to_ascii_lowercase().ends_with(".par2"));
            if post::main_par2(folder).is_none() && recovery.is_empty() {
                if only_par2_bad {
                    // All payload files arrived intact; only the .par2 index was missing.
                } else {
                    let lost = format!(
                        "{bad} of {total} articles are missing or damaged and it cannot be repaired (the post has no par2 files)"
                    );
                    return Err(self.later_or_lost(id, &[&report], lost));
                }
            } else if recovery.is_empty() && !missing.is_empty() {
                let lost = format!(
                    "the post lacks {} and has no recovery volumes to make {} again",
                    name_list(&missing),
                    if missing.len() == 1 { "it" } else { "them" }
                );
                return Err(self.later_or_lost(id, &[&report], lost));
            } else {
                self.set_state(id, "repairing", None)?;
                // The recovery files need the connections too: they wait for the download that has them.
                let recovered = {
                    let _slot = self.fetch_slot.lock().await;
                    fetch(recovery, servers, folder, progress, cancel.clone()).await?
                };
                if post::restore_names(folder) > 0 {
                    crate::fetch::clear_resume_note(folder);
                }
                if post::main_par2(folder).is_none() {
                    if !only_par2_bad {
                        let lost = format!(
                            "{bad} of {total} articles are missing or damaged and it cannot be repaired (the post has no par2 files)"
                        );
                        return Err(self.later_or_lost(id, &[&report, &recovered], lost));
                    }
                } else {
                    tracing::info!(download = id, bad, total, volumes = recovered.files.len(), "repairing with par2");
                    post::repair(folder).await.map_err(|e| {
                        if post::broke_off(&e) {
                            return UsenetError::BrokeOff(e);
                        }
                        let lost = if missing.is_empty() {
                            e
                        } else {
                            format!(
                                "the post lacks {} and the repair could not make it again: {e}",
                                name_list(&missing)
                            )
                        };
                        self.later_or_lost(id, &[&report, &recovered], lost)
                    })?;
                    repaired = true;
                }
            }
        }
        if *cancel.borrow() {
            return Err(UsenetError::Cancelled);
        }
        // What still has no name that says what it is gets one by how it begins. Away from what answers people: pieces are
        // put together by copying them.
        let name_files = async || -> Result<(), UsenetError> {
            let (folder_of_it, inner, release) = (folder.to_path_buf(), inner.clone(), release.to_string());
            let named = tokio::task::spawn_blocking(move || content::name_files(&folder_of_it, &inner, &release))
                .await
                .map_err(|e| UsenetError::Fault(format!("its files could not be named ({e})")))??;
            // The note names files that are gone then.
            if named > 0 {
                crate::fetch::clear_resume_note(folder);
                tracing::info!(download = id, named, "files got a name by what is in them");
            }
            Ok(())
        };
        name_files().await?;
        if !post::archives(folder).is_empty() {
            self.set_state(id, "unpacking", None)?;
            crate::fetch::clear_resume_note(folder);
            let evened = post::even_volume_numbers(folder);
            if evened > 0 {
                tracing::info!(download = id, evened, "archive volumes got the number width of their set");
            }
            if let Err(first) = post::unpack(folder, password).await {
                // Every article passed its own check and the archive is still bad: the post itself
                // has a fault. Its recovery volumes can mend that, so repair once and unpack again.
                // One that crashed may do better with the repaired files.
                if post::was_ended(&first) || repaired || recovery.is_empty() {
                    return Err(not_unpacked(first));
                }
                tracing::warn!(download = id, error = %first, "unpacking failed; repairing with par2 and trying again");
                self.set_state(id, "repairing", None)?;
                {
                    let _slot = self.fetch_slot.lock().await;
                    fetch(recovery, servers, folder, progress, cancel.clone()).await?;
                }
                // The recovery volumes can be the first par2 files the folder has: they know the
                // real names, and the repair goes by the names the set gives.
                post::restore_names(folder);
                if post::main_par2(folder).is_none() {
                    return Err(not_unpacked(first));
                }
                post::repair(folder)
                    .await
                    .map_err(|e| not_unpacked(format!("{first}; the repair that followed also failed: {e}")))?;
                if *cancel.borrow() {
                    return Err(UsenetError::Cancelled);
                }
                self.set_state(id, "unpacking", None)?;
                name_files().await?;
                post::even_volume_numbers(folder);
                post::unpack(folder, password).await.map_err(not_unpacked)?;
            }
            // What came out of an archive can have no ending either.
            name_files().await?;
        }
        post::remove_par2(folder);
        crate::fetch::clear_resume_note(folder);
        Ok(())
    }

    /// The speed limit that holds now, in KB/s: the one for the slow hours inside them, else the usual one.
    fn speed_limit(&self) -> u64 {
        let usual = self.settings.get_int("usenet.max_kbps").max(0) as u64;
        let slow = self.settings.get_int("usenet.slow_kbps").max(0) as u64;
        if slow == 0 {
            return usual;
        }
        let hour = chrono::Timelike::hour(&chrono::Local::now()) as i64;
        let (from, to) = (self.settings.get_int("usenet.slow_from_hour"), self.settings.get_int("usenet.slow_to_hour"));
        if in_hours(hour, from, to) { slow } else { usual }
    }

    /// Write progress to the database once a second and tell the UI.
    async fn report_progress(self, id: i64, progress: Arc<AtomicU64>) {
        let mut last = 0u64;
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        tick.tick().await;
        let mut seconds = 0u64;
        loop {
            tick.tick().await;
            seconds += 1;
            // The pause switch and the speed limit apply at once, also to a download under way.
            crate::fetch::set_pace(self.settings.get_bool("downloads.paused"), self.speed_limit());
            let done = progress.load(Ordering::Relaxed);
            let speed = done.saturating_sub(last);
            last = done;
            self.speeds.lock().unwrap_or_else(|p| p.into_inner()).insert(id, speed);
            self.live.lock().unwrap_or_else(|p| p.into_inner()).insert(id, done);
            // Once a second only in memory: written every second, on a disk busy with the
            // downloads themselves, this one-line update held the database writer for seconds.
            if progress_write_due(seconds) {
                let written = self.db.write().execute(
                    "UPDATE download SET done_bytes = ?1 WHERE id = ?2",
                    params![done.min(i64::MAX as u64) as i64, id],
                );
                if written.is_err() {
                    break;
                }
            }
            let _ = self.events.send(json!({"id": id, "doneBytes": done, "speed": speed}));
        }
    }
}

/// How often the bytes of a running download are written to the database. In between they are
/// kept in memory, where the page reads them.
pub const PROGRESS_WRITE_SECS: u64 = 20;

/// Whether the progress of a running download is written to the database after `seconds`.
pub fn progress_write_due(seconds: u64) -> bool {
    seconds.is_multiple_of(PROGRESS_WRITE_SECS)
}

/// What an indexer says instead of an NZB file when it gives no more: the newznab errors for requests and downloads.
fn limit_error(text: &str) -> Option<String> {
    use ar_parser::xml::{attribute, opening_tags};
    if text.contains("<nzb") {
        return None;
    }
    let (tag, _) = opening_tags(text, "error").next()?;
    let code = attribute(tag, "code").filter(|code| matches!(code.as_str(), "500" | "501" | "429"))?;
    Some(format!("{} (code {code})", attribute(tag, "description").unwrap_or_default()))
}

/// Whether `hour` is in the hours from `from` up to and with `to`. An end before the start runs through midnight.
fn in_hours(hour: i64, from: i64, to: i64) -> bool {
    if from <= to { (from..=to).contains(&hour) } else { hour >= from || hour <= to }
}

/// Split a post into what is fetched first and the recovery volumes, which wait until something is
/// damaged. A post whose par2 files are all recovery volumes (`x.vol-01.par2`, with no plain
/// `x.par2`) gets its smallest one fetched first: each volume holds the index too, and without
/// it hidden names cannot be put right nor a missing file be seen.
fn split_recovery(files: Vec<NzbFile>) -> (Vec<NzbFile>, Vec<NzbFile>) {
    let (mut recovery, mut main): (Vec<NzbFile>, Vec<NzbFile>) =
        files.into_iter().partition(|f| f.is_par2() && f.name.to_lowercase().contains(".vol"));
    if !main.iter().any(NzbFile::is_par2)
        && let Some(smallest) = (0..recovery.len()).min_by_key(|&i| recovery[i].bytes())
    {
        main.push(recovery.remove(smallest));
    }
    (recovery, main)
}

/// "a.part02.rar", "a.part02.rar and a.part03.rar", or the first two and how many more.
fn name_list(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [a, b] => format!("{a} and {b}"),
        [a, b, rest @ ..] => format!("{a}, {b} and {} more", rest.len()),
    }
}

#[cfg(test)]
mod fault_tests {
    use super::*;

    #[tokio::test]
    async fn a_fault_is_told_and_what_it_held_is_let_go() {
        let slot = Arc::new(tokio::sync::Mutex::new(()));
        let ticker = tokio::spawn(std::future::pending::<()>());
        let still = ticker.abort_handle();
        let held = slot.clone();
        let work = async move {
            let _turn = held.lock_owned().await;
            let _ticker = StopWithMe(ticker);
            tokio::task::yield_now().await;
            let none: Vec<u8> = Vec::new();
            none[1..].len()
        };
        let said = or_fault(work).await.unwrap_err();
        assert!(said.contains("out of range"), "{said}");
        assert!(slot.try_lock().is_ok(), "the next download can have its turn");
        tokio::task::yield_now().await;
        assert!(still.is_finished());
        assert_eq!(or_fault(async { 5 }).await, Ok(5));
    }
}

#[cfg(test)]
mod hour_tests {
    use super::in_hours;

    #[test]
    fn slow_hours_can_run_through_the_night() {
        assert!(in_hours(19, 18, 23) && in_hours(23, 18, 23) && !in_hours(17, 18, 23));
        assert!(in_hours(23, 22, 6) && in_hours(3, 22, 6) && in_hours(6, 22, 6) && !in_hours(12, 22, 6));
    }
}

#[cfg(test)]
mod progress_tests {
    use super::*;

    #[test]
    fn progress_is_written_now_and_then_and_shown_as_it_is() {
        // Written once in twenty seconds, not every second.
        let written = (1..=60).filter(|s| progress_write_due(*s)).count();
        assert_eq!(written, 3);

        let db = Db::open_temp().unwrap();
        let data_dir = db.path().parent().unwrap().to_path_buf();
        let settings = Settings::load(db.clone()).unwrap();
        let usenet = Usenet::new(db.clone(), settings, &data_dir);
        let id = {
            let conn = db.write();
            conn.execute_batch(
                "INSERT INTO title (id, kind, name, sort_name, added_at) VALUES (1, 'movie', 'Made Up Film', 'made up film', 1);
                 INSERT INTO item (id, title_id, kind, state, state_changed_at) VALUES (1, 1, 'movie', 'downloading', 1);
                 INSERT INTO download (item_id, protocol, name, state, total_bytes, done_bytes, created_at)
                   VALUES (1, 'usenet', 'Made.Up.Film', 'downloading', 1000, 100, 1);",
            )
            .unwrap();
            conn.last_insert_rowid()
        };
        assert_eq!(usenet.downloads(10).unwrap()[0].done_bytes, 100);
        // The figure of this second, kept in memory, is what the page sees.
        usenet.live.lock().unwrap().insert(id, 640);
        assert_eq!(usenet.downloads(10).unwrap()[0].done_bytes, 640);
        let stored: i64 = db.read().unwrap().query_row("SELECT done_bytes FROM download", [], |r| r.get(0)).unwrap();
        assert_eq!(stored, 100, "nothing was written for it");
    }
}

#[cfg(test)]
mod recovery_tests {
    use super::*;
    use crate::nzb::Segment;

    #[test]
    fn an_indexer_that_gives_no_more_files_is_told_from_a_broken_nzb() {
        let said = |code: &str| {
            limit_error(&format!("<?xml version=\"1.0\"?><error code=\"{code}\" description=\"Enough\"/>"))
        };
        assert_eq!(said("501").as_deref(), Some("Enough (code 501)"));
        assert!(said("500").is_some() && said("300").is_none());
        assert_eq!(limit_error("<nzb><file subject=\"x\"/></nzb>"), None);
    }

    fn file(name: &str, bytes: u64) -> NzbFile {
        NzbFile {
            subject: format!("\"{name}\" yEnc (1/1)"),
            name: name.to_string(),
            named_by_subject: true,
            groups: vec!["alt.binaries.test".into()],
            segments: vec![Segment { number: 1, bytes, message_id: format!("{name}@test") }],
        }
    }

    fn names(files: &[NzbFile]) -> Vec<&str> {
        files.iter().map(|f| f.name.as_str()).collect()
    }

    #[test]
    fn a_post_with_only_recovery_volumes_gets_the_smallest_fetched_first() {
        let (recovery, main) = split_recovery(vec![
            file("Movie.Name.2020-GRP.part01.rar", 1000),
            file("Movie.Name.2020-GRP.part010.rar", 1000),
            file("Movie.Name.2020-GRP.vol-02.par2", 300),
            file("Movie.Name.2020-GRP.vol-01.par2", 100),
            file("Movie.Name.2020-GRP.vol-04.par2", 600),
        ]);
        assert_eq!(
            names(&main),
            ["Movie.Name.2020-GRP.part01.rar", "Movie.Name.2020-GRP.part010.rar", "Movie.Name.2020-GRP.vol-01.par2"]
        );
        assert_eq!(names(&recovery), ["Movie.Name.2020-GRP.vol-02.par2", "Movie.Name.2020-GRP.vol-04.par2"]);

        // With a plain index, every volume waits.
        let (recovery, main) = split_recovery(vec![
            file("Movie.Name.2020-GRP.part01.rar", 1000),
            file("Movie.Name.2020-GRP.par2", 50),
            file("Movie.Name.2020-GRP.vol00+01.par2", 100),
        ]);
        assert_eq!(names(&main), ["Movie.Name.2020-GRP.part01.rar", "Movie.Name.2020-GRP.par2"]);
        assert_eq!(names(&recovery), ["Movie.Name.2020-GRP.vol00+01.par2"]);
    }
}
