//! SQLite storage for AlphaReign: connection handling, migrations and typed settings.

mod migrate;
pub mod settings;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use r2d2_sqlite::SqliteConnectionManager;
pub use rusqlite;
use rusqlite::Connection;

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

/// Handle to the database: one writer connection and a pool of readers.
///
/// SQLite in WAL mode allows many readers beside a single writer, so all
/// writes go through one connection behind a mutex.
#[derive(Clone)]
pub struct Db {
    writer: Arc<Mutex<Connection>>,
    readers: r2d2::Pool<SqliteConnectionManager>,
    path: Arc<PathBuf>,
}

impl Db {
    /// Open (or create) the database at `path` and bring its schema up to date.
    pub fn open(path: &Path) -> DbResult<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut writer = Connection::open(path)?;
        configure(&writer)?;
        migrate::run(&mut writer, path)?;

        // Readers open the file normally and are then made query-only. A connection
        // opened with the read-only flag cannot always take part in WAL locking.
        let manager = SqliteConnectionManager::file(path).with_init(|c| {
            c.busy_timeout(std::time::Duration::from_secs(5))?;
            c.pragma_update(None, "foreign_keys", "ON")?;
            c.pragma_update(None, "query_only", "ON")
        });
        let readers = r2d2::Pool::builder().max_size(8).build(manager)?;

        Ok(Self { writer: Arc::new(Mutex::new(writer)), readers, path: Arc::new(path.to_path_buf()) })
    }

    /// Open a fresh database in a new temporary folder. For tests.
    pub fn open_temp() -> DbResult<Self> {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("alphareign-test-{}-{nanos}-{n}", std::process::id()));
        Self::open(&dir.join("alphareign.db"))
    }

    /// The writer connection. Hold it only for the length of one statement or transaction.
    pub fn write(&self) -> MutexGuard<'_, Connection> {
        self.writer.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// A read-only connection from the pool.
    pub fn read(&self) -> DbResult<r2d2::PooledConnection<SqliteConnectionManager>> {
        Ok(self.readers.get()?)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Write a copy of the whole database to `folder`, named by the day, and keep the newest
    /// `keep` copies. Nothing is written when a copy younger than `min_age_secs` is there.
    /// Returns the new file, or `None` when none was due.
    pub fn backup(&self, folder: &Path, keep: usize, min_age_secs: u64) -> DbResult<Option<std::path::PathBuf>> {
        if keep == 0 {
            return Ok(None);
        }
        std::fs::create_dir_all(folder)?;
        let mut copies: Vec<std::path::PathBuf> = std::fs::read_dir(folder)?
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name().is_some_and(|name| {
                    let name = name.to_string_lossy();
                    name.starts_with("alphareign-") && name.ends_with(".db")
                })
            })
            .collect();
        copies.sort();
        let young = copies
            .last()
            .and_then(|newest| std::fs::metadata(newest).and_then(|m| m.modified()).ok())
            .is_some_and(|written| {
                std::time::SystemTime::now().duration_since(written).is_ok_and(|age| age.as_secs() < min_age_secs)
            });
        if young {
            return Ok(None);
        }
        // The day and the time, so that names sort by age and two copies of one day do not collide.
        let stamp: String = self.read()?.query_row("SELECT strftime('%Y-%m-%d-%H%M%S', 'now')", [], |r| r.get(0))?;
        let target = folder.join(format!("alphareign-{stamp}.db"));
        self.write().execute("VACUUM INTO ?1", [target.to_string_lossy().as_ref()])?;
        copies.push(target.clone());
        while copies.len() > keep {
            let _ = std::fs::remove_file(copies.remove(0));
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
}
