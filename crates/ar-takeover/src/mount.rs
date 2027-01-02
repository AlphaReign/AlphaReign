//! The media folder is mounted one folder higher than before, or lower again (docs/takeover.md, "One mount above both
//! folders"). Nothing on the disk changes. The libraries get the folder in between in front of theirs, and only when the
//! files AlphaReign knows are found there. Else nothing is written.

use std::path::{Path, PathBuf};

use ar_db::rusqlite::{self, Connection};
use ar_db::{Db, media};
use serde_json::Value;

use crate::TakeoverResult;

/// So many of a hundred files may be missing where the others are: some may have gone since.
const MAY_LACK: usize = 5;

/// A file as AlphaReign knows it: the folder of its library, its path in it, and its size.
type Known = (String, String, i64);

/// What became of a look at the media folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Followed {
    /// Everything is where it was, or there is nothing to go by.
    Same,
    /// The folders of the libraries have this one in front now.
    Into(String),
    /// They have it no more.
    OutOf(String),
    /// Nothing is where it was, and it was not found elsewhere either. Nothing was written.
    Lost(String),
}

/// Look whether the libraries are where they were. Before anything else looks for a file, and before a folder is made.
pub fn follow(db: &Db, root: &Path) -> TakeoverResult<Followed> {
    let (folders, known) = {
        let conn = db.read()?;
        let folders: Vec<String> = conn
            .prepare("SELECT folder FROM library")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let known: Vec<Known> = conn
            .prepare(
                "SELECT DISTINCT l.folder, f.path, f.size_bytes FROM media_file f JOIN library l ON l.id = f.library_id
                  WHERE f.deleted_at IS NULL",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        (folders, known)
    };
    let filled = |folder: &Path| std::fs::read_dir(folder).is_ok_and(|mut entries| entries.next().is_some());
    if folders.is_empty()
        || known.iter().any(|(folder, path, size)| is_there(&root.join(folder).join(path), *size))
        || (known.is_empty() && folders.iter().any(|folder| root.join(folder).is_dir()))
    {
        return Ok(Followed::Same);
    }

    // One folder lower: every library is in the same one, and that is the media folder now.
    let first = |folder: &str| folder.split_once('/').map(|(first, _)| first.to_string());
    let above = first(&folders[0]).filter(|above| folders.iter().all(|folder| first(folder).as_ref() == Some(above)));
    if let Some(above) = &above {
        let without = |folder: &str| root.join(&folder[above.len() + 1..]);
        if fits(&folders, &known, without) {
            change(db, root, above, false)?;
            return Ok(Followed::OutOf(above.clone()));
        }
    }

    // One folder higher.
    let mut found: Vec<String> = Vec::new();
    for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let Ok(name) = entry.file_name().into_string() else { continue };
        let inside = root.join(&name);
        if !name.starts_with('.') && inside.is_dir() && fits(&folders, &known, |folder| inside.join(folder)) {
            found.push(name);
        }
    }
    match &found[..] {
        [inside] => {
            change(db, root, inside, true)?;
            Ok(Followed::Into(inside.clone()))
        }
        // A new installation, or a disk that is not connected: as it always was.
        [] if known.is_empty() || !filled(root) => Ok(Followed::Same),
        [] => Ok(Followed::Lost(format!(
            "None of the {} files AlphaReign knows is in {}, and they are in no folder in it either.",
            known.len(),
            root.display()
        ))),
        several => Ok(Followed::Lost(format!(
            "The files AlphaReign knows are not where they were, and are in several folders of {}: {}.",
            root.display(),
            several.join(", ")
        ))),
    }
}

fn is_there(file: &Path, size: i64) -> bool {
    std::fs::metadata(file).is_ok_and(|about| about.is_file() && about.len() as i64 == size)
}

/// Whether the libraries are in the folders that `at` says: every folder, and the files with their sizes.
fn fits(folders: &[String], known: &[Known], at: impl Fn(&str) -> PathBuf) -> bool {
    let there = |folder: &String| at(folder).is_dir();
    // A library that never had a file may have no folder.
    let has_files = |folder: &String| known.iter().any(|(of, ..)| of == folder);
    if !folders.iter().any(there) || !folders.iter().all(|folder| there(folder) || !has_files(folder)) {
        return false;
    }
    if known.is_empty() {
        return folders.iter().all(there);
    }
    let lacks = known.iter().filter(|(folder, path, size)| !is_there(&at(folder).join(path), *size)).count();
    lacks * 100 <= known.len() * MAY_LACK
}

/// Write it down: all of it, or nothing.
fn change(db: &Db, root: &Path, inside: &str, higher: bool) -> TakeoverResult<()> {
    db.write_through(|tx| {
        // `folder` in SQL, as it is from now on.
        let new = |folder: &str| match higher {
            true => format!("?1 || '/' || {folder}"),
            false => format!("substr({folder}, length(?1) + 2)"),
        };
        tx.execute(&format!("UPDATE library SET folder = {}", new("folder")), [inside])?;
        let starts = |column: &str| if higher { "1".into() } else { format!("{column} LIKE ?1 || '/%'") };
        tx.execute(
            &format!(
                "UPDATE takeover_gone SET folder = {} WHERE ?1 IS NOT NULL AND {}",
                new("folder"),
                starts("folder")
            ),
            [inside],
        )?;
        tx.execute("DELETE FROM media_inside", [])?;
        if higher {
            tx.execute("INSERT INTO media_inside (id, folder) VALUES (1, ?1)", [inside])?;
        }
        // What an import has planned and not done yet, and what it left out.
        for part in ["library", "title", "file"] {
            let at = format!("json_extract(data, '$.{part}.folder')");
            tx.execute(
                &format!(
                    "UPDATE takeover_line SET data = json_set(data, '$.{part}.folder', {})
                      WHERE part = '{part}' AND {at} IS NOT NULL AND {}",
                    new(&at),
                    starts(&at)
                ),
                [inside],
            )?;
        }
        tx.execute(
            &format!(
                "UPDATE takeover_line SET label = {} WHERE part = 'file' AND shown != ?2 AND {}",
                new("label"),
                starts("label")
            ),
            [inside, crate::plan::NOT_ON_THE_DISK],
        )?;
        // Files of downloads are written down with their whole path.
        let (old, is) =
            (media::downloads(root, (!higher).then_some(inside)), media::downloads(root, higher.then_some(inside)));
        moved_downloads(tx, &old, &is)?;
        Ok(())
    })?;
    tracing::info!(folder = inside, higher, "the media folder is another one, and the libraries were found in it");
    Ok(())
}

fn moved_downloads(tx: &Connection, old: &Path, is: &Path) -> rusqlite::Result<()> {
    let (old, is) = (old.to_string_lossy(), is.to_string_lossy());
    for (table, column, only) in [
        ("file_part", "source", "1"),
        ("file_beside", "source", "1"),
        ("file_move_step", "path", "from_library IS NULL"),
    ] {
        tx.execute(
            &format!(
                "UPDATE {table} SET {column} = ?2 || substr({column}, length(?1) + 1)
                  WHERE {only} AND substr({column}, 1, length(?1) + 1) IN (?1 || '/', ?1 || '\\')"
            ),
            [&old, &is],
        )?;
    }
    Ok(())
}

/// The torrents that go on after a start are written down with their whole folder, in a file of the downloader. One
/// that is not there any more, and is where the downloads are now, is put right. Returns how many.
pub fn follow_torrents(data_dir: &Path, root: &Path, downloads: &Path) -> std::io::Result<usize> {
    let file = data_dir.join("torrent-state/session.json");
    let text = match std::fs::read_to_string(&file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error),
    };
    let Ok(mut all) = serde_json::from_str::<Value>(&text) else { return Ok(0) };
    let mut many = 0;
    for torrent in all["torrents"].as_object_mut().into_iter().flat_map(|all| all.values_mut()) {
        let Some(folder) = torrent["output_folder"].as_str().map(PathBuf::from) else { continue };
        let Some(name) = folder.file_name() else { continue };
        let is = downloads.join("torrents").join(name);
        if folder.starts_with(root) && folder != is && !folder.exists() && is.is_dir() {
            torrent["output_folder"] = is.to_string_lossy().into();
            many += 1;
        }
    }
    if many > 0 {
        // Beside it first, so that a kill leaves the old one or the new one.
        let new = file.with_extension("json.new");
        let _ = std::fs::remove_file(&new);
        std::io::Write::write_all(&mut ar_db::closed::create_file(&new)?, &serde_json::to_vec(&all)?)?;
        std::fs::rename(&new, &file)?;
    }
    Ok(many)
}
