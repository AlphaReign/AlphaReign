//! What came by the import from Plex, Sonarr and Radarr and is left alone until its takeover
//! (docs/takeover.md): no file of it is changed, replaced or deleted, and nothing is fetched for it.
//! The view `hands_off` decides that, and everything that can change a file asks here.

use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension};

use crate::{Db, DbResult};

/// For a query over items `i`: only those that are not left alone.
pub const ITEM_IS_FREE: &str = "NOT EXISTS (SELECT 1 FROM hands_off h WHERE h.item_id = i.id)";

/// Why something cannot be done with a title that is left alone.
pub fn reason(title: &str) -> String {
    format!("{title} came with the import and is left alone until its takeover. Until then the old app looks after it.")
}

/// The same with the title's name read from the database.
pub fn reason_for_item(conn: &Connection, item_id: i64) -> DbResult<Option<String>> {
    let name: Option<String> = conn
        .query_row(
            "SELECT t.name FROM item i JOIN title t ON t.id = i.title_id
              WHERE i.id = ?1 AND EXISTS (SELECT 1 FROM hands_off h WHERE h.item_id = i.id)",
            [item_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(name.map(|name| reason(&name)))
}

/// Whether an item is left alone.
pub fn item(db: &Db, item_id: i64) -> DbResult<bool> {
    Ok(since(db, item_id)?.is_some())
}

/// Since when an item is left alone.
pub fn since(db: &Db, item_id: i64) -> DbResult<Option<i64>> {
    Ok(db.read()?.query_row("SELECT min(at) FROM hands_off WHERE item_id = ?1", [item_id], |r| r.get(0))?)
}

/// Why nothing may be changed about a title as a whole: it, or one of its files, is left alone.
pub fn title(db: &Db, title_id: i64) -> DbResult<Option<String>> {
    let name: Option<String> = db
        .read()?
        .query_row(
            "SELECT name FROM title WHERE id = ?1
                AND (EXISTS (SELECT 1 FROM hands_off_title h WHERE h.title_id = ?1)
                     OR EXISTS (SELECT 1 FROM hands_off_item h JOIN item i ON i.id = h.item_id WHERE i.title_id = ?1))",
            [title_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(name.map(|name| reason(&name)))
}

/// Why nothing may be fetched for a title: all of it is left alone, also what is missing.
pub fn whole_title(db: &Db, title_id: i64) -> DbResult<Option<String>> {
    let name: Option<String> = db
        .read()?
        .query_row(
            "SELECT name FROM title WHERE id = ?1 AND EXISTS (SELECT 1 FROM hands_off_title h WHERE h.title_id = ?1)",
            [title_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(name.map(|name| reason(&name)))
}

/// Whether the import took files from a library, so that a file there that AlphaReign does not know is the old app's.
pub fn library(db: &Db, library_id: i64) -> DbResult<bool> {
    Ok(db.read()?.query_row(
        "SELECT EXISTS (SELECT 1 FROM hands_off_library WHERE library_id = ?1)",
        [library_id],
        |r| r.get(0),
    )?)
}

/// How long the files that were replaced in a library are kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keeps {
    /// As everywhere: a number of days from the day each was replaced.
    Days,
    /// The library was taken over, and that is not done yet.
    UntilDone,
    /// It is done since then.
    DoneSince(i64),
}

/// What holds for a library (docs/takeover.md): nobody may have looked at its files yet.
pub fn keeps_replaced(db: &Db, library_id: i64) -> DbResult<Keeps> {
    let (begun, done): (Option<i64>, Option<i64>) = db.read()?.query_row(
        "WITH newest AS (SELECT max(g.created_at) AS at FROM takeover_go g JOIN takeover_go_title t ON t.go_id = g.id
                          -- Kept files go along with a title that moves to another library.
                          LEFT JOIN title x ON x.id = t.title_id WHERE ?1 IN (t.library_id, x.library_id))
         SELECT newest.at, (SELECT min(d.at) FROM takeover_done d WHERE d.at >= newest.at) FROM newest",
        [library_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok(match (begun, done) {
        (None, _) => Keeps::Days,
        (Some(_), None) => Keeps::UntilDone,
        (Some(_), Some(at)) => Keeps::DoneSince(at),
    })
}

/// The items whose file came with the import and was taken over, in libraries whose takeover is not done yet.
pub fn came_and_not_done(db: &Db) -> DbResult<HashSet<i64>> {
    let files: Vec<(i64, i64)> = {
        let conn = db.read()?;
        let mut stmt = conn.prepare(
            "SELECT DISTINCT f.item_id, f.library_id FROM media_file f JOIN item i ON i.id = f.item_id
               JOIN takeover_go_title t ON t.title_id = i.title_id
              WHERE f.deleted_at IS NULL AND t.state IN ('free', 'done') AND f.added_at <= t.changed_at",
        )?;
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?
    };
    let (mut open, mut out) = (HashMap::new(), HashSet::new());
    for (item, library) in files {
        let not_done = match open.get(&library) {
            Some(known) => *known,
            None => {
                let not_done = keeps_replaced(db, library)? == Keeps::UntilDone;
                open.insert(library, not_done);
                not_done
            }
        };
        if not_done {
            out.insert(item);
        }
    }
    Ok(out)
}

/// Whether the file of an item came with the import and was taken over, so that its original is kept when it changes.
pub fn came_with_it(db: &Db, item_id: i64) -> DbResult<bool> {
    Ok(db.read()?.query_row(
        "SELECT EXISTS (SELECT 1 FROM media_file f JOIN item i ON i.id = f.item_id
                          JOIN takeover_go_title t ON t.title_id = i.title_id
                         WHERE i.id = ?1 AND f.deleted_at IS NULL AND t.state IN ('free', 'done') AND f.added_at <= t.changed_at)",
        [item_id],
        |r| r.get(0),
    )?)
}
