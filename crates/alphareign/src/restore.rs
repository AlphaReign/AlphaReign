//! `alphareign --restore <file>`: a backup in place of the database. AlphaReign must not be running.
//!
//! The backup is read into a file of its own and looked at before anything else is touched, because it may be the
//! very file the last restore kept. Then only names change, and when one cannot be changed, all go back.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use ar_db::closed;
use ar_db::rusqlite::Connection;

fn beside(path: &Path, ending: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(ending);
    name.into()
}

/// Files of a restore that did not come to its end, removed when it is over, whatever came of it.
struct Leftovers(Vec<PathBuf>);

impl Leftovers {
    fn remove(&self) {
        for file in &self.0 {
            for ending in ["", "-wal", "-shm", "-journal"] {
                let _ = std::fs::remove_file(beside(file, ending));
            }
        }
    }
}

impl Drop for Leftovers {
    fn drop(&mut self) {
        self.remove();
    }
}

/// Copy a database with the newest changes, which after a stop that was not clean are still in the log beside it.
fn copy_database(from: &Path, to: &Path) -> std::io::Result<()> {
    closed::copy_file(from, to)?;
    let log = beside(from, "-wal");
    if log.exists() { closed::copy_file(&log, &beside(to, "-wal")) } else { Ok(()) }
}

/// Write the changes in the log beside it into the database, so that it is one file.
fn merge(database: &Path) -> ar_db::rusqlite::Result<bool> {
    let conn = Connection::open(database)?;
    let busy: i64 = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
    Ok(busy == 0)
}

/// Read the backup into `to`, and make sure that it is a whole database of AlphaReign.
fn read_backup(backup: &Path, to: &Path) -> Result<()> {
    use std::io::Read;
    let mut start = Vec::new();
    std::fs::File::open(backup)
        .and_then(|file| file.take(16).read_to_end(&mut start))
        .with_context(|| format!("cannot read {}", backup.display()))?;
    if start != b"SQLite format 3\0" {
        anyhow::bail!("{} is not a database of AlphaReign.", backup.display());
    }
    copy_database(backup, to).with_context(|| format!("cannot copy {}", backup.display()))?;
    let look = || -> ar_db::rusqlite::Result<(bool, bool)> {
        merge(to)?;
        let conn = Connection::open(to)?;
        let whole: String = conn.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
        let ours = conn.query_row(
            "SELECT count(*) = 2 FROM sqlite_master WHERE type = 'table' AND name IN ('user', 'setting')",
            [],
            |r| r.get(0),
        )?;
        Ok((whole == "ok", ours))
    };
    match look() {
        Ok((true, true)) => Ok(()),
        Ok((true, false)) => anyhow::bail!("{} is not a database of AlphaReign.", backup.display()),
        Ok((false, _)) => anyhow::bail!("{} is damaged. Nothing was changed.", backup.display()),
        Err(error) => anyhow::bail!("{} is damaged ({error}). Nothing was changed.", backup.display()),
    }
}

/// Give files other names, all or none. What is not there is left out.
fn rename_all(names: &[(PathBuf, PathBuf)]) -> Result<()> {
    let mut done: Vec<&(PathBuf, PathBuf)> = Vec::new();
    for pair in names.iter().filter(|(from, _)| std::fs::symlink_metadata(from).is_ok()) {
        if let Err(error) = std::fs::rename(&pair.0, &pair.1) {
            for (from, to) in done.into_iter().rev() {
                std::fs::rename(to, from)
                    .with_context(|| format!("{} must be named {} again by hand", to.display(), from.display()))?;
            }
            return Err(error).with_context(|| format!("cannot write {}. Nothing was changed", pair.1.display()));
        }
        done.push(pair);
    }
    Ok(())
}

/// The new file belongs to whom the old one did: a restore is not always run by the account AlphaReign runs as.
#[cfg(unix)]
fn same_owner(old: &Path, new: &Path) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let (old, now) = (std::fs::metadata(old)?, std::fs::metadata(new)?);
    if (old.uid(), old.gid()) == (now.uid(), now.gid()) {
        return Ok(());
    }
    let given = std::os::unix::fs::chown(new, Some(old.uid()), Some(old.gid()));
    if given.is_err() && old.uid() != now.uid() {
        anyhow::bail!(
            "the database belongs to another account. Run this as the account AlphaReign runs as. Nothing was changed."
        );
    }
    Ok(())
}

pub fn restore(data_dir: &Path, database: &Path, backup: &Path) -> Result<()> {
    let lock =
        std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(data_dir.join("alphareign.lock"))?;
    if lock.try_lock().is_err() {
        anyhow::bail!("AlphaReign is running with this data folder. Stop it first, then restore.");
    }
    // Where a link leads: the link stays.
    let database = std::fs::canonicalize(database).unwrap_or_else(|_| database.to_path_buf());
    let kept = data_dir.join("alphareign.db.before-restore");
    let (new, newly_kept) = (beside(&database, ".restoring"), beside(&kept, ".new"));
    let (old, older_kept) = (beside(&database, ".replaced"), beside(&kept, ".old"));
    let leftovers = Leftovers(vec![new.clone(), newly_kept.clone(), old.clone(), older_kept.clone()]);
    // Of one that was cut off. The database itself is never among them: it is replaced in one step.
    leftovers.remove();

    read_backup(backup, &new)?;
    let there = database.exists();
    if there {
        copy_database(&database, &newly_kept).context("cannot keep a copy of the database of now")?;
        // When it is damaged, its log stays beside it, where SQLite finds it.
        let _ = merge(&newly_kept);
        #[cfg(unix)]
        {
            same_owner(&database, &new)?;
            same_owner(&database, &newly_kept)?;
        }
    }
    let mut names = Vec::new();
    if there {
        for ending in ["", "-wal", "-shm"] {
            names.push((beside(&kept, ending), beside(&older_kept, ending)));
        }
        for ending in ["", "-wal"] {
            names.push((beside(&newly_kept, ending), beside(&kept, ending)));
        }
    }
    // What was not yet written into the old database belongs to it, not to the backup.
    for ending in ["-wal", "-shm"] {
        names.push((beside(&database, ending), beside(&old, ending)));
    }
    names.push((new, database));
    rename_all(&names)?;
    if there {
        println!("The database of now is kept as {}.", kept.display());
    }
    println!("Restored {}. Start AlphaReign again.", backup.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ar_db::{Db, TempFolder};
    use std::collections::BTreeMap;

    /// A database that says who it is.
    fn named(path: &Path, name: &str) {
        let db = Db::open(path).unwrap();
        db.write().execute("INSERT INTO setting (key, value, updated_at) VALUES ('made.up', ?1, 1)", [name]).unwrap();
        db.checkpoint_truncate().unwrap();
    }

    fn name_of(path: &Path) -> String {
        let conn = Connection::open(path).unwrap();
        conn.query_row("SELECT value FROM setting WHERE key = 'made.up'", [], |r| r.get(0)).unwrap()
    }

    /// Every file with what is in it, but the lock.
    fn all(dir: &Path) -> BTreeMap<String, Vec<u8>> {
        let files = std::fs::read_dir(dir).unwrap().flatten().filter(|f| f.file_type().unwrap().is_file());
        files
            .map(|f| (f.file_name().into_string().unwrap(), std::fs::read(f.path()).unwrap()))
            .filter(|(name, _)| name != "alphareign.lock")
            .collect()
    }

    #[test]
    fn what_the_last_restore_kept_can_be_put_back() {
        let dir = TempFolder::new();
        let (database, kept) = (dir.path().join("alphareign.db"), dir.path().join("alphareign.db.before-restore"));
        let backup = dir.path().join("backup.db");
        named(&database, "first");
        named(&backup, "second");
        restore(dir.path(), &database, &backup).unwrap();
        assert_eq!((name_of(&database).as_str(), name_of(&kept).as_str()), ("second", "first"));
        // The way back, and there again.
        for (now, before) in [("first", "second"), ("second", "first")] {
            restore(dir.path(), &database, &kept).unwrap();
            assert_eq!((name_of(&database).as_str(), name_of(&kept).as_str()), (now, before));
        }
        let left: Vec<String> =
            all(dir.path()).into_keys().filter(|n| !n.ends_with("-wal") && !n.ends_with("-shm")).collect();
        assert_eq!(left, ["alphareign.db", "alphareign.db.before-restore", "backup.db"]);
    }

    #[test]
    fn a_restore_that_fails_leaves_everything_as_it_was() {
        let dir = TempFolder::new();
        let file = |name: &str| dir.path().join(name);
        let database = file("alphareign.db");
        named(&database, "first");
        named(&file("whole.db"), "second");
        named(&file("alphareign.db.before-restore"), "older");
        for ending in ["-wal", "-shm"] {
            for name in ["alphareign.db", "whole.db", "alphareign.db.before-restore"] {
                let _ = std::fs::remove_file(file(&format!("{name}{ending}")));
            }
        }
        // Cut off half-way, with a hole in it, of another program, and no database at all.
        let whole = std::fs::read(file("whole.db")).unwrap();
        std::fs::write(file("half.db"), &whole[..whole.len() / 2]).unwrap();
        let mut hole = whole.clone();
        let middle = hole.len() / 3;
        hole[middle..middle * 2].fill(0xAB);
        std::fs::write(file("hole.db"), hole).unwrap();
        Connection::open(file("other.db")).unwrap().execute("CREATE TABLE made_up (x)", []).unwrap();
        std::fs::write(file("text.db"), "made up").unwrap();
        let before = all(dir.path());
        for name in ["half.db", "hole.db", "other.db", "text.db", "nowhere.db"] {
            let error = restore(dir.path(), &database, &file(name)).unwrap_err();
            assert!(all(dir.path()) == before, "{name}: {error:#}");
        }
        // AlphaReign runs.
        let lock = std::fs::File::open(file("alphareign.lock")).unwrap();
        lock.lock().unwrap();
        assert!(restore(dir.path(), &database, &file("whole.db")).unwrap_err().to_string().contains("is running"));
        assert!(all(dir.path()) == before);
    }

    #[test]
    fn names_are_changed_all_or_none() {
        let dir = TempFolder::new();
        let file = |name: &str| dir.path().join(name);
        for name in ["kept", "database", "new"] {
            std::fs::write(file(name), name).unwrap();
        }
        let before = all(dir.path());
        // The last one cannot be done.
        let names = [
            (file("kept"), file("older")),
            (file("not there"), file("anything")),
            (file("database"), file("kept")),
            (file("new"), file("no folder/database")),
        ];
        let error = rename_all(&names).unwrap_err();
        assert!(format!("{error:#}").contains("Nothing was changed"));
        assert_eq!(all(dir.path()), before);
    }
}
