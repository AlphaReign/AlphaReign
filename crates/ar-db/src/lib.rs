//! SQLite storage for AlphaReign: connection handling, migrations and typed settings.

pub mod address;
pub mod closed;
pub mod ended;
pub mod hands_off;
mod hidden;
pub mod media;
mod migrate;
pub mod names;
pub mod settings;

use std::cell::Cell;
use std::collections::VecDeque;
use std::ops::{Deref, DerefMut};
use std::panic::Location;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use std::time::{SystemTime, UNIX_EPOCH};

use r2d2_sqlite::SqliteConnectionManager;
pub use rusqlite;
use rusqlite::Connection;

pub use hidden::{hide_folder, remove_hidden_folder};
pub use settings::{SettingDef, SettingKind, Settings};

#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("connection pool error: {0}")]
    Pool(#[from] r2d2::Error),
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
    #[error(
        "the database is at schema version {found}, but this build only knows version {known}; use a newer AlphaReign"
    )]
    TooNew { found: i64, known: i64 },
    #[error("database migration {version} left {broken} broken references and was not applied")]
    Migration { version: i64, broken: i64 },
    #[error("unknown setting `{0}`")]
    UnknownSetting(String),
    #[error("invalid value for setting `{key}`: {reason}")]
    InvalidSetting { key: String, reason: String },
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

pub type DbResult<T> = Result<T, DbError>;

/// Seconds since the Unix epoch.
pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

thread_local! {
    /// True on a thread that does background work: jobs, downloads, the feeds.
    static BACKGROUND: Cell<bool> = const { Cell::new(false) };
}

/// A number in a sentence, with a comma after the thousands, as the pages write it: "2,502".
pub fn thousands(many: i64) -> String {
    let digits = many.unsigned_abs().to_string();
    let mut text = String::from(if many < 0 { "-" } else { "" });
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

/// Mark the calling thread as one that does background work. Its reads come from a pool of
/// their own, and its writes wait for every write of a thread that answers a person.
///
/// The program calls this as each thread of its background runtime starts. A thread that is
/// not marked answers the web page, and goes first.
pub fn mark_background_thread() {
    BACKGROUND.with(|background| background.set(true));
}

/// Whether the calling thread was marked as one that does background work.
pub fn on_background_thread() -> bool {
    BACKGROUND.with(Cell::get)
}

/// Who may take the writer next. A write that answers a person goes before every write of
/// background work that is waiting, however long that one has waited.
#[derive(Default)]
struct WriteGate {
    state: Mutex<GateState>,
    changed: Condvar,
}

#[derive(Default)]
struct GateState {
    held: bool,
    /// Writes of threads that answer a person, waiting for the writer.
    front_waiting: usize,
    /// Where in the code the writer was taken that holds it now.
    holder: Option<&'static Location<'static>>,
}

/// Tables whose changes are told to whoever looks at them (`Db::take_changes`), each with the name it is told
/// by. Work in the background writes them as well as requests do, so the writer itself notes it.
const TOLD: &[(&str, &str)] = &[
    ("request", "requests"),
    ("request_item", "requests"),
    ("notice", "notices"),
    ("problem", "problems"),
    ("history", "history"),
    ("media_version", "versions"),
    ("notification", "notifications"),
    ("takeover_go", "takeover"),
    ("takeover_go_title", "takeover"),
    ("takeover_done", "takeover"),
    ("takeover_run", "takeover"),
    ("takeover_list", "takeover"),
    ("takeover_may_stay", "takeover"),
];

/// What was written, as bits of the places in [`TOLD`].
#[derive(Default)]
struct Changes {
    /// By the write that goes on now.
    now: AtomicU32,
    /// By writes that are finished, and not taken yet.
    done: AtomicU32,
}

/// A write that held the writer for long, or a write of the page that waited long for it.
/// Kept to be seen in the log and asked for by [`Db::slow_writes`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlowWrite {
    /// The writer was held this long by the code at `at`. `commit_ms`: how much of it came after its last commit began, which
    /// is the disk alone. The rest is the work itself, and what it had to read from the disk.
    Held { at: String, ms: u64, commit_ms: u64, background: bool },
    /// A write of the page at `at` waited this long, behind the code at `behind`.
    Waited { at: String, ms: u64, behind: Option<String> },
}

/// A write that holds the writer longer than this is noted.
const SLOW_HOLD: Duration = Duration::from_millis(500);
/// A write of the page that waits longer than this for the writer is noted.
const SLOW_WAIT: Duration = Duration::from_millis(200);
/// How many notes are kept.
const SLOW_KEPT: usize = 50;

impl WriteGate {
    /// Wait for the writer and take it. Returns where the code was that held it when this one
    /// had to wait.
    fn enter(&self, background: bool, at: &'static Location<'static>) -> Option<&'static Location<'static>> {
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let behind = state.holder.filter(|_| state.held);
        if background {
            while state.held || state.front_waiting > 0 {
                state = self.changed.wait(state).unwrap_or_else(|poisoned| poisoned.into_inner());
            }
        } else {
            state.front_waiting += 1;
            while state.held {
                state = self.changed.wait(state).unwrap_or_else(|poisoned| poisoned.into_inner());
            }
            state.front_waiting -= 1;
        }
        state.held = true;
        state.holder = Some(at);
        behind
    }

    fn leave(&self) {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).held = false;
        self.changed.notify_all();
    }
}

/// The writer connection, held until this is dropped.
pub struct WriteGuard<'a> {
    conn: Option<MutexGuard<'a, Connection>>,
    gate: &'a WriteGate,
    changes: &'a Changes,
    slow: &'a Mutex<VecDeque<SlowWrite>>,
    /// When the last commit of the writer began.
    committing: &'a Mutex<Option<Instant>>,
    at: &'static Location<'static>,
    since: Instant,
    background: bool,
}

impl Deref for WriteGuard<'_> {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.conn.as_deref().expect("the writer is held until the guard is dropped")
    }
}

impl DerefMut for WriteGuard<'_> {
    fn deref_mut(&mut self) -> &mut Connection {
        self.conn.as_deref_mut().expect("the writer is held until the guard is dropped")
    }
}

impl Drop for WriteGuard<'_> {
    fn drop(&mut self) {
        self.conn.take();
        let committing = self.committing.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take();
        // Only now others can read it.
        self.changes.done.fetch_or(self.changes.now.swap(0, Ordering::Relaxed), Ordering::Release);
        self.gate.leave();
        let held = self.since.elapsed();
        if held > SLOW_HOLD {
            let ms = held.as_millis() as u64;
            let commit_ms = committing.map_or(0, |began| began.elapsed().as_millis() as u64);
            tracing::warn!(ms, commit_ms, at = %self.at, background = self.background, "a write held the database writer for long");
            note(self.slow, SlowWrite::Held { at: self.at.to_string(), ms, commit_ms, background: self.background });
        }
    }
}

fn note(slow: &Mutex<VecDeque<SlowWrite>>, entry: SlowWrite) {
    let mut kept = slow.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if kept.len() >= SLOW_KEPT {
        kept.pop_front();
    }
    kept.push_back(entry);
}

/// Handle to the database: one writer connection and two pools of readers.
///
/// SQLite in WAL mode allows many readers beside a single writer, so all
/// writes go through one connection behind a lock.
///
/// Work that answers a person and background work do not wait for each other's readers: each
/// has a pool of its own. The one writer is shared, and a write that answers a person is let
/// in before the background writes that wait. See [`mark_background_thread`].
#[derive(Clone)]
pub struct Db {
    writer: Arc<Mutex<Connection>>,
    gate: Arc<WriteGate>,
    changes: Arc<Changes>,
    /// Writes that held the writer for long, and page writes that waited long for it.
    slow: Arc<Mutex<VecDeque<SlowWrite>>>,
    committing: Arc<Mutex<Option<Instant>>>,
    readers: r2d2::Pool<SqliteConnectionManager>,
    background_readers: r2d2::Pool<SqliteConnectionManager>,
    path: Arc<PathBuf>,
    /// Last, so that every connection is closed before the folder goes.
    _temporary: Option<Arc<TempFolder>>,
}

/// A folder of a test, removed when its last user is done.
pub struct TempFolder(PathBuf);

impl TempFolder {
    pub fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("alphareign-test-{}-{nanos}-{n}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        Self(dir)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Default for TempFolder {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Db {
    /// Open (or create) the database at `path` and bring its schema up to date.
    pub fn open(path: &Path) -> DbResult<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // SQLite writes into an empty file, and gives what it keeps beside the database the same rights. Where it
        // cannot be made, SQLite says why.
        if !path.exists() {
            let _ = closed::create_file(path);
        }
        let mut writer = Connection::open(path)?;
        configure(&writer)?;
        migrate::run(&mut writer, path)?;
        closed::close_beside(path);
        // The writer never copies the log into the database itself: left to SQLite, the commit
        // that fills the log does it, with the disk syncs, while it holds the one writer. On a
        // busy disk that took seconds, and every write of the page waited. A thread of its own
        // does it instead; see `start_checkpoints`.
        writer.pragma_update(None, "wal_autocheckpoint", 0)?;

        // Readers open the file normally and are then made query-only. A connection
        // opened with the read-only flag cannot always take part in WAL locking.
        let manager = || {
            SqliteConnectionManager::file(path).with_init(|c| {
                c.busy_timeout(std::time::Duration::from_secs(5))?;
                c.pragma_update(None, "foreign_keys", "ON")?;
                c.pragma_update(None, "query_only", "ON")
            })
        };
        let readers = r2d2::Pool::builder().max_size(8).build(manager())?;
        // Opened as they are needed: a test or a short command never starts background work.
        // Sized above the 16 job workers plus downloader and streaming tasks so background
        // threads do not stall waiting on reader slots.
        let background_readers = r2d2::Pool::builder().max_size(24).min_idle(Some(0)).build(manager())?;

        let changes: Arc<Changes> = Arc::default();
        let noted = changes.clone();
        writer.update_hook(Some(move |_, _: &str, table: &str, _| {
            if let Some(n) = TOLD.iter().position(|(name, _)| *name == table) {
                noted.now.fetch_or(1 << n, Ordering::Relaxed);
            }
        }))?;

        let committing: Arc<Mutex<Option<Instant>>> = Arc::default();
        let began = committing.clone();
        writer.commit_hook(Some(move || {
            *began.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Instant::now());
            false
        }))?;

        let writer = Arc::new(Mutex::new(writer));
        start_checkpoints(path, Arc::downgrade(&writer));
        Ok(Self {
            writer,
            gate: Arc::new(WriteGate::default()),
            changes,
            slow: Arc::default(),
            committing,
            readers,
            background_readers,
            path: Arc::new(path.to_path_buf()),
            _temporary: None,
        })
    }

    /// Copy what the write-ahead log holds into the database now, without waiting for writers
    /// or readers: what cannot be copied yet is copied the next time. Returns the pages in the
    /// log and the pages copied. A thread does this by itself when enough has come together.
    pub fn checkpoint(&self) -> DbResult<(i64, i64)> {
        let conn = Connection::open(self.path.as_ref())?;
        conn.busy_timeout(Duration::from_secs(5))?;
        Ok(checkpoint(&conn)?)
    }

    /// Copy the write-ahead log into the database and truncate the `-wal` file back to zero bytes.
    /// Used on clean shutdown so an inflated `-wal` file does not stay on disk.
    pub fn checkpoint_truncate(&self) -> DbResult<(i64, i64)> {
        let conn = Connection::open(self.path.as_ref())?;
        conn.busy_timeout(Duration::from_secs(5))?;
        Ok(conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| Ok((r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)))?)
    }

    /// Open a fresh database in a new temporary folder, which goes with it. For tests.
    pub fn open_temp() -> DbResult<Self> {
        let dir = TempFolder::new();
        let mut db = Self::open(&dir.path().join("alphareign.db"))?;
        db._temporary = Some(Arc::new(dir));
        Ok(db)
    }

    /// The writer connection. Hold it only for the length of one statement or transaction.
    ///
    /// On a background thread this waits for every write that answers a person.
    ///
    /// A write that holds the writer for long, and a write of the page that waits long for it,
    /// are noted in the log with where in the code they are; see [`Self::slow_writes`].
    #[track_caller]
    pub fn write(&self) -> WriteGuard<'_> {
        let at = Location::caller();
        let background = on_background_thread();
        let asked = Instant::now();
        let behind = self.gate.enter(background, at);
        let waited = asked.elapsed();
        if !background && waited > SLOW_WAIT {
            let ms = waited.as_millis() as u64;
            let behind = behind.map(|place| place.to_string());
            tracing::warn!(ms, at = %at, behind = behind.as_deref().unwrap_or("unknown"), "a write of the page waited for the database writer");
            note(&self.slow, SlowWrite::Waited { at: at.to_string(), ms, behind });
        }
        // The gate lets one in at a time, so this lock is free.
        let conn = self.writer.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        WriteGuard {
            conn: Some(conn),
            gate: &self.gate,
            changes: &self.changes,
            slow: &self.slow,
            committing: &self.committing,
            at,
            since: Instant::now(),
            background,
        }
    }

    /// What was written since this was asked last: `requests`, `notices`, `problems`, `history`, `versions` or
    /// `notifications`, each once.
    pub fn take_changes(&self) -> Vec<&'static str> {
        let bits = self.changes.done.swap(0, Ordering::Acquire);
        let mut names: Vec<&str> =
            TOLD.iter().enumerate().filter(|(n, _)| bits & (1 << n) != 0).map(|(_, (_, name))| *name).collect();
        names.dedup();
        names
    }

    /// One transaction that is on the disk itself when this returns. Others are, in WAL mode, only a little later: a
    /// power cut may forget them. For what must be known before a file is touched.
    #[track_caller]
    pub fn write_through<T>(
        &self,
        work: impl FnOnce(&rusqlite::Transaction<'_>) -> rusqlite::Result<T>,
    ) -> DbResult<T> {
        let mut conn = self.write();
        conn.pragma_update(None, "synchronous", "FULL")?;
        let result = (|| {
            let tx = conn.transaction()?;
            let value = work(&tx)?;
            tx.commit()?;
            Ok(value)
        })();
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        result
    }

    /// The last writes that held the writer for long, and page writes that waited long for it.
    pub fn slow_writes(&self) -> Vec<SlowWrite> {
        self.slow.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).iter().cloned().collect()
    }

    /// A read-only connection: from the pool of background work on a background thread, else
    /// from the pool of the work that answers a person.
    pub fn read(&self) -> DbResult<r2d2::PooledConnection<SqliteConnectionManager>> {
        if on_background_thread() { Ok(self.background_readers.get()?) } else { Ok(self.readers.get()?) }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Copy the whole database as it is now into a new file. Nobody else can read it: the database holds passwords.
    pub fn copy_closed(&self, target: &Path) -> DbResult<()> {
        // In WAL mode VACUUM INTO only needs a consistent read snapshot: running it on its own
        // connection avoids holding the single global WriteGate across multi-second disk syncs.
        let reader = Connection::open(self.path.as_ref())?;
        reader.busy_timeout(Duration::from_secs(10))?;
        vacuum_closed(&reader, target)
    }

    /// Write a copy of the whole database to `folder`, named by the day, and keep the newest
    /// `keep` copies. Nothing is written when a copy younger than `min_age_secs` is there.
    /// Returns the new file, or `None` when none was due.
    pub fn backup(&self, folder: &Path, keep: usize, min_age_secs: u64) -> DbResult<Option<std::path::PathBuf>> {
        if keep == 0 {
            return Ok(None);
        }
        closed::create_folder(folder)?;
        // Only those of its own: a copy that a person made stays, and says nothing about when the next one is due.
        let mut copies: Vec<((String, u32), std::path::PathBuf)> = std::fs::read_dir(folder)?
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
            .filter_map(|entry| Some((backup_made(entry.file_name().to_str()?)?, entry.path())))
            .collect();
        copies.sort();
        let young = copies
            .last()
            .and_then(|(_, newest)| std::fs::metadata(newest).and_then(|m| m.modified()).ok())
            .is_some_and(|written| {
                std::time::SystemTime::now().duration_since(written).is_ok_and(|age| age.as_secs() < min_age_secs)
            });
        if young {
            return Ok(None);
        }
        // The day and the time, so that names sort by age and two copies of one day do not collide.
        let stamp: String = self.read()?.query_row("SELECT strftime('%Y-%m-%d-%H%M%S', 'now')", [], |r| r.get(0))?;
        let mut target = folder.join(format!("alphareign-{stamp}.db"));
        let mut suffix = 2u32;
        while target.exists() {
            target = folder.join(format!("alphareign-{stamp}-{suffix}.db"));
            suffix += 1;
        }
        self.copy_closed(&target)?;
        // The new one is not in the list, and stays whatever the clock says.
        for (_, old) in copies.iter().take((copies.len() + 1).saturating_sub(keep)) {
            let _ = std::fs::remove_file(old);
        }
        Ok(Some(target))
    }

    /// Size of the database file in bytes.
    pub fn size_bytes(&self) -> u64 {
        std::fs::metadata(self.path.as_ref()).map(|m| m.len()).unwrap_or(0)
    }

    pub fn schema_version(&self) -> DbResult<i64> {
        Ok(self.read()?.query_row("PRAGMA user_version", [], |r| r.get(0))?)
    }
}

/// When a backup was made, by its name, and which of that second it is. None: [`Db::backup`] gives no such name, so it is
/// somebody else's file.
fn backup_made(name: &str) -> Option<(String, u32)> {
    let rest = name.strip_prefix("alphareign-")?.strip_suffix(".db")?;
    let (stamp, number) = rest.split_at_checked("2026-12-31-010203".len())?;
    let is_stamp = stamp.bytes().enumerate().all(|(at, c)| match at {
        4 | 7 | 10 => c == b'-',
        _ => c.is_ascii_digit(),
    });
    let number = match number.strip_prefix('-') {
        None if number.is_empty() => 1,
        Some(digits) if digits.starts_with(|c: char| ('1'..='9').contains(&c)) => {
            digits.parse().ok().filter(|number| *number >= 2)?
        }
        _ => return None,
    };
    is_stamp.then(|| (stamp.to_string(), number))
}

/// How often it is looked whether the write-ahead log should be copied into the database.
const CHECKPOINT_LOOK: Duration = Duration::from_secs(10);
/// It is copied when it holds so many pages (32 MB), or after this time.
///
/// Not more often: when all of it was copied, the next write begins the log anew, and SQLite then waits for
/// the disk inside that write, to be safe when the power fails. On a disk that is busy with a download this took
/// seconds, in a write of one row that held the writer. Copied every ten seconds, it met one write in each ten seconds.
/// Copied at 4 MB, it met a write of the night again and again, which stores many thousands of releases beside downloads
/// at full speed: 8.5 s for 25 of them. It cannot be taken out of the write, only be made seldom.
const CHECKPOINT_PAGES: i64 = 8_000;
/// A log that has grown past this is cut back to nothing once all of it is copied.
const LARGE_LOG: i64 = 2 * CHECKPOINT_PAGES;
const CHECKPOINT_AFTER: Duration = Duration::from_secs(15 * 60);

/// A passive checkpoint: it takes no write lock, so writes go on meanwhile.
fn checkpoint(conn: &Connection) -> rusqlite::Result<(i64, i64)> {
    conn.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |r| Ok((r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)))
}

/// Whether the log should be copied in now. `last`: when it was the last time.
fn checkpoint_due(conn: &Connection, last: Instant) -> rusqlite::Result<bool> {
    // This only counts.
    let waiting = |r: &rusqlite::Row| Ok(r.get::<_, i64>(1)? - r.get::<_, i64>(2)?);
    let pages: i64 = conn.query_row("PRAGMA wal_checkpoint(NOOP)", [], waiting)?;
    Ok(pages >= CHECKPOINT_PAGES || (pages > 0 && last.elapsed() >= CHECKPOINT_AFTER))
}

/// Copy the log into the database now and then, on a thread and a connection of its own,
/// for as long as the database is open (`alive` is the writer).
fn start_checkpoints(path: &Path, alive: std::sync::Weak<Mutex<Connection>>) {
    let path = path.to_path_buf();
    let _ = std::thread::Builder::new().name("ar-checkpoint".into()).spawn(move || {
        let Ok(conn) = Connection::open(&path) else { return };
        let _ = conn.busy_timeout(Duration::from_secs(5));
        let mut last = Instant::now();
        loop {
            std::thread::sleep(CHECKPOINT_LOOK);
            if alive.upgrade().is_none() {
                return;
            }
            match checkpoint_due(&conn, last) {
                Ok(true) => last = Instant::now(),
                Ok(false) => continue,
                Err(error) => tracing::warn!(%error, "the database log could not be looked at"),
            }
            let started = Instant::now();
            match checkpoint(&conn) {
                Ok((log, copied)) => {
                    if started.elapsed() > SLOW_HOLD {
                        tracing::info!(
                            ms = started.elapsed().as_millis() as u64,
                            log,
                            copied,
                            "the database log was copied in"
                        );
                    }
                    // PASSIVE never shrinks the -wal file. Once the log has grown past that and
                    // all pages are copied in, try a fast TRUNCATE when no writer/reader blocks it.
                    if log > LARGE_LOG && copied >= log {
                        let _ = conn.busy_timeout(Duration::from_millis(50));
                        let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
                        let _ = conn.busy_timeout(Duration::from_secs(5));
                    }
                }
                Err(error) => tracing::warn!(%error, "the database log could not be copied in"),
            }
        }
    });
}

/// Write the database behind `conn` into a new file that only its owner can read, from its first byte on. SQLite
/// writes into a file that is there as long as it is empty.
fn vacuum_closed(conn: &Connection, target: &Path) -> DbResult<()> {
    closed::create_file(target)?;
    conn.execute("VACUUM INTO ?1", [target.to_string_lossy().as_ref()])?;
    Ok(())
}

fn configure(conn: &Connection) -> rusqlite::Result<()> {
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A copy holds the passwords too. So nobody else may read it, also not while it is written.
    #[cfg(unix)]
    #[test]
    fn a_copy_is_closed_to_others_from_its_first_byte() {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::atomic::{AtomicBool, Ordering};

        /// Every right the file has while `work` goes on.
        fn rights(file: &Path, work: impl FnOnce()) -> std::collections::BTreeSet<u32> {
            let over = AtomicBool::new(false);
            std::thread::scope(|scope| {
                let seen = scope.spawn(|| {
                    let mut seen = std::collections::BTreeSet::new();
                    while !over.load(Ordering::Relaxed) {
                        seen.extend(std::fs::metadata(file).map(|m| m.permissions().mode() & 0o777));
                    }
                    seen
                });
                work();
                over.store(true, Ordering::Relaxed);
                seen.join().unwrap()
            })
        }
        let closed = std::collections::BTreeSet::from([0o600]);
        let dir = TempFolder::new();
        let path = dir.path().join("alphareign.db");
        let db = Db::open(&path).unwrap();
        db.write()
            .execute_batch(
                "CREATE TABLE much (x BLOB);
                 WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 4000)
                 INSERT INTO much SELECT randomblob(4000) FROM n;",
            )
            .unwrap();
        // The database itself is open to others: that is no reason for a copy to be.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let copy = dir.path().join("copy.db");
        assert_eq!(rights(&copy, || db.copy_closed(&copy).unwrap()), closed);

        // The one before a migration, under the name it has while it is written.
        let before = migrate::latest_version();
        let partial = path.with_extension(format!("v{before}.bak.part"));
        let kept = std::cell::RefCell::new(PathBuf::new());
        let seen = rights(&partial, || {
            *kept.borrow_mut() = migrate::keep_copy(&Connection::open(&path).unwrap(), &path, before).unwrap();
        });
        assert_eq!(seen, closed);
        assert_eq!(std::fs::metadata(&*kept.borrow()).unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn a_write_that_answers_a_person_goes_before_background_writes() {
        use std::sync::mpsc;
        use std::time::Duration;

        let db = Db::open_temp().unwrap();
        db.write().execute("CREATE TABLE turn (who TEXT)", []).unwrap();
        let order = Arc::new(Mutex::new(Vec::new()));
        let held = db.write();
        // Three background writes queue up behind the held writer, then one from the front.
        let (ready, started) = mpsc::channel();
        let mut threads = Vec::new();
        for who in ["back-1", "back-2", "back-3", "front"] {
            let (db, order, ready) = (db.clone(), order.clone(), ready.clone());
            threads.push(std::thread::spawn(move || {
                if who != "front" {
                    mark_background_thread();
                }
                ready.send(()).unwrap();
                let conn = db.write();
                order.lock().unwrap().push(who);
                conn.execute("INSERT INTO turn (who) VALUES (?1)", [who]).unwrap();
            }));
            started.recv().unwrap();
            // Long enough for the thread to reach the gate.
            std::thread::sleep(Duration::from_millis(60));
        }
        assert!(order.lock().unwrap().is_empty(), "nobody writes while the writer is held");
        drop(held);
        for thread in threads {
            thread.join().unwrap();
        }
        assert_eq!(order.lock().unwrap()[0], "front");
        let rows: i64 = db.read().unwrap().query_row("SELECT count(*) FROM turn", [], |r| r.get(0)).unwrap();
        assert_eq!(rows, 4);
    }

    #[test]
    fn numbers_in_sentences_have_commas() {
        let cases =
            [(0, "0"), (999, "999"), (1000, "1,000"), (2502, "2,502"), (1_234_567, "1,234,567"), (-1000, "-1,000")];
        for (many, text) in cases {
            assert_eq!(thousands(many), text);
        }
    }

    #[test]
    fn what_was_written_is_told_once_and_only_when_it_can_be_read() {
        let db = Db::open_temp().unwrap();
        db.take_changes();
        let conn = db.write();
        let write = "INSERT INTO history (at, kind, message) VALUES (1, 'added', 'A made-up film')";
        conn.execute(write, []).unwrap();
        conn.execute(write, []).unwrap();
        assert!(db.take_changes().is_empty(), "the write still goes on");
        drop(conn);
        assert_eq!(db.take_changes(), ["history"]);
        assert!(db.take_changes().is_empty());
        db.write().execute("UPDATE history SET message = 'Another'", []).unwrap();
        assert_eq!(db.take_changes(), ["history"]);
        db.write().execute("DELETE FROM history", []).unwrap();
        assert_eq!(db.take_changes(), ["history"]);
        // An import and a list of the takeover, by whoever they were begun and ended.
        db.write().execute("INSERT INTO takeover_list (state, created_at) VALUES ('making', 1)", []).unwrap();
        assert_eq!(db.take_changes(), ["takeover"]);
        db.write()
            .execute("INSERT INTO takeover_run (state, sources, created_at) VALUES ('importing', '{}', 1)", [])
            .unwrap();
        assert_eq!(db.take_changes(), ["takeover"]);
        db.write().execute("UPDATE takeover_run SET state = 'done'", []).unwrap();
        assert_eq!(db.take_changes(), ["takeover"]);
        // A table nobody looks at.
        db.write().execute("CREATE TABLE elsewhere (n INTEGER)", []).unwrap();
        db.write().execute("INSERT INTO elsewhere VALUES (1)", []).unwrap();
        assert!(db.take_changes().is_empty());
    }

    #[test]
    fn releases_blocked_for_faults_not_their_own_are_let_go_and_real_failures_stay() {
        let db = Db::open_temp().unwrap();
        let conn = db.write();
        conn.execute_batch(
            "INSERT INTO title (id, kind, name, sort_name, added_at) VALUES (1, 'series', 'Made Up Show', 'made up show', 1);
             INSERT INTO item (id, title_id, kind, state, state_changed_at) VALUES (1, 1, 'episode', 'wanted', 1);",
        )
        .unwrap();
        let cases = [
            ("g-wanted", "torrent", "The item is no longer wanted.", false),
            ("g-peer", "torrent", "no peer answered, so the torrent could not be started", false),
            ("g-nothing", "torrent", "nothing arrived for 30 minutes; nobody seems to seed it", false),
            ("g-dht", "torrent", "the torrent downloader could not start: error creating dir \"/.cache\"", false),
            ("g-cancel", "usenet", "cancelled by an admin", false),
            ("g-disk", "usenet", "not enough disk space: 9 GB are needed and 2 GB are free", false),
            ("g-noserver", "usenet", "no Usenet server is set up", false),
            ("g-incomplete", "usenet", "the release is incomplete: 40 of 900 articles are missing", true),
            ("g-unpack", "usenet", "Missing volume: x.part02.rar", true),
            ("g-hand", "torrent", "Removed by hand", true),
        ];
        for (guid, protocol, reason, _) in cases {
            conn.execute(
                "INSERT INTO release (item_id, protocol, title, guid, download_url, found_at, rejected_reason)
                 VALUES (1, ?1, ?2, ?2, 'x', 1, 'It failed to download: ' || ?3)",
                rusqlite::params![protocol, guid, reason],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO blocklist (item_id, guid, release_title, reason, at, protocol) VALUES (1, ?1, ?1, ?2, 1, ?3)",
                rusqlite::params![guid, reason, protocol],
            )
            .unwrap();
        }
        // A release blocked once for a fault not its own and once for a real one stays blocked.
        conn.execute(
            "INSERT INTO blocklist (item_id, guid, release_title, reason, at) VALUES (1, 'g-peer', 'g-peer', 'the release is incomplete: gone', 2)",
            [],
        )
        .unwrap();
        conn.execute_batch(include_str!("../migrations/0044_blocklist_cleanup.sql")).unwrap();

        let blocked = |guid: &str| -> i64 {
            conn.query_row("SELECT count(*) FROM blocklist WHERE guid = ?1", [guid], |r| r.get(0)).unwrap()
        };
        let rejected = |guid: &str| -> bool {
            conn.query_row("SELECT rejected_reason IS NOT NULL FROM release WHERE guid = ?1", [guid], |r| r.get(0))
                .unwrap()
        };
        for (guid, _, _, stays) in cases {
            if guid == "g-peer" {
                continue;
            }
            assert_eq!(blocked(guid) > 0, stays, "{guid}");
            assert_eq!(rejected(guid), stays, "{guid}");
        }
        assert_eq!(blocked("g-peer"), 1, "only the real failure is left");
        assert!(rejected("g-peer"));
    }

    #[test]
    fn releases_blocked_for_volume_ten_or_for_being_no_longer_wanted_are_let_go() {
        let db = Db::open_temp().unwrap();
        let conn = db.write();
        conn.execute_batch(
            "INSERT INTO title (id, kind, name, sort_name, added_at) VALUES (1, 'movie', 'Made Up Film', 'made up film', 1);
             INSERT INTO item (id, title_id, kind, state, state_changed_at) VALUES (1, 1, 'movie', 'wanted', 1);",
        )
        .unwrap();
        let cases = [
            (
                "g-ten",
                "Made.Up.Film-GRP.part01.rar could not be unpacked: ERRORS: / Missing volume : Made.Up.Film-GRP.part10.rar / ERROR: Data Error : film.mkv",
                false,
            ),
            ("g-wanted", "the item is no longer wanted", false),
            (
                "g-two",
                "Made.Up.Film-GRP.part01.rar could not be unpacked: Missing volume : Made.Up.Film-GRP.part02.rar",
                true,
            ),
            ("g-incomplete", "the release is incomplete: 40 of 900 articles are missing", true),
        ];
        for (guid, reason, _) in cases {
            conn.execute(
                "INSERT INTO release (item_id, protocol, title, guid, download_url, found_at, rejected_reason)
                 VALUES (1, 'usenet', ?1, ?1, 'x', 1, 'It failed to download: ' || ?2)",
                rusqlite::params![guid, reason],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO blocklist (item_id, guid, release_title, reason, at, protocol) VALUES (1, ?1, ?1, ?2, 1, 'usenet')",
                rusqlite::params![guid, reason],
            )
            .unwrap();
        }
        conn.execute_batch(include_str!("../migrations/0045_blocklist_cleanup_volumes.sql")).unwrap();
        for (guid, _, stays) in cases {
            let blocked: i64 =
                conn.query_row("SELECT count(*) FROM blocklist WHERE guid = ?1", [guid], |r| r.get(0)).unwrap();
            let rejected: bool = conn
                .query_row("SELECT rejected_reason IS NOT NULL FROM release WHERE guid = ?1", [guid], |r| r.get(0))
                .unwrap();
            assert_eq!((blocked > 0, rejected), (stays, stays), "{guid}");
        }
    }

    #[test]
    fn releases_blocked_for_good_for_a_fault_of_the_moment_are_let_go() {
        let db = Db::open_temp().unwrap();
        let conn = db.write();
        conn.execute_batch(
            "INSERT INTO title (id, kind, name, sort_name, added_at) VALUES (1, 'movie', 'Made Up Film', 'made up film', 1);
             INSERT INTO item (id, title_id, kind, state, state_changed_at) VALUES (1, 1, 'movie', 'wanted', 1);",
        )
        .unwrap();
        // (guid, reason, until, stays)
        let cases = [
            ("g-nzb", "the NZB file could not be fetched: error sending request", None, false),
            ("g-link", "the download link could not be found: the site answered 503", None, false),
            ("g-added", "the torrent could not be added: timed out", None, false),
            ("g-bad", "the NZB file is not usable: it lists no files", None, true),
            ("g-thrice", "the NZB file could not be fetched: timed out (it failed 3 times)", None, true),
            ("g-later", "the NZB file could not be fetched: timed out", Some(9_999_999_999i64), true),
            ("g-real", "the release is incomplete: 40 of 900 articles are missing", None, true),
        ];
        for (guid, reason, until, _) in cases {
            conn.execute(
                "INSERT INTO release (item_id, protocol, title, guid, download_url, found_at, rejected_reason)
                 VALUES (1, 'usenet', ?1, ?1, 'x', 1, 'It failed to download: ' || ?2)",
                rusqlite::params![guid, reason],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO blocklist (item_id, guid, release_title, reason, at, until, protocol) VALUES (1, ?1, ?1, ?2, 1, ?3, 'usenet')",
                rusqlite::params![guid, reason, until],
            )
            .unwrap();
        }
        conn.execute_batch(include_str!("../migrations/0046_blocklist_cleanup_moments.sql")).unwrap();
        for (guid, _, _, stays) in cases {
            let blocked: i64 =
                conn.query_row("SELECT count(*) FROM blocklist WHERE guid = ?1", [guid], |r| r.get(0)).unwrap();
            let rejected: bool = conn
                .query_row("SELECT rejected_reason IS NOT NULL FROM release WHERE guid = ?1", [guid], |r| r.get(0))
                .unwrap();
            assert_eq!((blocked > 0, rejected), (stays, stays), "{guid}");
        }
    }

    #[test]
    fn a_single_episode_blocked_as_a_misread_season_pack_is_let_go() {
        let db = Db::open_temp().unwrap();
        let conn = db.write();
        conn.execute_batch(
            "INSERT INTO title (id, kind, name, sort_name, added_at) VALUES (1, 'series', 'Made Up Show', 'made up show', 1);
             INSERT INTO item (id, title_id, kind, state, state_changed_at) VALUES (1, 1, 'episode', 'wanted', 1);",
        )
        .unwrap();
        for (guid, reason) in [
            ("g-misread", "The release holds no file for season 1 episode 5."),
            ("g-real", "The download has no video file."),
        ] {
            conn.execute(
                "INSERT INTO release (item_id, protocol, title, guid, download_url, found_at, rejected_reason)
                 VALUES (1, 'torrent', ?1, ?1, 'x', 1, 'It failed to download: ' || ?2)",
                rusqlite::params![guid, reason],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO blocklist (item_id, guid, release_title, reason, at, protocol) VALUES (1, ?1, ?1, ?2, 1, 'torrent')",
                rusqlite::params![guid, reason],
            )
            .unwrap();
        }
        conn.execute_batch(include_str!("../migrations/0048_blocklist_cleanup_misread_packs.sql")).unwrap();
        let blocked = |guid: &str| -> i64 {
            conn.query_row("SELECT count(*) FROM blocklist WHERE guid = ?1", [guid], |r| r.get(0)).unwrap()
        };
        assert_eq!((blocked("g-misread"), blocked("g-real")), (0, 1));
        let rejected: Option<String> =
            conn.query_row("SELECT rejected_reason FROM release WHERE guid = 'g-misread'", [], |r| r.get(0)).unwrap();
        assert_eq!(rejected, None);
    }

    #[test]
    fn a_season_pack_blocked_for_missing_one_episode_is_let_go() {
        let db = Db::open_temp().unwrap();
        let conn = db.write();
        conn.execute_batch(
            "INSERT INTO title (id, kind, name, sort_name, added_at) VALUES (1, 'series', 'Made Up Show', 'made up show', 1);
             INSERT INTO item (id, title_id, kind, state, state_changed_at) VALUES (1, 1, 'episode', 'wanted', 1);",
        )
        .unwrap();
        for (guid, reason) in [
            ("g-pack", "The release holds no file for season 4 episode 13."),
            ("g-real", "the release is incomplete: 40 of 900 articles are missing"),
        ] {
            conn.execute(
                "INSERT INTO release (item_id, protocol, title, guid, download_url, found_at, rejected_reason)
                 VALUES (1, 'usenet', ?1, ?1, 'x', 1, 'It failed to download: ' || ?2)",
                rusqlite::params![guid, reason],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO blocklist (item_id, guid, release_title, reason, at, protocol) VALUES (1, ?1, ?1, ?2, 1, 'usenet')",
                rusqlite::params![guid, reason],
            )
            .unwrap();
        }
        conn.execute_batch(
            include_str!("../migrations/0051_packs_refused.sql")
                .split("CREATE TEMP TABLE")
                .nth(1)
                .map(|rest| format!("CREATE TEMP TABLE{rest}"))
                .unwrap()
                .as_str(),
        )
        .unwrap();
        let blocked = |guid: &str| -> i64 {
            conn.query_row("SELECT count(*) FROM blocklist WHERE guid = ?1", [guid], |r| r.get(0)).unwrap()
        };
        assert_eq!((blocked("g-pack"), blocked("g-real")), (0, 1));
    }

    #[test]
    fn what_was_refused_for_files_that_were_not_seen_is_let_go_and_what_a_person_blocked_stays() {
        const NO_FILE: &str = "The release holds no file for season 1 episode 1.";
        const PACK: &str = "The season pack holds no file for it.";
        let db = Db::open_temp().unwrap();
        let conn = db.write();
        conn.execute_batch(
            "INSERT INTO title (id, kind, name, sort_name, added_at) VALUES (1, 'series', 'Made Up Show', 'made up show', 1);
             INSERT INTO item (id, title_id, kind, state, state_changed_at, packs_refused_at)
               VALUES (1, 1, 'episode', 'on_disk', 1, 5), (2, 1, 'episode', 'on_disk', 1, NULL);",
        )
        .unwrap();
        let release = |item: i64, guid: &str, rejected: Option<&str>| {
            conn.execute(
                "INSERT INTO release (item_id, protocol, title, guid, download_url, found_at, rejected_reason, grabbed_at)
                 VALUES (?1, 'usenet', ?2, ?2, 'x', 1, ?3, 1)",
                rusqlite::params![item, guid, rejected],
            )
            .unwrap();
            conn.last_insert_rowid()
        };
        let block = |item: i64, guid: &str, reason: &str, rule: Option<&str>| {
            conn.execute(
                "INSERT INTO blocklist (item_id, guid, release_title, reason, at, protocol, rule_key) VALUES (?1, ?2, ?2, ?3, 1, 'usenet', ?4)",
                rusqlite::params![item, guid, reason, rule],
            )
            .unwrap();
        };
        let download = |item: i64, release: i64, error: &str| {
            conn.execute(
                "INSERT INTO download (item_id, release_id, protocol, name, state, error, created_at, wish) VALUES (?1, ?2, 'usenet', 'x', 'failed', ?3, 1, 'dub')",
                rusqlite::params![item, release, error],
            )
            .unwrap();
            conn.last_insert_rowid()
        };
        // Refused only because its files were not seen: once, by a rule, by its mark, and as a pack for two episodes.
        release(1, "blocked", Some(&format!("It failed to download: {NO_FILE}")));
        block(1, "blocked", NO_FILE, None);
        release(1, "ruled", Some(&format!("A rule does not want it: {PACK}")));
        block(1, "ruled", PACK, Some("ruled"));
        release(1, "marked", Some("A season pack did not hold this episode before; it is searched for on its own"));
        let pack = release(1, "pack", None);
        release(2, "pack", None);
        let failed = download(1, pack, NO_FILE);
        conn.execute("INSERT INTO pack_item (download_id, item_id) VALUES (?1, 1), (?1, 2)", [failed]).unwrap();
        // These stay: a person took it off, another reason, and a pack that came.
        release(1, "by-hand", Some(&format!("It failed to download: {NO_FILE}")));
        block(1, "by-hand", "Removed by hand", None);
        release(1, "broken", Some("It failed to download: The archive is broken."));
        block(1, "broken", "The archive is broken.", None);
        let other = release(2, "other", None);
        download(2, other, "The archive is broken.");

        let clean = include_str!("../migrations/0081_night_places.sql");
        conn.execute_batch(&clean[clean.find("CREATE TEMP TABLE").unwrap()..]).unwrap();
        let text = |sql: &str| -> String { conn.query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(text("SELECT group_concat(guid) FROM (SELECT guid FROM blocklist ORDER BY id)"), "by-hand,broken");
        assert_eq!(
            text(
                "SELECT group_concat(guid) FROM (SELECT guid FROM release WHERE rejected_reason IS NULL AND grabbed_at IS NULL ORDER BY id)"
            ),
            "blocked,ruled,marked,pack,pack"
        );
        assert_eq!(
            text(
                "SELECT group_concat(guid) FROM (SELECT guid FROM release WHERE rejected_reason IS NOT NULL ORDER BY id)"
            ),
            "by-hand,broken"
        );
        // It is no try any more, and packs are looked for again.
        assert_eq!(
            text("SELECT count(*) || ' ' || (SELECT count(*) FROM pack_item) FROM download WHERE wish IS NOT NULL"),
            "1 0"
        );
        assert_eq!(text("SELECT count(packs_refused_at) || '' FROM item"), "0");
    }

    #[test]
    fn a_write_never_copies_the_log_in_itself_and_a_checkpoint_does() {
        let db = Db::open_temp().unwrap();
        let auto: i64 = db.write().query_row("PRAGMA wal_autocheckpoint", [], |r| r.get(0)).unwrap();
        assert_eq!(auto, 0, "the writer leaves the log to the checkpoint thread");
        db.write().execute_batch("CREATE TABLE t (x BLOB)").unwrap();
        // Far more than the 1,000 pages after which SQLite would copy the log in during a commit.
        for _ in 0..300 {
            db.write().execute("INSERT INTO t (x) VALUES (zeroblob(20000))", []).unwrap();
        }
        let wal = db.path().with_extension("db-wal");
        assert!(std::fs::metadata(&wal).unwrap().len() > 4_000_000, "the log grew: no commit copied it in");
        let (log, copied) = db.checkpoint().unwrap();
        assert!(log > 1000 && copied == log, "{log} pages in the log, {copied} copied");
    }

    /// How often the log was begun anew: each time one write waits for the disk.
    fn begun_anew(db: &Db) -> u32 {
        let wal = std::fs::read(db.path().with_extension("db-wal")).unwrap();
        u32::from_be_bytes(wal[12..16].try_into().unwrap())
    }

    #[test]
    fn small_writes_do_not_begin_the_log_anew_again_and_again() {
        let db = Db::open_temp().unwrap();
        db.write().execute_batch("CREATE TABLE t (x INTEGER); INSERT INTO t VALUES (0)").unwrap();
        db.checkpoint().unwrap();
        db.write().execute("UPDATE t SET x = 1", []).unwrap();
        let look = Connection::open(db.path()).unwrap();
        let (before, last) = (begun_anew(&db), Instant::now());
        // What a download writes in some minutes, with a look after each write.
        for n in 0..60 {
            db.write().execute("UPDATE t SET x = ?1", [n]).unwrap();
            if checkpoint_due(&look, last).unwrap() {
                db.checkpoint().unwrap();
            }
        }
        assert_eq!(begun_anew(&db), before);
        // Copied after every write, as it was, each write begins it anew.
        for n in 0..5 {
            db.checkpoint().unwrap();
            db.write().execute("UPDATE t SET x = ?1", [n]).unwrap();
        }
        assert_eq!(begun_anew(&db), before + 5);

        // It is copied when much has come together, or after a time, and not when nothing waits.
        db.write().execute_batch("CREATE TABLE b (x BLOB); INSERT INTO b VALUES (zeroblob(40000000))").unwrap();
        assert!(checkpoint_due(&look, last).unwrap());
        db.checkpoint().unwrap();
        let long_ago = Instant::now() - CHECKPOINT_AFTER;
        assert!(!checkpoint_due(&look, long_ago).unwrap());
        db.write().execute("UPDATE t SET x = 9", []).unwrap();
        assert!(!checkpoint_due(&look, last).unwrap() && checkpoint_due(&look, long_ago).unwrap());
    }

    #[test]
    fn a_night_of_writes_begins_the_log_anew_only_now_and_then() {
        let db = Db::open_temp().unwrap();
        db.write().execute_batch("CREATE TABLE t (x BLOB)").unwrap();
        let look = Connection::open(db.path()).unwrap();
        let (before, last) = (begun_anew(&db), Instant::now());
        // 48 MB, twenty pages at a time, with a look after each.
        for _ in 0..600 {
            db.write().execute("INSERT INTO t (x) VALUES (zeroblob(80000))", []).unwrap();
            if checkpoint_due(&look, last).unwrap() {
                db.checkpoint().unwrap();
            }
        }
        assert_eq!(begun_anew(&db), before + 1, "each time one write waits for the disk");
    }

    #[test]
    fn a_long_hold_says_how_much_of_it_was_the_commit() {
        let db = Db::open_temp().unwrap();
        {
            let mut conn = db.write();
            let tx = conn.transaction().unwrap();
            tx.execute_batch("CREATE TABLE t (x INTEGER)").unwrap();
            std::thread::sleep(Duration::from_millis(600));
            tx.commit().unwrap();
        }
        {
            // After the commit began: what takes long here stands for the disk.
            let conn = db.write();
            conn.execute("INSERT INTO t VALUES (1)", []).unwrap();
            std::thread::sleep(Duration::from_millis(600));
        }
        let of_commit: Vec<bool> = db
            .slow_writes()
            .iter()
            .filter_map(|n| match n {
                SlowWrite::Held { ms, commit_ms, .. } => Some(commit_ms * 2 > *ms),
                _ => None,
            })
            .collect();
        assert_eq!(of_commit, [false, true], "{:?}", db.slow_writes());
    }

    #[test]
    fn a_long_hold_and_a_page_write_that_waited_are_noted_with_where_they_are() {
        let db = Db::open_temp().unwrap();
        let (held, release) = std::sync::mpsc::channel::<()>();
        let background = std::thread::spawn({
            let db = db.clone();
            move || {
                mark_background_thread();
                let conn = db.write();
                held.send(()).unwrap();
                std::thread::sleep(Duration::from_millis(600));
                drop(conn);
            }
        });
        release.recv().unwrap();
        // The page asks while background work holds the writer.
        db.write().execute_batch("CREATE TABLE t (x INTEGER)").unwrap();
        background.join().unwrap();
        let notes = db.slow_writes();
        let here = file!();
        assert!(
            notes.iter().any(|n| matches!(n, SlowWrite::Waited { at, ms, behind: Some(behind) }
                if at.starts_with(here) && *ms >= 300 && behind.starts_with(here))),
            "{notes:?}"
        );
        assert!(
            notes.iter().any(
                |n| matches!(n, SlowWrite::Held { at, ms, background: true, .. } if at.starts_with(here) && *ms >= 500)
            ),
            "{notes:?}"
        );
        // A short write is not noted.
        let before = db.slow_writes().len();
        db.write().execute("INSERT INTO t (x) VALUES (1)", []).unwrap();
        assert_eq!(db.slow_writes().len(), before);
    }

    #[test]
    fn background_reads_do_not_use_up_the_readers_of_the_page() {
        let db = Db::open_temp().unwrap();
        // A background thread holds every reader it can get.
        let (hold, release) = std::sync::mpsc::channel::<()>();
        let (taken, all_taken) = std::sync::mpsc::channel();
        let background = std::thread::spawn({
            let db = db.clone();
            move || {
                mark_background_thread();
                let held: Vec<_> = (0..8).map(|_| db.read().unwrap()).collect();
                taken.send(held.len()).unwrap();
                let _ = release.recv();
            }
        });
        assert_eq!(all_taken.recv().unwrap(), 8);
        // The page still reads at once.
        let version: i64 = db.read().unwrap().query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert!(version > 0);
        drop(hold);
        background.join().unwrap();
    }

    #[test]
    fn a_backup_is_written_when_due_and_old_ones_go() {
        let db = Db::open_temp().unwrap();
        let folder = db.path().parent().unwrap().join("backups");
        // Nothing with 0 to keep.
        assert_eq!(db.backup(&folder, 0, 0).unwrap(), None);
        let first = db.backup(&folder, 2, 3600).unwrap().expect("the first is always due");
        assert!(first.is_file());
        // A young copy is there: none is due.
        assert_eq!(db.backup(&folder, 2, 3600).unwrap(), None);
        // The copy opens as a database of the same version.
        let copy = rusqlite::Connection::open(&first).unwrap();
        let version: i64 = copy.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(version, migrate::latest_version());
        // Older copies than the newest two go.
        for name in ["alphareign-2020-01-01-000000.db", "alphareign-2020-01-08-000000.db"] {
            std::fs::write(folder.join(name), b"old").unwrap();
        }
        std::fs::write(folder.join("notes.txt"), b"mine").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        db.backup(&folder, 2, 0).unwrap().expect("due with no waiting time");
        let mut left: Vec<String> = std::fs::read_dir(&folder)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left.len(), 3, "{left:?}");
        assert!(
            left.contains(&"notes.txt".to_string()) && !left.iter().any(|name| name.starts_with("alphareign-2020-"))
        );
    }

    #[test]
    fn a_copy_made_by_hand_is_not_counted_and_not_removed() {
        let db = Db::open_temp().unwrap();
        let folder = db.path().parent().unwrap().join("backups");
        std::fs::create_dir(&folder).unwrap();
        // Names a person gives, before and after the dated ones in the alphabet, and nearly the server's own.
        let by_hand = [
            "alphareign-before-an-update.db",
            "before-an-update.db",
            "alphareign-2020-01-01.db",
            "alphareign-2020-01-01-000000-old.db",
            "alphareign-2020-01-01-000000-1.db",
            "alphareign-2020-01-01-000000-02.db",
            "alphareign-2020-01-01-00000x.db",
            "alphareign-2020-01-01-000000.db.bak",
            "alphareign-9999.db",
            "alphareign-zz\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}.db",
        ];
        for name in by_hand {
            std::fs::write(folder.join(name), "mine").unwrap();
        }
        std::fs::create_dir(folder.join("alphareign-2020-01-01-000000.db")).unwrap();
        // A young copy made by hand does not put the next one off.
        db.backup(&folder, 2, 3600).unwrap().expect("there is none of its own");
        assert_eq!(db.backup(&folder, 2, 3600).unwrap(), None);
        // Of the same second the higher number is the newer one.
        for number in ["", "-2", "-9", "-10"] {
            std::fs::write(folder.join(format!("alphareign-2020-01-08-000000{number}.db")), "old").unwrap();
        }
        let ours = || -> Vec<String> {
            let names = std::fs::read_dir(&folder).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap());
            let mut ours: Vec<String> = names.filter(|name| !by_hand.contains(&name.as_str())).collect();
            ours.sort();
            ours
        };
        db.backup(&folder, 4, 0).unwrap().unwrap();
        let left = ours();
        assert_eq!(left[..2], ["alphareign-2020-01-01-000000.db", "alphareign-2020-01-08-000000-10.db"], "{left:?}");
        assert_eq!(left[2], "alphareign-2020-01-08-000000-9.db");
        assert_eq!(left.len(), 5, "the folder, and four copies: {left:?}");
        db.backup(&folder, 1, 0).unwrap().unwrap();
        assert_eq!(ours().len(), 2, "{:?}", ours());
        for name in by_hand {
            assert_eq!(std::fs::read_to_string(folder.join(name)).unwrap(), "mine", "{name}");
        }
    }

    #[test]
    fn opens_and_migrates() {
        let db = Db::open_temp().unwrap();
        assert_eq!(db.schema_version().unwrap(), migrate::latest_version());
        let n: i64 = db.read().unwrap().query_row("SELECT count(*) FROM setting", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn reopening_is_a_no_op() {
        let db = Db::open_temp().unwrap();
        let path = db.path().to_path_buf();
        drop(db);
        let db = Db::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), migrate::latest_version());
    }

    #[test]
    fn alias_source_and_season_search_strict_are_present_after_migration() {
        let db = Db::open_temp().unwrap();
        let conn = db.write();
        conn.execute(
            "INSERT INTO title (id, kind, name, sort_name, added_at) VALUES (1, 'series', 'Show', 'show', 1)",
            [],
        )
        .unwrap();
        conn.execute("INSERT INTO title_alias (title_id, name) VALUES (1, 'Show Alias')", []).unwrap();
        let source: String =
            conn.query_row("SELECT source FROM title_alias WHERE title_id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(source, "tmdb");

        // STRICT rejects non-integer values in an INTEGER column.
        let bad =
            conn.execute("INSERT INTO season_search (title_id, season, searched_at) VALUES (1, 'not-a-number', 1)", []);
        assert!(bad.is_err());
    }
}
