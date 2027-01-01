//! Files that were replaced and are kept for a while, and putting one back (docs/nightly-search.md).

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use ar_db::hands_off::{self, Keeps};
use ar_db::now;
use ar_db::rusqlite::{self, OptionalExtension, params};
use ar_lifecycle::JOB_LIBRARY_CHANGED;
use serde::Serialize;
use serde_json::json;

use crate::manual::{KEEP_REPLACED_DAYS, day_name};
use crate::{ImportError, ImportResult, Importer, REPLACED_FOLDER, move_with_subtitles, put_back};

const DAY: i64 = 86_400;

/// A file that was replaced, is still kept, and can be put back.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeptFile {
    pub media_file_id: i64,
    pub item_id: i64,
    pub title_id: i64,
    pub title_name: String,
    pub kind: String,
    pub season: Option<i64>,
    pub episode: Option<i64>,
    pub name: Option<String>,
    /// The release it came from, or the name of the file.
    pub release: String,
    /// The same of the file that is there now.
    pub present: String,
    pub size_bytes: i64,
    pub replaced_at: i64,
    /// It is deleted after this, or before when the disk is full. None: the takeover of its library is not done yet,
    /// and until then all of them stay.
    pub until: Option<i64>,
    pub good_enough: bool,
    /// It is the newer one of the two: the old one was put back, and this takes that back.
    pub newer: bool,
}

/// The name of a release, or of the file when it came by none.
fn named(release: Option<String>, path: &str) -> String {
    release.unwrap_or_else(|| path.rsplit('/').next().unwrap_or(path).to_string())
}

/// A path out of AlphaReign's own records that stays inside its library.
fn inside(path: &str) -> bool {
    !path.split(['/', '\\']).any(|part| part == "..") && !Path::new(path).is_absolute()
}

/// Note where the replaced file `path` of a library is kept, as a path in it.
pub(crate) fn note_kept(
    conn: &rusqlite::Connection,
    library_id: i64,
    path: &str,
    kept: &str,
) -> rusqlite::Result<usize> {
    conn.execute(
        "UPDATE media_file SET kept_path = ?1
          WHERE library_id = ?2 AND path = ?3 AND deleted_at IS NOT NULL AND kept_path IS NULL
            AND deleted_at = (SELECT max(x.deleted_at) FROM media_file x WHERE x.item_id = media_file.item_id)",
        params![kept, library_id, path],
    )
}

impl Importer {
    /// Note where the replaced file `path` of a library is kept, for each item whose last file it was.
    pub(crate) fn note_kept(&self, library_id: i64, root: &Path, path: &str, aside: &Path) -> ImportResult<()> {
        let Ok(kept) = aside.strip_prefix(root) else { return Ok(()) };
        note_kept(&self.db.write(), library_id, path, &kept.to_string_lossy())?;
        Ok(())
    }

    /// The replaced files that are still kept, of each film and episode that has another file now the last one: the
    /// newest first. With `title_id` only those of a title.
    pub fn kept_files(&self, title_id: Option<i64>) -> ImportResult<Vec<KeptFile>> {
        let rows: Vec<(KeptFile, i64, String)> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT f.id, i.id, t.id, t.name, i.kind, i.season_number, i.episode_number, i.name, f.release_name, f.path,
                        n.release_name, n.path, f.size_bytes, f.deleted_at, i.good_enough, f.library_id, f.kept_path, f.id > n.id
                   FROM media_file f JOIN item i ON i.id = f.item_id JOIN title t ON t.id = i.title_id
                   JOIN media_file n ON n.item_id = i.id AND n.deleted_at IS NULL
                  WHERE f.kept_path IS NOT NULL AND (?2 IS NULL OR t.id = ?2)
                    AND (f.deleted_at > ?1 OR EXISTS (SELECT 1 FROM takeover_go_title g WHERE g.library_id = f.library_id))
                    -- It would come back in the library the title has left.
                    AND f.library_id = n.library_id
                  ORDER BY f.deleted_at DESC, t.sort_name, t.id, i.season_number, i.episode_number, f.id DESC",
            )?;
            stmt.query_map(params![now() - (KEEP_REPLACED_DAYS + 2) * DAY, title_id], |r| {
                let replaced_at: i64 = r.get(13)?;
                let file = KeptFile {
                    media_file_id: r.get(0)?,
                    item_id: r.get(1)?,
                    title_id: r.get(2)?,
                    title_name: r.get(3)?,
                    kind: r.get(4)?,
                    season: r.get(5)?,
                    episode: r.get(6)?,
                    name: r.get(7)?,
                    release: named(r.get(8)?, &r.get::<_, String>(9)?),
                    present: named(r.get(10)?, &r.get::<_, String>(11)?),
                    size_bytes: r.get(12)?,
                    replaced_at,
                    until: Some((replaced_at.div_euclid(DAY) + 1 + KEEP_REPLACED_DAYS) * DAY),
                    good_enough: r.get(14)?,
                    newer: r.get(17)?,
                };
                Ok((file, r.get(15)?, r.get(16)?))
            })?
            .collect::<rusqlite::Result<_>>()?
        };
        let mut seen = HashSet::new();
        let mut kept = Vec::new();
        for (mut file, library_id, path) in rows {
            // It may have been deleted for its room.
            if !seen.contains(&file.item_id) && inside(&path) && self.root_of(library_id)?.join(&path).is_file() {
                seen.insert(file.item_id);
                file.until = match hands_off::keeps_replaced(&self.db, library_id)? {
                    Keeps::Days => file.until,
                    Keeps::UntilDone => None,
                    Keeps::DoneSince(at) => file.until.max(Some(at + KEEP_REPLACED_DAYS * DAY)),
                };
                kept.push(file);
            }
        }
        Ok(kept)
    }

    fn root_of(&self, library_id: i64) -> ImportResult<PathBuf> {
        Ok(self.catalog.library_path(&self.catalog.library(library_id)?))
    }

    /// Put a replaced file back in its place, for every item it was the file of. The file that is there now is kept in
    /// turn, and can come back the same way. Returns the media files that are there again, each with its item.
    pub fn put_back_kept(&self, media_file_id: i64) -> ImportResult<Vec<(i64, i64)>> {
        // Two at once could move the same file, or give two files one name among the kept ones.
        let _one = crate::switch::one();

        let gone = || ImportError::Refused("The old file is not kept any more.".into());
        let (library_id, path, kept): (i64, String, String) = self
            .db
            .read()?
            .query_row(
                "SELECT library_id, path, kept_path FROM media_file
                  WHERE id = ?1 AND deleted_at IS NOT NULL AND kept_path IS NOT NULL",
                [media_file_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
            .ok_or_else(gone)?;
        if !inside(&path) || !inside(&kept) {
            return Err(gone());
        }
        let root = self.root_of(library_id)?;
        let (file, target) = (root.join(&kept), root.join(&path));
        if !file.is_file() {
            return Err(gone());
        }
        // A file can be that of two episodes. One that has no file any more stays without.
        let old: Vec<(i64, i64)> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT max(f.id), f.item_id FROM media_file f
                  WHERE f.library_id = ?1 AND f.kept_path = ?2 AND f.deleted_at IS NOT NULL
                    AND EXISTS (SELECT 1 FROM media_file n WHERE n.item_id = f.item_id AND n.deleted_at IS NULL
                                   AND n.library_id = f.library_id)
                  GROUP BY f.item_id",
            )?;
            stmt.query_map(params![library_id, kept], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?
        };
        if old.is_empty() {
            return Err(ImportError::Refused("There is no file any more that it could take the place of.".into()));
        }
        let items: Vec<i64> = old.iter().map(|(_, item)| *item).collect();
        let items_json = json!(items).to_string();
        self.nobody_watches(&items)?;
        for item in &items {
            if let Some(why) = ar_db::hands_off::reason_for_item(&*self.db.read()?, *item)? {
                return Err(ImportError::Refused(why));
            }
        }

        // The files there now, each with whether another item needs it too: then it stays.
        let present: Vec<(i64, String, bool)> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT DISTINCT f.library_id, f.path,
                        EXISTS (SELECT 1 FROM media_file o WHERE o.library_id = f.library_id AND o.path = f.path
                                   AND o.deleted_at IS NULL AND o.item_id NOT IN (SELECT value FROM json_each(?1)))
                   FROM media_file f WHERE f.deleted_at IS NULL AND f.item_id IN (SELECT value FROM json_each(?1))",
            )?;
            stmt.query_map([&items_json], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<_>>()?
        };
        let mut moves = Vec::new();
        for (library, path, needed) in &present {
            if !needed && inside(path) {
                moves.push((*library, self.root_of(*library)?, path));
            }
        }
        let leaves = |target: &Path| {
            moves.iter().any(|(_, root, path)| {
                let file = root.join(path);
                file == target || crate::rename::same_entry(&file, target)
            })
        };
        if target.exists() && !leaves(&target) {
            return Err(ImportError::Refused(format!("Another file is where it was: {path}.")));
        }

        // First the files there now go aside, then the old one comes. What does not work is undone.
        // Until the database has followed, no look at the disk takes a file for gone.
        let names = self.lifecycle.hold_names();
        let mut moved: Vec<(i64, &str, PathBuf, PathBuf)> = Vec::new();
        let undo = |moved: &[(i64, &str, PathBuf, PathBuf)]| {
            for (_, path, root, aside) in moved {
                if let Err(error) = put_back(aside, &root.join(path)) {
                    tracing::error!(file = %aside.display(), %error, "a file that was set aside could not be put back");
                }
            }
        };
        for (library, root, path) in &moves {
            if !root.join(path).is_file() {
                continue;
            }
            let aside =
                self.kept_name(root, path, &root.join(REPLACED_FOLDER).join(day_name(now()))).and_then(|aside| {
                    move_with_subtitles(&root.join(path), &aside)?;
                    Ok(aside)
                });
            match aside {
                Ok(aside) => moved.push((*library, path, root.clone(), aside)),
                Err(error) => {
                    undo(&moved);
                    return Err(error);
                }
            }
        }
        let came = target.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| put_back(&file, &target));
        if let Err(error) = came {
            undo(&moved);
            return Err(error.into());
        }
        {
            let mut conn = self.db.write();
            let tx = conn.transaction()?;
            tx.execute(
                "UPDATE media_file SET deleted_at = ?1 WHERE deleted_at IS NULL AND item_id IN (SELECT value FROM json_each(?2))",
                params![now(), items_json],
            )?;
            for (id, _) in &old {
                tx.execute(
                    "UPDATE media_file SET deleted_at = NULL, kept_path = NULL, unjudged = 0, anidb_gone_at = NULL WHERE id = ?1",
                    [id],
                )?;
            }
            tx.commit()?;
        }
        for (library, path, root, aside) in &moved {
            self.note_kept(*library, root, path, aside)?;
        }
        drop(names);
        let name = named(None, &path);
        for item in &items {
            let title: i64 =
                self.db.read()?.query_row("SELECT title_id FROM item WHERE id = ?1", [item], |r| r.get(0))?;
            self.lifecycle.record(
                "file_rule",
                Some(title),
                Some(*item),
                None,
                &format!("Put back the old file {name}"),
            )?;
            self.jobs
                .enqueue(JOB_LIBRARY_CHANGED, json!({"libraryId": library_id, "titleId": title}), 15)
                .map_err(ImportError::Db)?;
        }
        Ok(old)
    }
}
