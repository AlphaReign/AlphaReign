//! The library of an old folder goes by itself when all its titles are in others, and comes back when one of them does
//! (docs/takeover.md, part 3). Its folder goes only when nothing at all is in it.

use ar_catalog::Library;
use ar_db::rusqlite::types::{Value as Sql, ValueRef};
use ar_db::rusqlite::{self, Connection, OptionalExtension, params, params_from_iter};
use ar_db::{Db, now};
use serde_json::{Map, Value, json};

use crate::TakeoverResult;
use crate::list::Services;

/// A section of a media server that showed a library which is gone: it is to look once more, and find nothing.
pub struct Section {
    pub server: i64,
    pub key: String,
}

type Row = Map<String, Value>;

/// Where the takeover has written down the id of a library. In one that is gone it is minus the id of its row in
/// `takeover_gone`, as SQLite may give its own id to another.
const NOTED: [(&str, &str); 8] = [
    ("takeover_go_title", "library_id"),
    ("takeover_go_title", "into_library"),
    ("takeover_go_step", "library_id"),
    ("takeover_go_step", "into_library"),
    ("takeover_list_title", "library_id"),
    ("takeover_list_title", "into_library"),
    ("takeover_place", "library_id"),
    ("takeover_place", "from_library"),
];

fn note_as(conn: &Connection, from: i64, to: i64) -> rusqlite::Result<()> {
    for (table, column) in NOTED {
        // from_library is a real reference, and then it is not one of these.
        if to < 0 && (table, column) == ("takeover_place", "from_library") {
            continue;
        }
        conn.execute(&format!("UPDATE {table} SET {column} = ?2 WHERE {column} = ?1"), [from, to])?;
    }
    Ok(())
}

/// The tables whose rows go with a library.
fn tables(conn: &Connection) -> rusqlite::Result<Vec<(String, String)>> {
    let mut stmt = conn.prepare(
        "SELECT m.name, f.\"from\" FROM sqlite_schema m, pragma_foreign_key_list(m.name) f
          WHERE m.type = 'table' AND f.\"table\" = 'library' AND f.on_delete = 'CASCADE' ORDER BY 1, 2",
    )?;
    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
}

fn rows(conn: &Connection, table: &str, column: &str, id: i64) -> rusqlite::Result<Vec<Value>> {
    let mut stmt = conn.prepare(&format!("SELECT * FROM {table} WHERE {column} = ?1"))?;
    let names: Vec<String> = stmt.column_names().into_iter().map(String::from).collect();
    let row = |r: &rusqlite::Row<'_>| {
        let mut row = Row::new();
        for (at, name) in names.iter().enumerate() {
            let value = match r.get_ref(at)? {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(number) => number.into(),
                ValueRef::Real(number) => number.into(),
                ValueRef::Text(text) => String::from_utf8_lossy(text).into(),
                // No table of a library has one.
                ValueRef::Blob(_) => continue,
            };
            row.insert(name.clone(), value);
        }
        Ok(Value::Object(row))
    };
    stmt.query_map([id], row)?.collect()
}

fn put(conn: &Connection, table: &str, row: &Row) -> rusqlite::Result<usize> {
    let marks = vec!["?"; row.len()].join(", ");
    let values = row.values().map(|value| match value {
        Value::Null => Sql::Null,
        Value::String(text) => Sql::Text(text.clone()),
        Value::Number(number) => {
            number.as_i64().map_or_else(|| Sql::Real(number.as_f64().unwrap_or(0.0)), Sql::Integer)
        }
        other => Sql::Text(other.to_string()),
    });
    let columns: Vec<&str> = row.keys().map(String::as_str).collect();
    conn.execute(&format!("INSERT INTO {table} ({}) VALUES ({marks})", columns.join(", ")), params_from_iter(values))
}

/// Take away every library an import made whose titles this Go has brought into others, when nothing of it is left: no
/// title, no file, no kept one. Says which sections of the media servers are to look again.
pub fn remove_empty(services: &Services, go_id: i64) -> TakeoverResult<Vec<Section>> {
    let mut sections = Vec::new();
    for library in services.catalog.libraries()? {
        let mut conn = services.db.write();
        let tx = conn.transaction()?;
        let into: Option<i64> = tx
            .query_row(
                "SELECT t.into_library FROM takeover_go_title t JOIN hands_off_library h ON h.library_id = t.library_id
                  WHERE h.made = 1 AND t.go_id = ?1 AND t.library_id = ?2 AND t.into_library IS NOT NULL
                    AND t.state IN ('free', 'done')
                    AND NOT EXISTS (SELECT 1 FROM title WHERE library_id = ?2)
                    AND NOT EXISTS (SELECT 1 FROM media_file WHERE library_id = ?2)
                    AND NOT EXISTS (SELECT 1 FROM media_version WHERE library_id = ?2)
                    AND NOT EXISTS (SELECT 1 FROM takeover_go_title o WHERE o.library_id = ?2
                                       AND o.state IN ('waits', 'moving', 'moved', 'backing', 'undoing'))
                  GROUP BY t.into_library ORDER BY count(*) DESC LIMIT 1",
                [go_id, library.id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(into) = into else { continue };
        let mut of_it = Map::new();
        let mut busy = false;
        for (table, column) in tables(&tx)? {
            let rows = rows(&tx, &table, &column, library.id)?;
            // A file is on its way there.
            busy |= table.starts_with("file_") && !rows.is_empty();
            if !rows.is_empty() {
                of_it.insert(table, rows.into());
            }
        }
        if busy {
            continue;
        }
        let own = rows(&tx, "library", "id", library.id)?;
        of_it.insert("library".into(), own.into());
        // The section that showed the old folder is that of the new library now, when that has none.
        {
            let mut stmt = tx.prepare("SELECT media_server_id, server_key FROM library_link WHERE library_id = ?1")?;
            let links = stmt.query_map([library.id], |r| Ok(Section { server: r.get(0)?, key: r.get(1)? }))?;
            sections.extend(links.collect::<rusqlite::Result<Vec<_>>>()?);
        }
        let given: Vec<i64> = tx
            .prepare(
                "INSERT OR IGNORE INTO library_link (media_server_id, library_id, server_key)
                 SELECT media_server_id, ?2, server_key FROM library_link WHERE library_id = ?1 RETURNING media_server_id",
            )?
            .query_map([library.id, into], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        of_it.insert("given".into(), json!({"into": into, "servers": given}));
        tx.execute(
            "INSERT INTO takeover_gone (name, folder, rows, at) VALUES (?1, ?2, ?3, ?4)",
            params![library.name, library.folder, json!(of_it).to_string(), now()],
        )?;
        let gone = tx.last_insert_rowid();
        note_as(&tx, library.id, -gone)?;
        // A list that was made before has one rule less to look at.
        tx.execute(
            "UPDATE takeover_list SET rules = json_remove(rules, ?1) WHERE rules IS NOT NULL",
            [format!("$.\"library:{}\"", library.id)],
        )?;
        tx.execute("DELETE FROM library WHERE id = ?1", [library.id])?;
        if library.is_default {
            tx.execute(
                "UPDATE library SET is_default = 1 WHERE id = (SELECT min(id) FROM library WHERE kind = ?1)",
                [&library.kind],
            )?;
        }
        tx.commit()?;
        tracing::info!(library = %library.name, "the library of an old folder is empty, and goes");
    }
    remove_folders(services)?;
    Ok(sections)
}

/// The folders of the libraries that are gone, as far as nothing is in them. After a kill they may still be there.
fn remove_folders(services: &Services) -> TakeoverResult<()> {
    let libraries: Vec<Library> = services.catalog.libraries()?;
    let gone: Vec<String> = {
        let conn = services.db.read()?;
        let mut stmt = conn.prepare("SELECT folder FROM takeover_gone")?;
        stmt.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
    };
    for folder in gone {
        let inside = |library: &Library| library.folder == folder || library.folder.starts_with(&format!("{folder}/"));
        if !libraries.iter().any(inside) {
            // The system refuses it when anything is there, also what begins with a dot.
            let _ = std::fs::remove_dir(services.catalog.libraries_root().join(&folder));
        }
    }
    Ok(())
}

/// Bring a library back that went. Returns its id, which can be another one.
pub fn bring_back(db: &Db, gone: i64) -> TakeoverResult<Option<i64>> {
    let mut conn = db.write();
    let tx = conn.transaction()?;
    let row: Option<(String, String)> = tx
        .query_row("SELECT folder, rows FROM takeover_gone WHERE id = ?1", [gone], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    let Some((folder, rows)) = row else { return Ok(None) };
    let rows: Map<String, Value> = serde_json::from_str(&rows).unwrap_or_default();
    let there: Option<i64> =
        tx.query_row("SELECT id FROM library WHERE folder = ?1", [&folder], |r| r.get(0)).optional()?;
    let id = match there {
        // Somebody made one for the same folder.
        Some(id) => id,
        None => {
            let Some(mut own) = rows.get("library").and_then(|all| all[0].as_object()).cloned() else {
                return Ok(None);
            };
            let taken = |sql: &str, value: &Value| -> rusqlite::Result<bool> {
                match value {
                    Value::String(text) => tx.query_row(sql, [text], |r| r.get(0)),
                    other => tx.query_row(sql, [other.as_i64()], |r| r.get(0)),
                }
            };
            if taken("SELECT EXISTS (SELECT 1 FROM library WHERE id = ?1)", &own["id"])? {
                own.insert("id".into(), Value::Null);
            }
            let name = own["name"].as_str().unwrap_or("Library").to_string();
            let mut at = 2;
            while taken("SELECT EXISTS (SELECT 1 FROM library WHERE name = ?1)", &own["name"])? {
                own.insert("name".into(), format!("{name} {at}").into());
                at += 1;
            }
            // Another one took that over.
            own.insert("is_default".into(), 0.into());
            if !taken("SELECT EXISTS (SELECT 1 FROM quality_profile WHERE id = ?1)", &own["quality_profile_id"])? {
                let any: i64 = tx.query_row("SELECT min(id) FROM quality_profile", [], |r| r.get(0))?;
                own.insert("quality_profile_id".into(), any.into());
            }
            put(&tx, "library", &own)?;
            let id = tx.last_insert_rowid();
            for (table, column) in tables(&tx)? {
                for row in rows.get(&table).and_then(Value::as_array).into_iter().flatten() {
                    let Some(mut row) = row.as_object().cloned() else { continue };
                    row.insert(column.clone(), id.into());
                    match put(&tx, &table, &row) {
                        // A person, a profile or a server that is not there any more.
                        Err(rusqlite::Error::SqliteFailure(error, _))
                            if error.code == rusqlite::ErrorCode::ConstraintViolation => {}
                        other => drop(other?),
                    }
                }
            }
            id
        }
    };
    let given = rows.get("given").cloned().unwrap_or_default();
    for server in given["servers"].as_array().into_iter().flatten() {
        tx.execute(
            "DELETE FROM library_link WHERE library_id = ?1 AND media_server_id = ?2
                AND server_key IN (SELECT server_key FROM library_link WHERE library_id = ?3 AND media_server_id = ?2)",
            [given["into"].as_i64(), server.as_i64(), Some(id)],
        )?;
    }
    note_as(&tx, -gone, id)?;
    tx.execute("DELETE FROM takeover_gone WHERE id = ?1", [gone])?;
    tx.commit()?;
    tracing::info!(library = id, "the library of an old folder is back");
    Ok(Some(id))
}
