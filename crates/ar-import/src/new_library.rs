//! A title goes to another library with its files.

use std::path::{Path, PathBuf};

use ar_catalog::Catalog;
use ar_db::hands_off;
use ar_db::rusqlite::{self, OptionalExtension, params};
use ar_lifecycle::{JOB_LIBRARY_CHANGED, LifecycleError, LifecycleResult};
use serde_json::json;

use crate::manual::inside;
use crate::moves::{Spot, Step};
use crate::{ImportError, Importer};

/// The folder of a library in which converted versions of its files are kept.
const VERSIONS_FOLDER: &str = ".alphareign-versions";

/// What a person is told.
fn said(error: ImportError) -> LifecycleError {
    match error {
        ImportError::Lifecycle(error) => error,
        ImportError::Db(error) => error.into(),
        ImportError::Sqlite(error) => error.into(),
        ImportError::Catalog(error) => error.into(),
        other => LifecycleError::Invalid(other.to_string()),
    }
}

impl Importer {
    /// Move a title to another library that can hold its kind: a movie to another movie
    /// library, a series to a series or anime library, an artist to another music library.
    ///
    /// Its files go to the same place in the new library's folder, and from then on the title
    /// follows the new library: its quality, its preferences, and whether files are kept.
    /// Nothing is changed when a file cannot be moved. Returns how many files or folders moved.
    pub fn move_title(&self, title_id: i64, to_library_id: i64, by_user: i64) -> LifecycleResult<usize> {
        let (kind, name, from_id): (String, String, Option<i64>) = self
            .db
            .read()?
            .query_row("SELECT kind, name, library_id FROM title WHERE id = ?1", [title_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()?
            .ok_or(LifecycleError::NotFound("The title"))?;
        let to = self.catalog.library(to_library_id)?;
        if from_id == Some(to.id) {
            return Err(LifecycleError::Invalid(format!("{name} is already in {}.", to.name)));
        }
        if let Some(why) = hands_off::title(&self.db, title_id)? {
            return Err(LifecycleError::Invalid(why));
        }
        if !Catalog::library_fits(&kind, &to.kind) {
            return Err(LifecycleError::Invalid(format!(
                "{name} cannot go in {}: that library holds another kind.",
                to.name
            )));
        }
        // A file that is being put in place right now would land in the folder the title just left.
        let importing: bool = self.db.read()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM download d JOIN item i ON i.id = d.item_id
                            WHERE i.title_id = ?1 AND d.state = 'importing')",
            [title_id],
            |r| r.get(0),
        )?;
        if importing {
            return Err(LifecycleError::Invalid(format!(
                "A download of {name} is being put in its folder right now. Try again in a moment."
            )));
        }

        let from = from_id.map(|id| self.catalog.library(id)).transpose()?;
        let mut steps: Vec<Step> = Vec::new();
        let mut count = 0;
        if let Some(from) = &from {
            // What an import has yet to put away is a file of the library it came to.
            self.settle_old().map_err(said)?;
            let (from_root, to_root) = (self.catalog.library_path(from), self.catalog.library_path(&to));
            let step = |source: &Path, target: &Path| -> LifecycleResult<Step> {
                let from = Spot::of(from.id, &from_root, source).map_err(said)?;
                Ok(Step::new(from, Spot::of(to.id, &to_root, target).map_err(said)?))
            };
            for (source, target) in self.plan_move(title_id, from.id, &from_root, &to_root, &to.name)? {
                steps.push(step(&source, &target)?);
            }
            count = steps.len();
            // Kept versions (.alphareign-versions/<file>-<profile>) go along.
            let version_folders: Vec<String> = {
                let conn = self.db.read()?;
                let mut stmt = conn.prepare(
                    "SELECT DISTINCT folder FROM media_version
                      WHERE folder IS NOT NULL
                        AND media_file_id IN (SELECT id FROM media_file WHERE item_id IN (SELECT id FROM item WHERE title_id = ?1))",
                )?;
                stmt.query_map([title_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
            };
            for folder in version_folders.iter().filter(|folder| folder.starts_with(VERSIONS_FOLDER)) {
                if let (Some(source), Some(target)) = (inside(&from_root, folder), inside(&to_root, folder))
                    && source.exists()
                    && source != target
                {
                    steps.push(step(&source, &target)?);
                }
            }
        }
        // All of it is in one library, at every moment, also after a stop.
        let known = |tx: &rusqlite::Transaction<'_>| {
            tx.execute("UPDATE title SET library_id = ?1 WHERE id = ?2", params![to.id, title_id])?;
            // The rows of files that were deleted earlier go too: they are the title's history.
            tx.execute(
                "UPDATE media_file SET library_id = ?1 WHERE item_id IN (SELECT id FROM item WHERE title_id = ?2)",
                params![to.id, title_id],
            )?;
            tx.execute(
                "UPDATE media_version SET library_id = ?1
                  WHERE media_file_id IN (SELECT id FROM media_file WHERE item_id IN (SELECT id FROM item WHERE title_id = ?2))",
                params![to.id, title_id],
            )?;
            Ok(())
        };
        if steps.is_empty() {
            self.db.write_through(known)?;
        } else {
            self.together(steps, true, &|_| Ok(()), known).map_err(|error| match error {
                ImportError::Io(error) => LifecycleError::Invalid(format!(
                    "{name} could not be moved to {}: {error}. Nothing was changed.",
                    to.name
                )),
                other => said(other),
            })?;
        }
        let from_name = from.as_ref().map_or("no library", |library| library.name.as_str());
        self.lifecycle.record(
            "moved",
            Some(title_id),
            None,
            Some(by_user),
            &format!("Moved {name} from {from_name} to {}", to.name),
        )?;
        // The media servers look at both folders again.
        if let Some(from) = &from {
            self.jobs.enqueue(JOB_LIBRARY_CHANGED, json!({"libraryId": from.id, "titleId": title_id}), 5)?;
        }
        self.jobs.enqueue(JOB_LIBRARY_CHANGED, json!({"libraryId": to.id, "titleId": title_id}), 5)?;
        // The new library may keep more ahead, or keep everything.
        self.lifecycle.top_up_all(Some(title_id))?;
        Ok(count)
    }

    /// What has to be renamed to take a title's files from one library folder to another:
    /// pairs of (from, to). The title's own folder goes as a whole, with everything in it, when
    /// no other title has files there and the new library has no folder of that name. Otherwise
    /// each file goes by itself, with its subtitle files. An error when a file is in the way.
    fn plan_move(
        &self,
        title_id: i64,
        from_library: i64,
        from_root: &Path,
        to_root: &Path,
        to_name: &str,
    ) -> LifecycleResult<Vec<(PathBuf, PathBuf)>> {
        let (own, others): (Vec<String>, Vec<String>) = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT DISTINCT f.path, i.title_id = ?1 FROM media_file f JOIN item i ON i.id = f.item_id
                  WHERE f.library_id = ?2 AND f.deleted_at IS NULL",
            )?;
            let rows: Vec<(String, bool)> = stmt
                .query_map(params![title_id, from_library], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let (own, others): (Vec<_>, Vec<_>) = rows.into_iter().partition(|(_, mine)| *mine);
            (own.into_iter().map(|(path, _)| path).collect(), others.into_iter().map(|(path, _)| path).collect())
        };
        let top = |path: &str| path.split('/').next().unwrap_or(path).to_string();
        let mut plan: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut folders_done: Vec<String> = Vec::new();
        for relative in &own {
            let folder = top(relative);
            let in_folder = relative.contains('/');
            if in_folder && folders_done.contains(&folder) {
                continue;
            }
            let (Some(source), Some(target)) = (inside(from_root, relative), inside(to_root, relative)) else {
                continue;
            };
            let shared = others.iter().any(|other| other.contains('/') && top(other) == folder);
            if in_folder
                && !shared
                && let (Some(source_folder), Some(target_folder)) =
                    (inside(from_root, &folder), inside(to_root, &folder))
                && source_folder.is_dir()
                && !target_folder.exists()
            {
                folders_done.push(folder);
                plan.push((source_folder, target_folder));
                continue;
            }
            // A file that is gone from disk has nothing to move; the hourly check will notice it.
            if !source.exists() {
                continue;
            }
            let Some(target_folder) = target.parent() else { continue };
            for file in std::iter::once(source.clone()).chain(ar_catalog::subtitle_siblings(&source)) {
                let Some(file_name) = file.file_name() else { continue };
                let target = target_folder.join(file_name);
                if target.exists() {
                    return Err(LifecycleError::Invalid(format!(
                        "{to_name} already has a file at {}. Move or remove that file first.",
                        target.display()
                    )));
                }
                plan.push((file, target));
            }
        }
        Ok(plan)
    }
}
