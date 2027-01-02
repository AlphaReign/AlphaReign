//! "Rename to the current naming": move a title's folder and files on disk to the names
//! AlphaReign gives them now, and update the records.
//!
//! Never automatic. A plan is shown first (old name, new name, and what would be skipped);
//! applying it does each step on its own, so a step that cannot be done is reported and the
//! others still happen. Nothing is deleted and nothing is overwritten: a step whose new name is
//! taken on disk, or by another file of the plan, is skipped. Movies and episodes only: an
//! album keeps the names of its tracks.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use ar_db::rusqlite::{self, params};
use ar_lifecycle::JOB_LIBRARY_CHANGED;
use serde::Serialize;
use serde_json::json;

use crate::moves::{Spot, Step};
use crate::{ImportError, ImportResult, Importer, folder_name, library_name};

/// One move of a plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RenameStep {
    /// "folder" for the title's folder, with everything in it; "file" for one video.
    pub kind: &'static str,
    /// Paths inside the library folder.
    pub from: String,
    pub to: String,
    /// Why it would be skipped, when it would.
    pub problem: Option<String>,
}

/// What renaming a title would do.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RenamePlan {
    pub title_id: i64,
    pub title_name: String,
    pub steps: Vec<RenameStep>,
}

impl RenamePlan {
    /// Where a file of the title is once the plan is carried out, and why it does not get its name, when it does not.
    pub fn path_after(&self, path: &str) -> (String, Option<&str>) {
        let mut now = path.to_string();
        for step in &self.steps {
            if step.kind == "folder" {
                if step.problem.is_none()
                    && let Some(rest) = path.strip_prefix(&step.from).filter(|rest| rest.starts_with('/'))
                {
                    now = format!("{}{rest}", step.to);
                }
            } else if step.from == now {
                return match &step.problem {
                    Some(why) => (now, Some(why)),
                    None => (step.to.clone(), None),
                };
            }
        }
        (now, None)
    }
}

/// What renaming a title did.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RenameReport {
    pub done: Vec<RenameStep>,
    /// Steps not done, each with its reason.
    pub skipped: Vec<RenameStep>,
}

/// A live file of the title, with what names it.
struct LiveFile {
    path: String,
    quality: Option<String>,
    /// (season, episode, name) of each episode it holds; empty for a movie.
    episodes: Vec<(i64, i64, Option<String>)>,
}

impl Importer {
    /// The folder a title gets in a library, and the name of each of its files there that are now in the library `from`.
    /// Nothing is looked at on the disk.
    pub fn names_in(
        &self,
        title_id: i64,
        from: i64,
        library: &ar_catalog::Library,
    ) -> ImportResult<(String, HashMap<String, String>)> {
        let title = self.catalog.title(title_id)?;
        let folder = folder_name(&title.name, title.year);
        let mut names = HashMap::new();
        for mut file in self.live_files(title_id, Some(from))?.unwrap_or_default() {
            file.episodes.sort();
            let extension = extension_of(&file.path);
            let (base, name) =
                library_name(&folder, library.season_folders, &file.episodes, file.quality.as_deref(), &extension);
            names.insert(file.path, format!("{base}/{name}"));
        }
        Ok((folder, names))
    }

    /// `library`: only the files in it.
    fn live_files(&self, title_id: i64, library: Option<i64>) -> ImportResult<Option<Vec<LiveFile>>> {
        // (path, quality, item kind, season, episode, episode name)
        type Row = (String, Option<String>, String, Option<i64>, Option<i64>, Option<String>);
        let rows: Vec<Row> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT f.path, f.quality, i.kind, i.season_number, i.episode_number, i.name
                   FROM media_file f JOIN item i ON i.id = f.item_id
                  WHERE i.title_id = ?1 AND (?2 IS NULL OR f.library_id = ?2) AND f.deleted_at IS NULL
                  ORDER BY f.path, i.season_number, i.episode_number",
            )?;
            stmt.query_map(params![title_id, library], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
            })?
            .collect::<rusqlite::Result<_>>()?
        };
        if rows.iter().any(|row| !matches!(row.2.as_str(), "movie" | "episode")) {
            return Ok(None);
        }
        let mut files: BTreeMap<String, LiveFile> = BTreeMap::new();
        for (path, quality, kind, season, episode, name) in rows {
            let file = files.entry(path.clone()).or_insert(LiveFile { path, quality: None, episodes: Vec::new() });
            file.quality = file.quality.take().or(quality);
            if kind == "episode"
                && let (Some(season), Some(episode)) = (season, episode)
            {
                file.episodes.push((season, episode, name));
            }
        }
        Ok(Some(files.into_values().collect()))
    }

    /// What renaming a title to the current naming would do: the folder first, then each file.
    pub fn rename_plan(&self, title_id: i64) -> ImportResult<RenamePlan> {
        let title = self.catalog.title(title_id)?;
        let mut plan = RenamePlan { title_id, title_name: title.name.clone(), steps: Vec::new() };
        // What is left alone until its takeover keeps its names.
        if ar_db::hands_off::title(&self.db, title_id)?.is_some() {
            return Ok(plan);
        }
        let Some(library_id) = title.library_id else { return Ok(plan) };
        let library = self.catalog.library(library_id)?;
        let root = self.catalog.library_path(&library);
        let Some(files) = self.live_files(title_id, None)? else { return Ok(plan) };
        let new_folder = folder_name(&title.name, title.year);

        // The title's folder moves as a whole (extras and pictures along) when the new name is
        // free. Files in another folder, or when the new folder exists already, move one by one.
        let mut old_folders: Vec<String> = Vec::new();
        for file in &files {
            if let Some((top, _)) = file.path.split_once('/')
                && top != new_folder
                && !old_folders.iter().any(|f| f == top)
            {
                old_folders.push(top.to_string());
            }
        }
        let mut moved_folder: Option<String> = None;
        // A folder that also holds another title's files is never moved as a whole.
        let shared = |folder: &str| -> ImportResult<bool> {
            // Every path in the folder is between these two, as "0" comes right after "/". An index finds them.
            let (from, to) = (format!("{folder}/"), format!("{folder}0"));
            Ok(self.db.read()?.query_row(
                "SELECT EXISTS(SELECT 1 FROM media_file f JOIN item i ON i.id = f.item_id
                  WHERE f.library_id = ?1 AND f.deleted_at IS NULL AND f.path >= ?2 AND f.path < ?4 AND i.title_id != ?3)",
                params![library.id, from, title_id, to],
                |r| r.get(0),
            )?)
        };
        if let Some(first) = old_folders.first()
            && !shared(first)?
        {
            if !root.join(&new_folder).exists() {
                plan.steps.push(RenameStep {
                    kind: "folder",
                    from: first.clone(),
                    to: new_folder.clone(),
                    problem: None,
                });
                moved_folder = Some(first.clone());
            } else if old_folders.len() == 1 && same_entry(&root.join(first), &root.join(&new_folder)) {
                // Only the letter case differs, on a disk that does not tell case apart.
                plan.steps.push(RenameStep {
                    kind: "folder",
                    from: first.clone(),
                    to: new_folder.clone(),
                    problem: None,
                });
                moved_folder = Some(first.clone());
            }
        }

        let mut targets: HashSet<String> = HashSet::new();
        for file in &files {
            // Where the file is once the folder has moved.
            let now = match (&moved_folder, file.path.split_once('/')) {
                (Some(old), Some((top, rest))) if top == old => format!("{new_folder}/{rest}"),
                _ => file.path.clone(),
            };
            let extension = extension_of(&file.path);
            let mut episodes = file.episodes.clone();
            episodes.sort();
            let (base, name) =
                library_name(&new_folder, library.season_folders, &episodes, file.quality.as_deref(), &extension);
            let wanted = format!("{base}/{name}");
            if wanted == now {
                continue;
            }
            let problem = if !targets.insert(wanted.to_lowercase()) {
                Some("Another file of this title would get the same name.".to_string())
            } else if root.join(&wanted).exists() && !same_entry(&root.join(&now), &root.join(&wanted)) {
                Some("A file with the new name is there already.".to_string())
            } else {
                None
            };
            plan.steps.push(RenameStep { kind: "file", from: now, to: wanted, problem });
        }
        Ok(plan)
    }

    /// The titles of a library that renaming would change, each with its plan.
    pub fn rename_plans_of_library(&self, library_id: i64) -> ImportResult<Vec<RenamePlan>> {
        let titles: Vec<i64> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT DISTINCT t.id FROM title t JOIN item i ON i.title_id = t.id JOIN media_file f ON f.item_id = i.id
                  WHERE t.library_id = ?1 AND f.deleted_at IS NULL ORDER BY t.sort_name",
            )?;
            stmt.query_map([library_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        let mut plans = Vec::new();
        for title in titles {
            let plan = self.rename_plan(title)?;
            if !plan.steps.is_empty() {
                plans.push(plan);
            }
        }
        Ok(plans)
    }

    /// Rename a title's folder and files as [`Self::rename_plan`] says, now. Each step goes on its
    /// own; a step with a problem, or one that fails, is reported and left.
    pub fn rename_apply(&self, title_id: i64) -> ImportResult<RenameReport> {
        let plan = self.rename_plan(title_id)?;
        let mut report = RenameReport::default();
        if plan.steps.is_empty() {
            return Ok(report);
        }
        let title = self.catalog.title(title_id)?;
        let library = self.catalog.library(title.library_id.ok_or(ImportError::NotFound("The title's library"))?)?;
        let root = self.catalog.library_path(&library);
        let mut old_folders: Vec<String> = Vec::new();
        for step in plan.steps {
            if step.problem.is_some() {
                report.skipped.push(step);
                continue;
            }
            let outcome = match step.kind {
                "folder" => self.rename_folder(&root, library.id, title_id, &step.from, &step.to),
                _ => self.rename_file(&root, library.id, title_id, &step.from, &step.to).inspect(|()| {
                    if let Some((top, _)) = step.from.split_once('/')
                        && !old_folders.iter().any(|f| f == top)
                    {
                        old_folders.push(top.to_string());
                    }
                }),
            };
            match outcome {
                Ok(()) => {
                    tracing::info!(from = %step.from, to = %step.to, "renamed to the current naming");
                    report.done.push(step);
                }
                Err(why) => report.skipped.push(RenameStep { problem: Some(why), ..step }),
            }
        }
        // Folders the files left behind, when nothing else is in them. Ones a person had made a
        // short while ago, to put files in, stay.
        if !self.lifecycle.keeps_empty_folders(title_id)? {
            for folder in old_folders {
                remove_empty_folders(&root.join(folder));
            }
        }
        if !report.done.is_empty() {
            self.jobs
                .enqueue(JOB_LIBRARY_CHANGED, json!({"libraryId": library.id, "titleId": title_id}), 15)
                .map_err(ImportError::Db)?;
        }
        Ok(report)
    }

    fn rename_folder(&self, root: &Path, library_id: i64, title_id: i64, from: &str, to: &str) -> Result<(), String> {
        let (old, new) = (root.join(from), root.join(to));
        if !old.is_dir() {
            return Err("The folder is not on disk.".into());
        }
        if new.exists() && !same_entry(&old, &new) {
            return Err("A folder with the new name is there already.".into());
        }
        let step = Step::new(Spot::inside(library_id, root, from), Spot::inside(library_id, root, to));
        self.together(vec![step], false, &|_| Ok(()), |tx| {
            tx.execute(
                "UPDATE media_file SET path = ?1 || substr(path, length(?3) + 1)
                  WHERE library_id = ?2 AND deleted_at IS NULL AND substr(path, 1, length(?3)) = ?3
                    AND item_id IN (SELECT id FROM item WHERE title_id = ?4)",
                params![format!("{to}/"), library_id, format!("{from}/"), title_id],
            )
            .map(drop)
        })
        .map_err(|e| format!("The folder could not be renamed: {e}"))
    }

    fn rename_file(&self, root: &Path, library_id: i64, title_id: i64, from: &str, to: &str) -> Result<(), String> {
        let (old, new) = (root.join(from), root.join(to));
        if !old.is_file() {
            return Err("The file is not on disk.".into());
        }
        if new.exists() && !same_entry(&old, &new) {
            return Err("A file with the new name is there already.".into());
        }
        // Subtitles beside the video keep their endings (".en.srt") under the new name.
        let video = Step::new(Spot::inside(library_id, root, from), Spot::inside(library_id, root, to));
        let mut steps = video.subtitles();
        steps.insert(0, video);
        // Folders a person had made a short while ago, to put files in, stay.
        let tidies = !self.lifecycle.keeps_empty_folders(title_id).map_err(|e| e.to_string())?;
        self.together(steps, tidies, &|_| Ok(()), |tx| {
            tx.execute(
                "UPDATE media_file SET path = ?1 WHERE library_id = ?2 AND path = ?3 AND deleted_at IS NULL
                    AND item_id IN (SELECT id FROM item WHERE title_id = ?4)",
                params![to, library_id, from, title_id],
            )
            .map(drop)
        })
        .map_err(|e| format!("The file could not be renamed: {e}"))
    }
}

fn extension_of(path: &str) -> String {
    Path::new(path).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_else(|| "mkv".into())
}

/// Whether two paths are the same thing on disk: on a disk that does not tell case apart,
/// "Show - A" and "show - a" are one folder.
pub(crate) fn same_entry(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Remove `folder` and every folder inside it that holds nothing, deepest first.
fn remove_empty_folders(folder: &Path) {
    if let Ok(entries) = std::fs::read_dir(folder) {
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                remove_empty_folders(&entry.path());
            }
        }
    }
    let _ = std::fs::remove_dir(folder);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ar_catalog::Catalog;
    use ar_db::{Db, Settings};
    use ar_jobs::Jobs;
    use ar_lifecycle::Lifecycle;

    #[test]
    fn renaming_a_non_ascii_title_folder_preserves_subpaths() {
        let dir = std::env::temp_dir().join(format!("ar-rename-utf8-{}-{}", std::process::id(), ar_db::now()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open_temp().unwrap();
        let settings = Settings::load(db.clone()).unwrap();
        let jobs = Jobs::new(db.clone(), 1);
        let catalog = Catalog::new(db.clone(), settings.clone(), &dir);
        let lifecycle = Lifecycle::new(db.clone(), settings, jobs.clone(), catalog.clone());
        let importer = Importer::new(db.clone(), jobs, catalog.clone(), lifecycle);
        let profile_id = catalog.quality_profiles().unwrap()[0].id;
        let lib = catalog.create_library("Series", "series", "keep", profile_id).unwrap();
        let root = catalog.library_path(&lib);
        let old_dir = root.join("Shōgun").join("Season 01");
        std::fs::create_dir_all(&old_dir).unwrap();
        let old_video = old_dir.join("Shōgun - S01E01 - Anjin WEB-1080p.mkv");
        std::fs::write(&old_video, b"video").unwrap();

        let (title_id, item_id) = {
            let conn = db.write();
            conn.execute(
                "INSERT INTO title (kind, name, sort_name, year, library_id, added_at)
                 VALUES ('series', 'Shōgun', 'shogun', 2024, ?1, 1)",
                [lib.id],
            )
            .unwrap();
            let tid = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO item (title_id, kind, season_number, episode_number, name, state, state_changed_at)
                 VALUES (?1, 'episode', 1, 1, 'Anjin', 'on_disk', 1)",
                [tid],
            )
            .unwrap();
            let iid = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO media_file (item_id, library_id, path, size_bytes, quality, added_at)
                 VALUES (?1, ?2, 'Shōgun/Season 01/Shōgun - S01E01 - Anjin WEB-1080p.mkv', 5, 'WEB-1080p', 1)",
                params![iid, lib.id],
            )
            .unwrap();
            (tid, iid)
        };

        let report = importer.rename_apply(title_id).unwrap();
        assert!(report.skipped.is_empty(), "{:?}", report.skipped);
        let stored: String = db
            .read()
            .unwrap()
            .query_row("SELECT path FROM media_file WHERE item_id = ?1", [item_id], |r| r.get(0))
            .unwrap();
        assert_eq!(stored, "Shōgun (2024)/Season 01/Shōgun (2024) - S01E01 - Anjin WEB-1080p.mkv");
        assert!(root.join(&stored).is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
