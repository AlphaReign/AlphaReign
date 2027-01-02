//! The torrent downloader: adds a torrent, follows it until it is whole, and keeps it
//! seeding after its files are in the library until the seeding rules are met.
//!
//! The BitTorrent work itself is done by librqbit. This crate ties it to AlphaReign's `download`
//! table, in the same shape as the Usenet engine: `run` takes a queued download to its end.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ar_db::rusqlite::{self, OptionalExtension, params};
use ar_db::{Db, DbError, Settings, now};
use librqbit::api::TorrentIdOrHash;
use librqbit::dht::DhtPersistenceConfig;
use librqbit::limits::LimitsConfig;
use librqbit::{
    AddTorrent, AddTorrentOptions, DhtSessionConfig, ListenerOptions, ManagedTorrent, Session, SessionOptions,
    SessionPersistenceConfig,
};
use serde_json::{Value, json};
use tokio::sync::{OnceCell, broadcast, watch};

#[derive(Debug, thiserror::Error)]
pub enum TorrentError {
    #[error(transparent)]
    Db(#[from] DbError),
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("file error: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0} was not found")]
    NotFound(&'static str),
    #[error("the torrent downloader could not start: {0}")]
    Engine(String),
}

/// How a download ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The files are in `folder`, whole, ready to import. The torrent goes on seeding from there.
    Ready {
        folder: PathBuf,
    },
    /// It cannot be completed from this release. The reason is for the admin.
    Failed {
        reason: String,
    },
    /// A season pack that was judged by its first files, and why the rest was not fetched. `offer`: a person may
    /// still want it, so what is there stays.
    Stopped {
        reason: String,
        offer: bool,
    },
    Cancelled,
    /// The torrent downloader could not start, for a cause that is not this torrent's. The
    /// download stays queued, with the cause as its note, and is tried again later.
    Waiting {
        reason: String,
    },
}

const NO_PEER: &str = "no peer answered";
const NOTHING_ARRIVED: &str = "nothing arrived for";

/// Whether a download failed because nobody seeds the torrent, by the reason of [`Outcome::Failed`].
pub fn had_no_peers(reason: &str) -> bool {
    reason.starts_with(NO_PEER) || reason.starts_with(NOTHING_ARRIVED)
}

/// How often the bytes of a running torrent are written to the database.
pub const PROGRESS_WRITE_SECS: u64 = 20;

/// How long a failed start of the torrent downloader is remembered before it is tried again.
const START_RETRY_SECS: i64 = 60;

/// Told how many video files a download holds once that is known, before it is fetched: the
/// download's id and the count. A "season pack" that holds one video is one episode.
pub type FilesKnown = Arc<dyn Fn(i64, usize) + Send + Sync>;

/// Asked, once the file list is known and before the data is fetched, whether the download should
/// stop: given the download's id and the names of its videos, the reason to stop, or `None`.
pub type FilesCheck = Arc<dyn Fn(i64, &[String]) -> Option<String> + Send + Sync>;

/// What the first files of a season pack say about all of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Look {
    /// The rest may come.
    Fetch,
    /// It is not wanted, and why: the rest is not fetched.
    Refuse(String),
    /// Something is wrong that can be this episode's alone, such as its length, so a second one is looked at. When
    /// that one is not right either, the rest is not fetched. `offer`: a person may still want it.
    Doubt { why: String, offer: bool },
}

/// The videos of a torrent: name in the torrent, and size.
pub type Videos = Vec<(PathBuf, u64)>;
pub type Judging = std::pin::Pin<Box<dyn Future<Output = Look> + Send>>;

type ChooseFirst = Box<dyn Fn(i64, &Videos) -> Option<Vec<usize>> + Send + Sync>;
type JudgeFirst = Box<dyn Fn(i64, PathBuf, Videos, usize) -> Judging + Send + Sync>;

/// Asks for one or two files of a torrent before all the others, to judge it by them.
pub struct FirstLook {
    /// Given the download's id and its videos (name in the torrent, size): the places in that list of those to look at,
    /// in order. Empty: all of it may come. None: not a torrent this is for.
    pub choose: ChooseFirst,
    /// Given the download's id, its folder, its videos and the place of the one that is there.
    pub judge: JudgeFirst,
}

/// Whether a file name is a video, by its extension.
pub fn is_video_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    !ar_db::names::is_of_a_mac(name)
        && [".mkv", ".mp4", ".avi", ".m4v", ".ts", ".wmv", ".mov", ".webm", ".mpg"]
            .iter()
            .any(|ext| lower.ends_with(ext))
}

#[cfg(test)]
#[test]
fn what_a_mac_lays_beside_a_video_is_none() {
    assert!(is_video_name("Made.Up.2001.mkv"));
    assert!(!is_video_name("._Made.Up.2001.mkv"));
}

#[derive(Clone)]
pub struct Torrents {
    db: Db,
    settings: Settings,
    default_root: PathBuf,
    /// The folder in the media folder that the downloads are in, when that is mounted higher than it was.
    inside: Option<String>,
    fixed_root: Option<PathBuf>,
    /// Where librqbit keeps what it needs to go on after a restart.
    state_dir: PathBuf,
    /// Made at the first torrent, so an install that uses no torrents opens no port.
    session: Arc<OnceCell<Arc<Session>>>,
    /// Why the downloader could not start the last time it was tried, and when.
    start_error: Arc<Mutex<Option<(String, i64)>>>,
    cancels: Arc<Mutex<HashMap<i64, watch::Sender<bool>>>>,
    speeds: Arc<Mutex<HashMap<i64, u64>>>,
    /// The bytes each running torrent has, kept here every second for the page; the database
    /// gets them every `PROGRESS_WRITE_SECS` and when the torrent is done.
    live: Arc<Mutex<HashMap<i64, u64>>>,
    /// Last `stats().uploaded_bytes` observed per download ID in the current `librqbit` session,
    /// so uploaded bytes accumulate across process restarts instead of resetting to 0.
    session_uploaded: Arc<Mutex<HashMap<i64, u64>>>,
    events: broadcast::Sender<Value>,
    files_known: Option<FilesKnown>,
    files_check: Option<FilesCheck>,
    first_look: Arc<std::sync::OnceLock<FirstLook>>,
}

/// The announce addresses in the setting: one on each line; empty lines and lines that are
/// not an address are left out.
pub fn extra_trackers(setting: &str) -> Vec<String> {
    let mut list: Vec<String> =
        setting.lines().map(str::trim).filter(|line| is_tracker_address(line)).map(str::to_string).collect();
    list.dedup();
    list
}

/// True for an address a tracker can be reached at.
pub fn is_tracker_address(line: &str) -> bool {
    ["udp://", "http://", "https://", "ws://", "wss://"]
        .iter()
        .any(|scheme| line.len() > scheme.len() && line.starts_with(scheme) && !line.contains(char::is_whitespace))
}

/// A name that is safe as one folder name on every platform.
fn safe_name(name: &str) -> String {
    let cleaned: String =
        name.chars()
            .map(|c| {
                if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                    ' '
                } else {
                    c
                }
            })
            .collect();
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let cleaned = cleaned.trim_matches(|c: char| c == '.' || c == ' ').to_string();
    if cleaned.is_empty() { "download".into() } else { cleaned.chars().take(100).collect() }
}

impl Torrents {
    pub fn new(db: Db, settings: Settings, data_dir: &Path) -> Self {
        let (events, _) = broadcast::channel(256);
        Self {
            db,
            settings,
            inside: None,
            default_root: data_dir.join("downloads").join("torrents"),
            fixed_root: None,
            state_dir: data_dir.join("torrent-state"),
            session: Arc::default(),
            start_error: Arc::default(),
            cancels: Arc::default(),
            speeds: Arc::default(),
            live: Arc::default(),
            session_uploaded: Arc::default(),
            files_known: None,
            files_check: None,
            first_look: Arc::default(),
            events,
        }
    }

    /// Where torrents are downloaded when no media folder is given at start or set in the app.
    /// Be told how many videos a download holds once its file list is known.
    pub fn with_files_known(mut self, told: FilesKnown) -> Self {
        self.files_known = Some(told);
        self
    }

    /// Judge a season pack by its first files. It is given once, when what judges them exists.
    pub fn look_first(&self, look: FirstLook) {
        let _ = self.first_look.set(look);
    }

    pub fn with_files_check(mut self, check: FilesCheck) -> Self {
        self.files_check = Some(check);
        self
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

    /// Keep torrent folders in `root` and not under the data folder.
    pub fn with_downloads_root(mut self, root: PathBuf) -> Self {
        self.fixed_root = Some(root);
        self
    }

    /// The folder torrents are downloaded to and seeded from.
    pub fn downloads_root(&self) -> PathBuf {
        if let Some(fixed) = &self.fixed_root {
            return fixed.clone();
        }
        let set = self.settings.get_text("storage.media_dir");
        if set.trim().is_empty() {
            self.default_root.clone()
        } else {
            ar_db::media::downloads(Path::new(set.trim()), self.inside.as_deref()).join("torrents")
        }
    }

    /// Progress and state changes, for the live update channel.
    pub fn subscribe(&self) -> broadcast::Receiver<Value> {
        self.events.subscribe()
    }

    /// Bytes per second of a running download, when it runs.
    pub fn speed_of(&self, id: i64) -> Option<u64> {
        self.speeds.lock().unwrap_or_else(|p| p.into_inner()).get(&id).copied()
    }

    /// The bytes a running torrent has this second; the database has them as of the last write.
    pub fn progress_of(&self, id: i64) -> Option<u64> {
        self.live.lock().unwrap_or_else(|p| p.into_inner()).get(&id).copied()
    }

    /// Why the torrent downloader cannot start, while that is so. `None` when it runs, or when
    /// no torrent has needed it yet.
    pub fn start_problem(&self) -> Option<String> {
        if self.session.get().is_some() {
            return None;
        }
        self.start_error.lock().unwrap_or_else(|p| p.into_inner()).as_ref().map(|(why, _)| why.clone())
    }

    /// The folder the downloader keeps its own notes in: the torrents to go on with after a
    /// restart, and what the DHT learned. Inside the data folder, whatever the home folder is.
    pub fn state_dir(&self) -> &Path {
        &self.state_dir
    }

    /// True when at least one finished torrent is marked as seeding in the database.
    pub fn has_seeding(&self) -> bool {
        self.db
            .read()
            .ok()
            .and_then(|conn| {
                conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM download WHERE protocol = 'torrent' AND seeding = 1)",
                    [],
                    |r| r.get::<_, bool>(0),
                )
                .ok()
            })
            .unwrap_or(false)
    }

    /// Start the torrent downloader if it does not run yet. A start that failed is not tried
    /// again for a minute; the cause is kept for [`Self::start_problem`].
    pub async fn start(&self) -> Result<(), TorrentError> {
        self.session().await.map(|_| ())
    }

    async fn session(&self) -> Result<Arc<Session>, TorrentError> {
        if self.session.get().is_none()
            && let Some((why, at)) = self.start_error.lock().unwrap_or_else(|p| p.into_inner()).clone()
            && now() - at < START_RETRY_SECS
        {
            return Err(TorrentError::Engine(why));
        }
        let started = self.start_session().await;
        let mut memo = self.start_error.lock().unwrap_or_else(|p| p.into_inner());
        match &started {
            Ok(_) => *memo = None,
            Err(TorrentError::Engine(why)) => *memo = Some((why.clone(), now())),
            Err(other) => *memo = Some((other.to_string(), now())),
        }
        started
    }

    async fn start_session(&self) -> Result<Arc<Session>, TorrentError> {
        let session = self
            .session
            .get_or_try_init(|| async {
                let root = self.downloads_root();
                std::fs::create_dir_all(&root)
                    .map_err(|e| TorrentError::Engine(format!("the folder {} cannot be made: {e}", root.display())))?;
                ar_db::closed::create_folder(&self.state_dir).map_err(|e| {
                    TorrentError::Engine(format!("the folder {} cannot be made: {e}", self.state_dir.display()))
                })?;
                let port = self.settings.get_int("torrents.listen_port").clamp(1024, 65535) as u16;
                // The port peers are told to use. It differs from the one listened on when a
                // container or a router maps another outside port to it (6882 outside, 6881 inside).
                let announce = match self.settings.get_int("torrents.announce_port") {
                    p @ 1024..=65535 => p as u16,
                    _ => port,
                };
                let limit = |key: &str| {
                    let bytes = self.settings.get_int(key).clamp(0, 4_000_000) as u32 * 1024;
                    std::num::NonZeroU32::new(bytes)
                };
                let make_options = |listen_addr: std::net::SocketAddr| SessionOptions {
                    // Without a port to be reached on, a torrent can take but hardly give back.
                    listen: Some(ListenerOptions {
                        listen_addr,
                        announce_port: Some(announce),
                        enable_upnp_port_forwarding: self.settings.get_bool("torrents.upnp"),
                        ..Default::default()
                    }),
                    // Everything the downloader writes stays in the data folder. Left to itself,
                    // the DHT keeps its notes under the home folder, which a container user may
                    // not have: "/.cache/com.rqbit.dht: Permission denied".
                    dht: Some(DhtSessionConfig {
                        port: Some(port),
                        persistence: Some(DhtPersistenceConfig {
                            config_filename: Some(self.state_dir.join("dht.json")),
                            ..Default::default()
                        }),
                        ..Default::default()
                    }),
                    ratelimits: LimitsConfig {
                        download_bps: limit("torrents.max_download_kbps"),
                        upload_bps: limit("torrents.max_upload_kbps"),
                    },
                    fastresume: true,
                    persistence: Some(SessionPersistenceConfig::Json { folder: Some(self.state_dir.clone()) }),
                    ..Default::default()
                };
                tracing::info!(folder = %root.display(), "starting the torrent downloader");
                match Session::new_with_opts(root.clone(), make_options((std::net::Ipv6Addr::UNSPECIFIED, port).into()))
                    .await
                {
                    Ok(session) => Ok(session),
                    Err(v6_err) => {
                        tracing::info!(error = %v6_err, "IPv6 torrent listener unavailable; falling back to IPv4");
                        Session::new_with_opts(root, make_options((std::net::Ipv4Addr::UNSPECIFIED, port).into()))
                            .await
                            .map_err(|e| TorrentError::Engine(format!("{e:#}")))
                    }
                }
            })
            .await?;
        Ok(session.clone())
    }

    fn set_state(&self, id: i64, state: &str, error: Option<&str>) -> Result<(), TorrentError> {
        let finished = matches!(state, "failed" | "cancelled").then(now);
        self.db.write().execute(
            "UPDATE download SET state = ?1, error = ?2, finished_at = coalesce(?3, finished_at) WHERE id = ?4",
            params![state, error, finished, id],
        )?;
        let _ = self.events.send(json!({"id": id, "state": state}));
        Ok(())
    }

    /// Set a download's state from outside, for example when its import found nothing usable.
    pub fn mark(&self, id: i64, state: &str, error: Option<&str>) -> Result<(), TorrentError> {
        self.set_state(id, state, error)
    }

    /// The folder a download's files are in, when it has one.
    pub fn folder_of(&self, id: i64) -> Result<Option<PathBuf>, TorrentError> {
        let folder: Option<Option<String>> =
            self.db.read()?.query_row("SELECT folder FROM download WHERE id = ?1", [id], |r| r.get(0)).optional()?;
        Ok(folder.flatten().map(|f| self.downloads_root().join(f)))
    }

    fn info_hash_of(&self, id: i64) -> Result<Option<String>, TorrentError> {
        let hash: Option<Option<String>> =
            self.db.read()?.query_row("SELECT info_hash FROM download WHERE id = ?1", [id], |r| r.get(0)).optional()?;
        Ok(hash.flatten())
    }

    /// Take a torrent out of the downloader and keep its files, to go on later.
    async fn set_aside(&self, id: i64) {
        if let (Ok(Some(hash)), Some(session)) = (self.info_hash_of(id), self.session.get())
            && let Ok(key) = TorrentIdOrHash::parse(&hash)
            && let Err(error) = session.delete(key, false).await
        {
            tracing::debug!(download = id, %error, "the torrent was not in the downloader");
        }
    }

    /// Take the torrent of a download out of the downloader and delete its files.
    pub async fn remove(&self, id: i64) {
        if let (Ok(Some(hash)), Some(session)) = (self.info_hash_of(id), self.session.get())
            && let Ok(key) = TorrentIdOrHash::parse(&hash)
            && let Err(error) = session.delete(key, true).await
        {
            tracing::debug!(download = id, %error, "the torrent was not in the downloader");
        }
        // Whatever the downloader left behind goes too. Only ever a folder directly under the root.
        if let Ok(Some(folder)) = self.folder_of(id)
            && folder.parent() == Some(self.downloads_root().as_path())
            && folder.is_dir()
        {
            let _ = std::fs::remove_dir_all(&folder);
        }
    }

    /// Stop a download. A running one notices within a second; a waiting one ends here.
    pub async fn cancel(&self, id: i64) -> Result<(), TorrentError> {
        let running =
            self.cancels.lock().unwrap_or_else(|p| p.into_inner()).get(&id).map(|stop| stop.send(true).is_ok());
        if running != Some(true) {
            self.remove(id).await;
            self.set_state(id, "cancelled", None)?;
        }
        Ok(())
    }

    /// The unfinished torrent downloads of an item.
    pub fn open_downloads_of_item(&self, item_id: i64) -> Result<Vec<i64>, TorrentError> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT id FROM download WHERE item_id = ?1 AND protocol = 'torrent'
               AND state NOT IN ('imported', 'failed', 'cancelled')",
        )?;
        Ok(stmt.query_map([item_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    /// Downloads the last shutdown cut off go back in the queue. Their files stay: the
    /// downloader checks what is there and fetches only the rest.
    pub fn recover_interrupted(&self) -> Result<Vec<i64>, TorrentError> {
        let ids: Vec<i64> = {
            let conn = self.db.read()?;
            let mut stmt = conn
                .prepare("SELECT id FROM download WHERE protocol = 'torrent' AND state = 'downloading' ORDER BY id")?;
            stmt.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        for id in &ids {
            self.db.write().execute("UPDATE download SET state = 'queued', error = NULL WHERE id = ?1", [id])?;
        }
        Ok(ids)
    }

    /// Run one queued torrent download to its end.
    pub async fn run(&self, id: i64) -> Result<Outcome, TorrentError> {
        let row: Option<(String, String, Option<String>)> = self
            .db
            .read()?
            .query_row(
                "SELECT d.state, d.name, r.download_url FROM download d LEFT JOIN release r ON r.id = d.release_id WHERE d.id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((state, name, url)) = row else { return Err(TorrentError::NotFound("The download")) };
        if state != "queued" {
            // Cancelled while it waited, or already handled.
            return Ok(Outcome::Cancelled);
        }
        let Some(url) = url else {
            self.set_state(id, "failed", Some("the release is gone from the database"))?;
            return Ok(Outcome::Failed { reason: "the release is gone from the database".into() });
        };
        // A downloader that cannot start is no fault of this torrent: it waits, with the cause.
        if let Err(error) = self.session().await {
            let reason = error.to_string();
            self.db.write().execute("UPDATE download SET error = ?1 WHERE id = ?2", params![reason, id])?;
            let _ = self.events.send(json!({"id": id, "state": "queued"}));
            return Ok(Outcome::Waiting { reason });
        }
        let (stop, cancel) = watch::channel(false);
        self.cancels.lock().unwrap_or_else(|p| p.into_inner()).insert(id, stop);
        let result = self.run_inner(id, &name, &url, cancel).await;
        self.cancels.lock().unwrap_or_else(|p| p.into_inner()).remove(&id);
        self.speeds.lock().unwrap_or_else(|p| p.into_inner()).remove(&id);
        self.live.lock().unwrap_or_else(|p| p.into_inner()).remove(&id);

        match result {
            Ok(Outcome::Ready { folder }) => {
                self.set_state(id, "importing", None)?;
                Ok(Outcome::Ready { folder })
            }
            Ok(Outcome::Cancelled) => {
                self.remove(id).await;
                self.set_state(id, "cancelled", None)?;
                Ok(Outcome::Cancelled)
            }
            Ok(Outcome::Failed { reason }) => {
                self.remove(id).await;
                self.set_state(id, "failed", Some(&reason))?;
                Ok(Outcome::Failed { reason })
            }
            Ok(Outcome::Stopped { reason, offer }) => {
                // What is there stays while a person may still want it: then it goes on from here.
                if offer {
                    self.set_aside(id).await;
                } else {
                    self.remove(id).await;
                }
                self.set_state(id, "failed", Some(&reason))?;
                Ok(Outcome::Stopped { reason, offer })
            }
            Ok(Outcome::Waiting { reason }) => {
                // It waits outside the downloader with what it has; it is added again when tried again.
                self.set_aside(id).await;
                self.set_state(id, "queued", Some(&reason))?;
                Ok(Outcome::Waiting { reason })
            }
            Err(error @ TorrentError::Engine(_)) => {
                let reason = error.to_string();
                self.set_state(id, "queued", Some(&reason))?;
                Ok(Outcome::Waiting { reason })
            }
            Err(error @ (TorrentError::Db(_) | TorrentError::Sqlite(_))) => Err(error),
            Err(error) => {
                let reason = error.to_string();
                self.remove(id).await;
                self.set_state(id, "failed", Some(&reason))?;
                Ok(Outcome::Failed { reason })
            }
        }
    }

    async fn run_inner(
        &self,
        id: i64,
        name: &str,
        url: &str,
        mut cancel: watch::Receiver<bool>,
    ) -> Result<Outcome, TorrentError> {
        let session = self.session().await?;
        let folder_name = format!("{id}-{}", safe_name(name));
        let folder = self.downloads_root().join(&folder_name);
        std::fs::create_dir_all(&folder)?;
        self.db.write().execute(
            "UPDATE download SET state = 'downloading', folder = ?1, started_at = coalesce(started_at, ?2), error = NULL WHERE id = ?3",
            params![folder_name, now(), id],
        )?;
        let _ = self.events.send(json!({"id": id, "state": "downloading"}));

        // A magnet link has to find peers before anything is known about the torrent.
        let wait_for_peers =
            Duration::from_secs(self.settings.get_int("torrents.stall_minutes").clamp(1, 1440) as u64 * 60);
        // A pack of the file rules begins only when it is chosen what comes first: on a fast line all of it would
        // be here before that.
        let for_rule = "SELECT for_rule = 2 FROM download WHERE id = ?1";
        let mut held_back =
            self.first_look.get().is_some() && self.db.read()?.query_row(for_rule, [id], |r| r.get::<_, bool>(0))?;
        let options = AddTorrentOptions {
            paused: held_back,
            output_folder: Some(folder.to_string_lossy().into_owned()),
            overwrite: true,
            // The announce addresses the admin wants on every torrent, beside the torrent's own.
            trackers: Some(extra_trackers(&self.settings.get_text("torrents.trackers")))
                .filter(|list| !list.is_empty()),
            ..Default::default()
        };
        // A torrent file AlphaReign fetched itself, with a private site's sign-in, is used as it is.
        let file: Option<Vec<u8>> = self
            .db
            .read()?
            .query_row(
                "SELECT r.torrent FROM download d JOIN release r ON r.id = d.release_id WHERE d.id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        let torrent = match file {
            Some(bytes) => AddTorrent::from_bytes(bytes),
            None => AddTorrent::from_url(url),
        };
        let added = tokio::select! {
            added = tokio::time::timeout(wait_for_peers, session.add_torrent(torrent, Some(options))) => added,
            _ = cancel.wait_for(|stop| *stop) => return Ok(Outcome::Cancelled),
        };
        let handle: Arc<ManagedTorrent> = match added {
            Err(_) => {
                return Ok(Outcome::Failed { reason: format!("{NO_PEER}, so the torrent could not be started") });
            }
            Ok(Err(error)) => {
                return Ok(Outcome::Failed { reason: format!("the torrent could not be added: {error:#}") });
            }
            Ok(Ok(response)) => match response.into_handle() {
                Some(handle) => handle,
                None => return Ok(Outcome::Failed { reason: "the torrent could not be added".into() }),
            },
        };
        self.db
            .write()
            .execute("UPDATE download SET info_hash = ?1 WHERE id = ?2", params![handle.info_hash().as_string(), id])?;
        // The torrent's file list is known now: say how many videos of an episode's size it holds,
        // and stop it before its data is fetched when those videos are not what it was taken for.
        let videos: Option<Vec<String>> = handle
            .with_metadata(|meta| {
                meta.file_infos
                    .iter()
                    .map(|file| (file.len, file.relative_filename.to_string_lossy().into_owned()))
                    .filter(|(len, name)| *len >= 15 * 1024 * 1024 && is_video_name(name))
                    .map(|(_, name)| name)
                    .collect()
            })
            .ok();
        if let Some(videos) = videos {
            if let Some(told) = &self.files_known {
                told(id, videos.len());
            }
            if let Some(check) = &self.files_check
                && let Some(reason) = check(id, &videos)
            {
                tracing::warn!(download = id, %reason, "the torrent is stopped before its data is fetched");
                return Ok(Outcome::Failed { reason });
            }
        }

        // A season pack for a file rule: one of its episodes comes first, and the pack is judged by it.
        let (all_files, all_bytes, listed): (HashSet<usize>, u64, Vec<(usize, PathBuf, u64)>) = handle
            .with_metadata(|meta| {
                let files = meta.file_infos.iter().enumerate();
                (
                    (0..meta.file_infos.len()).collect(),
                    meta.file_infos.iter().map(|file| file.len).sum(),
                    files
                        .map(|(n, file)| (n, file.relative_filename.clone(), file.len))
                        .filter(|(_, name, len)| *len >= 15 * 1024 * 1024 && is_video_name(&name.to_string_lossy()))
                        .collect(),
                )
            })
            .unwrap_or_default();
        let videos: Videos = listed.iter().map(|(_, name, len)| (name.clone(), *len)).collect();
        let look = self.first_look.get();
        let mut to_look: Option<VecDeque<usize>> =
            look.and_then(|look| (look.choose)(id, &videos)).map(|chosen| chosen.into_iter().take(2).collect());
        // The one that is on its way; None while nothing is chosen in the downloader yet.
        let mut looking: Option<Option<usize>> = None;
        let mut doubt: Option<(String, bool)> = None;

        // Room for the torrent and the reserve the admin asked for.
        let reserve = self.settings.get_int("storage.min_free_gb").max(0) as u64 * 1024 * 1024 * 1024;
        let mut last_done = 0u64;
        let mut last_progress_at = now();
        let mut checked_space = false;
        let mut seconds = 0u64;
        let mut paused = false;
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        loop {
            tokio::select! {
                _ = tick.tick() => {}
                _ = cancel.wait_for(|stop| *stop) => return Ok(Outcome::Cancelled),
            }
            // The pause switch stops the torrent where it is; time spent paused is not time without peers.
            let pause = self.settings.get_bool("downloads.paused");
            if pause != paused {
                // One that is held back did not begin yet, and begins by itself below.
                let changed = match (held_back, pause) {
                    (true, _) => Ok(()),
                    (false, true) => session.pause(&handle).await,
                    (false, false) => session.unpause(&handle).await,
                };
                if let Err(error) = changed {
                    tracing::warn!(download = id, %error, "the torrent could not be paused or started again");
                }
                paused = pause;
            }
            if paused {
                last_progress_at = now();
                self.speeds.lock().unwrap_or_else(|p| p.into_inner()).insert(id, 0);
                continue;
            }
            let mut stats = handle.stats();
            if let Some(error) = &stats.error {
                return Ok(Outcome::Failed { reason: format!("the torrent stopped with an error: {error}") });
            }
            // Only after the files that are there were checked can some be chosen.
            if (held_back || to_look.is_some())
                && matches!(stats.state, librqbit::TorrentStatsState::Initializing { .. })
            {
                last_progress_at = now();
                continue;
            }
            // One of the last run may have been limited to its first episode, so all files are chosen where nothing is
            // to be looked at.
            if let (Some(look), Some(waiting)) = (look, &mut to_look) {
                let mut judged = false;
                if let Some(Some(place)) = looking
                    && stats.finished
                {
                    match (look.judge)(id, folder.clone(), videos.clone(), place).await {
                        Look::Fetch => {
                            waiting.clear();
                            doubt = None;
                        }
                        Look::Refuse(reason) => return Ok(Outcome::Stopped { reason, offer: false }),
                        Look::Doubt { why, offer } => {
                            // Of two reasons, one a person may set aside counts more.
                            if doubt.as_ref().is_none_or(|(_, before)| offer && !before) {
                                doubt = Some((why, offer));
                            }
                        }
                    }
                    if waiting.is_empty()
                        && let Some((reason, offer)) = doubt.take()
                    {
                        return Ok(Outcome::Stopped { reason, offer });
                    }
                    judged = true;
                }
                if looking.is_none() || judged {
                    let next = waiting.pop_front();
                    let chosen = match next {
                        Some(place) => HashSet::from([listed[place].0]),
                        None => all_files.clone(),
                    };
                    if let Err(error) = session.update_only_files(&handle, &chosen).await {
                        tracing::warn!(download = id, error = %format!("{error:#}"), "the files of a torrent could not be chosen");
                        if next.is_some() {
                            return Ok(Outcome::Failed {
                                reason: format!(
                                    "the episode to judge could not be selected before downloading: {error:#}"
                                ),
                            });
                        }
                    }
                    looking = Some(next);
                    (last_progress_at, checked_space) = (now(), false);
                    if next.is_none() {
                        to_look = None;
                    }
                    if !held_back {
                        continue;
                    }
                }
                // It is not at its end when its first episode is, and it is as large as all of it.
                (stats.finished, stats.total_bytes) = (false, all_bytes);
            }
            if held_back {
                held_back = false;
                // After a restart it may be running already.
                if matches!(stats.state, librqbit::TorrentStatsState::Paused)
                    && let Err(error) = session.unpause(&handle).await
                {
                    return Ok(Outcome::Failed { reason: format!("the torrent could not be started: {error:#}") });
                }
                last_progress_at = now();
                continue;
            }
            if !checked_space && stats.total_bytes > 0 {
                checked_space = true;
                let needed = stats.total_bytes.saturating_sub(stats.progress_bytes).saturating_add(reserve);
                if let Ok(free) = fs4::available_space(&folder)
                    && free < needed
                {
                    // The disk, not the release: the torrent waits and is tried again.
                    return Ok(Outcome::Waiting {
                        reason: format!(
                            "not enough disk space: {} GB are needed and {} GB are free",
                            needed / 1_073_741_824,
                            free / 1_073_741_824
                        ),
                    });
                }
            }
            let done = stats.progress_bytes;
            let speed = done.saturating_sub(last_done);
            if done > last_done {
                last_progress_at = now();
            }
            last_done = done;
            self.speeds.lock().unwrap_or_else(|p| p.into_inner()).insert(id, speed);
            self.live.lock().unwrap_or_else(|p| p.into_inner()).insert(id, done);
            seconds += 1;
            // Once a second only in memory; the database gets it now and then, and at the end.
            // Written every second, it held the database writer for seconds on a busy disk.
            if seconds == 1 || seconds.is_multiple_of(PROGRESS_WRITE_SECS) || stats.finished {
                self.db.write().execute(
                    "UPDATE download SET done_bytes = ?1, total_bytes = max(?2, 1) WHERE id = ?3",
                    params![done.min(i64::MAX as u64) as i64, stats.total_bytes.min(i64::MAX as u64) as i64, id],
                )?;
            }
            let _ = self.events.send(json!({"id": id, "doneBytes": done, "speed": speed}));
            if stats.finished {
                return Ok(Outcome::Ready { folder });
            }
            if now() - last_progress_at > wait_for_peers.as_secs() as i64 {
                return Ok(Outcome::Failed {
                    reason: format!(
                        "{NOTHING_ARRIVED} {} minutes; nobody seems to seed it",
                        wait_for_peers.as_secs() / 60
                    ),
                });
            }
        }
    }

    /// After the import the torrent goes on seeding. Call this when the import is done.
    pub fn start_seeding(&self, id: i64) -> Result<(), TorrentError> {
        self.db.write().execute("UPDATE download SET seeding = 1 WHERE id = ?1 AND protocol = 'torrent'", [id])?;
        Ok(())
    }

    /// Stop seeding the torrents that have given back enough or have seeded long enough,
    /// and delete their download folders. Returns how many were stopped.
    pub async fn finish_seeding(&self) -> Result<usize, TorrentError> {
        let ratio_percent = self.settings.get_int("torrents.seed_ratio_percent").max(0) as u64;
        let seed_seconds = self.settings.get_int("torrents.seed_hours").max(0) * 3600;
        // An indexer can have its own rule: a private site often asks for more than the others.
        type Row = (i64, Option<String>, i64, i64, i64, Option<i64>, Option<i64>, bool);
        let seeding: Vec<Row> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT d.id, d.info_hash, d.total_bytes, d.uploaded_bytes, coalesce(d.finished_at, d.started_at, d.created_at),
                        i.seed_ratio_percent, i.seed_hours, d.held
                 FROM download d LEFT JOIN release r ON r.id = d.release_id LEFT JOIN indexer i ON i.id = r.indexer_id
                 WHERE d.protocol = 'torrent' AND d.seeding = 1",
            )?;
            stmt.query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?))
            })?
            .collect::<rusqlite::Result<_>>()?
        };
        if seeding.is_empty() {
            return Ok(0);
        }
        // Torrents from before a restart are loaded when the downloader starts.
        let session = self.session().await?;
        let mut stopped = 0;
        for (id, hash, total, stored_uploaded, since, own_ratio, own_hours, held) in seeding {
            let ratio_percent = own_ratio.map_or(ratio_percent, |percent| percent.max(0) as u64);
            let seed_seconds = own_hours.map_or(seed_seconds, |hours| hours.max(0) * 3600);
            let handle = hash.as_deref().and_then(|h| TorrentIdOrHash::parse(h).ok()).and_then(|key| session.get(key));
            let live_uploaded = handle.as_ref().map(|h| h.stats().uploaded_bytes).unwrap_or(0);
            let delta = {
                let mut seen = self.session_uploaded.lock().unwrap_or_else(|p| p.into_inner());
                let prev = seen.insert(id, live_uploaded).unwrap_or(0);
                live_uploaded.saturating_sub(prev)
            };
            let uploaded = (stored_uploaded.max(0) as u64).saturating_add(delta).max(live_uploaded);
            if uploaded != stored_uploaded.max(0) as u64 {
                self.db.write().execute(
                    "UPDATE download SET uploaded_bytes = ?1 WHERE id = ?2",
                    params![uploaded.min(i64::MAX as u64) as i64, id],
                )?;
            }
            let given_back = total > 0 && uploaded.saturating_mul(100) >= (total as u64).saturating_mul(ratio_percent);
            let long_enough = now() - since >= seed_seconds;
            // A torrent the downloader no longer knows cannot seed: its folder is only taking space.
            if handle.is_none() || given_back || long_enough {
                // What a person may still take stays, without seeding.
                if held {
                    self.set_aside(id).await;
                } else {
                    self.remove(id).await;
                }
                self.session_uploaded.lock().unwrap_or_else(|p| p.into_inner()).remove(&id);
                self.db.write().execute("UPDATE download SET seeding = 0 WHERE id = ?1", [id])?;
                tracing::info!(download = id, uploaded, given_back, long_enough, "stopped seeding");
                stopped += 1;
            }
        }
        Ok(stopped)
    }
}

#[cfg(test)]
mod tests {
    use super::safe_name;

    #[test]
    fn tracker_lines_are_read_and_bad_ones_left_out() {
        let setting = "udp://tracker.example:1337/announce\n\n  https://t.example/announce \nnot an address\nudp://\n";
        assert_eq!(
            super::extra_trackers(setting),
            ["udp://tracker.example:1337/announce", "https://t.example/announce"]
        );
    }

    #[test]
    fn folder_names_are_safe() {
        assert_eq!(safe_name("Big.Buck.Bunny.1080p"), "Big.Buck.Bunny.1080p");
        assert_eq!(safe_name("a/b\\c: d?"), "a b c d");
        assert_eq!(safe_name("..."), "download");
    }
}
