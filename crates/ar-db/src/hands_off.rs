//! What came by the import from Plex, Sonarr and Radarr and is left alone until its takeover
//! (docs/takeover.md): no file of it is changed, replaced or deleted, and nothing is fetched for it.
//! The view `hands_off` decides that, and everything that can change a file asks here.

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
