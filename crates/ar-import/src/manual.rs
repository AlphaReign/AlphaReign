//! Files a person copied into a title's folder by hand, put on its episodes or its movie.
//!
//! First a look at what is there: every video in the title's folder (any sub-folder, any name)
//! that AlphaReign does not know yet, each with a best guess of its episode and how the guess
//! was made. Then the import of the person's choices: each file is read, named and moved as a
//! download would be, one by one, so that one that fails leaves the others in. A file that is
//! replaced is not deleted then: it is kept in [`REPLACED_FOLDER`], in a folder named for the day it
//! was moved there, and [`clear_replaced`] removes it once it has been there [`KEEP_REPLACED_DAYS`] days.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use ar_db::rusqlite::{self, params};
use ar_lifecycle::{ItemState, JOB_LIBRARY_CHANGED};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{
    ImportError, ImportResult, Importer, Named, Place, REPLACED_FOLDER, episodes_named, facts, folder_name, walk,
};

/// Video files smaller than this are left out of the list: thumbnails and broken pieces.
const MIN_LISTED_BYTES: u64 = 1024 * 1024;
const VIDEO_EXTENSIONS: &[&str] = &["mkv", "mp4", "m4v", "avi", "mov", "wmv", "ts", "m2ts", "webm", "mpg", "mpeg"];

/// What a look through a title's folders found.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManualScan {
    /// Where to copy files for this title: its folder in the library, in full.
    pub folder: String,
    /// Every folder that was looked through, in full: the one above, and any other the title's
    /// files are in already.
    pub folders: Vec<String>,
    /// The folders its files go in, inside the library, and whether each is there.
    pub title_folders: crate::folders::TitleFolders,
    pub files: Vec<ManualFile>,
}

/// One video file AlphaReign does not know yet, with its best guess.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManualFile {
    /// Its path inside the library folder: what the import is told.
    pub path: String,
    /// Its path inside the title's folder, to show.
    pub name: String,
    pub size_bytes: u64,
    /// Read from the file itself, and its name for the source.
    pub quality: Option<String>,
    /// Why it cannot be played, when it cannot be read as a video.
    pub unreadable: Option<String>,
    /// The items it holds, best guess: none, one, or several for a file of two episodes.
    pub guess: Vec<i64>,
    /// How the guess was made: "name" (season and episode in the name), "number" (the number from
    /// the first episode, or another ordering), "folder" (a number in the name and a season folder),
    /// "order" (the name says nothing; next in line), or "none".
    pub how: &'static str,
    /// What the name says when it names no episode the title has: "S03E14 is not in the series".
    pub note: Option<String>,
    /// Subtitle files beside it with the same name, which go along.
    pub subtitles: usize,
}

/// What the person chose for one file.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManualChoice {
    pub path: String,
    pub item_ids: Vec<i64>,
    /// Replace the file an item has already. Without it, such a file is left out.
    #[serde(default)]
    pub replace: bool,
}

/// How the import of one file went.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManualOutcome {
    pub path: String,
    pub imported: bool,
    /// What was done, or why not.
    pub message: String,
    /// Its new path inside the library folder.
    pub placed_as: Option<String>,
    /// Downloads to stop now, since their items have this file: for the caller, which knows the
    /// downloaders. Only when the person agreed.
    pub stop_downloads: Vec<i64>,
}

/// An item of the title, as the guesses and the import need it.
#[derive(Debug, Clone)]
struct Episode {
    id: i64,
    kind: String,
    season: Option<i64>,
    episode: Option<i64>,
    absolute: Option<i64>,
    alt: Option<(i64, i64)>,
    state: String,
    /// The quality of its file on disk, when it has one.
    file: Option<Option<String>>,
}

impl Episode {
    fn label(&self) -> String {
        match (self.kind.as_str(), self.season, self.episode) {
            ("episode", Some(season), Some(episode)) => format!("S{season:02}E{episode:02}"),
            _ => "The movie".into(),
        }
    }
}

impl Importer {
    fn title_episodes(&self, title_id: i64) -> ImportResult<Vec<Episode>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT i.id, i.kind, i.season_number, i.episode_number, i.absolute_number, i.alt_season, i.alt_episode,
                    i.state, EXISTS(SELECT 1 FROM media_file f WHERE f.item_id = i.id AND f.deleted_at IS NULL),
                    (SELECT f.quality FROM media_file f WHERE f.item_id = i.id AND f.deleted_at IS NULL ORDER BY f.id DESC LIMIT 1)
               FROM item i WHERE i.title_id = ?1 AND i.kind IN ('movie', 'episode')
              ORDER BY i.season_number = 0, i.season_number, i.episode_number, i.id",
        )?;
        let rows = stmt.query_map([title_id], |r| {
            let alt: (Option<i64>, Option<i64>) = (r.get(5)?, r.get(6)?);
            let has_file: bool = r.get(8)?;
            Ok(Episode {
                id: r.get(0)?,
                kind: r.get(1)?,
                season: r.get(2)?,
                episode: r.get(3)?,
                absolute: r.get(4)?,
                alt: alt.0.zip(alt.1),
                state: r.get(7)?,
                file: if has_file { Some(r.get(9)?) } else { None },
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The folders of a title in its library: the one AlphaReign names it, then every other one
    /// its files are in already. Paths inside the library folder.
    fn title_folders(&self, title: &ar_catalog::TitleDetail) -> ImportResult<Vec<String>> {
        let mut folders = vec![self.title_folder(title.id, &title.name, title.year)?];
        let named = folder_name(&title.name, title.year);
        if !folders.contains(&named) {
            folders.push(named);
        }
        for file in title.files.iter().filter(|f| f.deleted_at.is_none()) {
            if let Some((top, _)) = file.path.split_once('/')
                && !folders.iter().any(|f| f == top)
            {
                folders.push(top.to_string());
            }
        }
        Ok(folders)
    }

    /// Every video in a title's folders that AlphaReign does not know, with a best guess of what
    /// it is. Nothing is moved.
    pub async fn manual_scan(&self, title_id: i64) -> ImportResult<ManualScan> {
        let title = self.catalog.title(title_id)?;
        let library = self.catalog.library(title.library_id.ok_or(ImportError::NotFound("The title's library"))?)?;
        let root = self.catalog.library_path(&library);
        let folders = self.title_folders(&title)?;
        let known: HashSet<String> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare("SELECT path FROM media_file WHERE library_id = ?1 AND deleted_at IS NULL")?;
            stmt.query_map([library.id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        let episodes = self.title_episodes(title_id)?;
        let anime = library.kind == "anime";
        let mut names = vec![title.name.clone()];
        names.extend(title.original_name.clone());
        names.extend(title.aliases.iter().cloned());

        let mut files = Vec::new();
        for folder in &folders {
            let mut found = Vec::new();
            walk(&root.join(folder), 0, &mut found);
            found.sort();
            for path in found {
                let Some(relative) = relative_inside(&root, &path) else { continue };
                if known.contains(&relative) || !is_video(&path) || relative.split('/').any(|p| p == REPLACED_FOLDER) {
                    continue;
                }
                let size_bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                let file_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                if size_bytes < MIN_LISTED_BYTES || file_name.to_lowercase().contains("sample") {
                    continue;
                }
                let (unreadable, quality) = match (self.check_video)(path.clone()).await {
                    facts::VideoCheck::Unreadable(why) => (Some(why), None),
                    _ => {
                        let quality = (self.read_facts)(path.clone())
                            .await
                            .and_then(|facts| facts::quality_from_facts(&facts, &file_name));
                        (None, quality)
                    }
                };
                let name = relative.strip_prefix(&format!("{folder}/")).unwrap_or(&relative).to_string();
                let (guess, how, note) = guess_episode(&name, &episodes, anime, &names);
                let subtitles = ar_catalog::downloaded_subtitles(&path, false).len();
                files.push(ManualFile {
                    path: relative,
                    name,
                    size_bytes,
                    quality,
                    unreadable,
                    guess,
                    how,
                    note,
                    subtitles,
                });
            }
        }
        fill_in_order(&mut files, &episodes);
        Ok(ManualScan {
            folder: root.join(&folders[0]).display().to_string(),
            folders: folders.iter().map(|f| root.join(f).display().to_string()).collect(),
            title_folders: self.folders_of_title(title_id)?,
            files,
        })
    }

    /// Import the files as chosen: each is read, named as the library names files, moved into
    /// its season folder (made when missing) with its subtitles, and recorded for its items,
    /// which are then on disk. Each file goes on its own: one that cannot go in is told with its
    /// reason, and the others still go in. An item with a file already keeps it unless `replace`
    /// says otherwise; a replaced file is kept in [`REPLACED_FOLDER`]. An item whose download
    /// is on its way is left out unless `stop_downloads`; then the outcome names the downloads
    /// to stop.
    pub async fn manual_import(
        &self,
        title_id: i64,
        choices: &[ManualChoice],
        stop_downloads: bool,
        by_user: Option<i64>,
    ) -> ImportResult<Vec<ManualOutcome>> {
        let title = self.catalog.title(title_id)?;
        let library = self.catalog.library(title.library_id.ok_or(ImportError::NotFound("The title's library"))?)?;
        let root = self.catalog.library_path(&library);
        let folders = self.title_folders(&title)?;
        let mut taken: HashSet<i64> = HashSet::new();
        let mut outcomes = Vec::new();
        for choice in choices {
            let outcome =
                match self.manual_one(&title, &library, &root, &folders, choice, stop_downloads, &taken, by_user).await
                {
                    Ok((placed_as, message, stop)) => {
                        taken.extend(choice.item_ids.iter().copied());
                        ManualOutcome {
                            path: choice.path.clone(),
                            imported: true,
                            message,
                            placed_as: Some(placed_as),
                            stop_downloads: stop,
                        }
                    }
                    Err(why) => ManualOutcome {
                        path: choice.path.clone(),
                        imported: false,
                        message: why,
                        placed_as: None,
                        stop_downloads: Vec::new(),
                    },
                };
            outcomes.push(outcome);
        }
        if outcomes.iter().any(|o| o.imported) {
            self.jobs
                .enqueue(JOB_LIBRARY_CHANGED, json!({"libraryId": library.id, "titleId": title_id}), 15)
                .map_err(ImportError::Db)?;
        }
        Ok(outcomes)
    }

    /// One file of [`Self::manual_import`]: its new path, what was done, and the downloads to
    /// stop; or why it was left out.
    #[allow(clippy::too_many_arguments)]
    async fn manual_one(
        &self,
        title: &ar_catalog::TitleDetail,
        library: &ar_catalog::Library,
        root: &Path,
        folders: &[String],
        choice: &ManualChoice,
        stop_downloads: bool,
        taken: &HashSet<i64>,
        by_user: Option<i64>,
    ) -> Result<(String, String, Vec<i64>), String> {
        let fail = |e: ImportError| e.to_string();
        let relative = choice.path.trim().trim_start_matches('/');
        let source = inside(root, relative)
            .filter(|_| folders.iter().any(|f| relative.starts_with(&format!("{f}/"))))
            .filter(|_| !relative.split('/').any(|p| p == REPLACED_FOLDER))
            .filter(|p| p.is_file())
            .ok_or("The file is not in the title's folder any more.")?;
        let known: bool = self
            .db
            .read()
            .map_err(|e| e.to_string())?
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM media_file WHERE library_id = ?1 AND path = ?2 AND deleted_at IS NULL)",
                params![library.id, relative],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if known {
            return Err("AlphaReign knows this file already.".into());
        }
        if choice.item_ids.is_empty() {
            return Err("No episode was chosen for it.".into());
        }
        let episodes = self.title_episodes(title.id).map_err(fail)?;
        let mut chosen: Vec<&Episode> = Vec::new();
        for id in &choice.item_ids {
            let episode = episodes.iter().find(|e| e.id == *id).ok_or("That episode is not one of this title's.")?;
            if taken.contains(id) {
                return Err(format!("Another file in this import is for {} already.", episode.label()));
            }
            if episode.file.is_some() && !choice.replace {
                return Err(format!("{} has a file already, and it was kept.", episode.label()));
            }
            if episode.state == "downloading" && !stop_downloads {
                return Err(format!(
                    "{} has a download on its way. Choose to stop it, or import this file later.",
                    episode.label()
                ));
            }
            chosen.push(episode);
        }

        if self.nobody_watches(&choice.item_ids).is_err() {
            return Err("Somebody is watching the file that is there. Import this one later.".into());
        }
        let file_name = source.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if let facts::VideoCheck::Unreadable(why) = (self.check_video)(source.clone()).await {
            return Err(format!("It cannot be read as a video: {why}."));
        }
        let quality = (self.read_facts)(source.clone())
            .await
            .and_then(|facts| facts::quality_from_facts(&facts, &file_name))
            .or_else(|| {
                let parsed = ar_parser::parse_episode(&file_name)
                    .map(|p| p.release)
                    .or_else(|| ar_parser::parse_movie(&file_name));
                parsed.map(|p| p.quality.to_string()).filter(|q| q != "Unknown")
            });
        let place = Place {
            title_name: folders[0].clone(),
            library_id: library.id,
            library_root: root.to_path_buf(),
            release_name: file_name.clone(),
            quality,
            release_group: ar_parser::parse_episode(&file_name).and_then(|p| p.release.release_group),
            keep_source: false,
            only_video: false,
            season_folders: library.season_folders,
            unjudged: false,
            keep_replaced: Some(root.join(REPLACED_FOLDER).join(day_name(ar_db::now()))),
        };
        let (placed_as, _, new_name) = self.place_file(&place, &source, &choice.item_ids).await.map_err(fail)?;

        // The items are on disk now; a download on its way for one of them is to be stopped.
        let mut stop = Vec::new();
        for episode in &chosen {
            self.db
                .write()
                .execute("UPDATE item SET pack_download_id = NULL WHERE id = ?1", [episode.id])
                .map_err(|e| e.to_string())?;
            let state = self.lifecycle.item_state(episode.id).map_err(|e| e.to_string())?;
            if !matches!(state, ItemState::OnDisk | ItemState::Watched) && state.can_become(ItemState::OnDisk) {
                self.lifecycle.transition(episode.id, ItemState::OnDisk, None).map_err(|e| e.to_string())?;
            }
            if episode.state == "downloading" {
                let conn = self.db.read().map_err(|e| e.to_string())?;
                let mut stmt = conn
                    .prepare(
                        "SELECT id FROM download WHERE item_id = ?1 AND state NOT IN ('imported', 'failed', 'cancelled')",
                    )
                    .map_err(|e| e.to_string())?;
                let ids = stmt
                    .query_map([episode.id], |r| r.get::<_, i64>(0))
                    .and_then(Iterator::collect::<rusqlite::Result<Vec<i64>>>)
                    .map_err(|e| e.to_string())?;
                stop.extend(ids);
            }
        }
        let message = format!("Imported as {new_name}");
        let _ = self.lifecycle.record(
            "imported",
            Some(title.id),
            chosen.first().map(|e| e.id),
            by_user,
            &format!("Imported {file_name} by hand as {new_name}"),
        );
        Ok((placed_as, message, stop))
    }
}

fn is_video(path: &Path) -> bool {
    path.extension().is_some_and(|e| VIDEO_EXTENSIONS.contains(&e.to_string_lossy().to_lowercase().as_str()))
}

/// `path` inside `root`, with forward slashes.
fn relative_inside(root: &Path, path: &Path) -> Option<String> {
    let inside = path.strip_prefix(root).ok()?;
    Some(inside.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/"))
}

/// `relative` under `root`, when it stays inside it.
pub(crate) fn inside(root: &Path, relative: &str) -> Option<PathBuf> {
    let mut path = root.to_path_buf();
    for part in Path::new(relative).components() {
        match part {
            std::path::Component::Normal(name) => path.push(name),
            std::path::Component::CurDir => {}
            _ => return None,
        }
    }
    (path != root).then_some(path)
}

// "Season 2", "Season 02", "S2", "Specials".
fn season_of_folder(folder: &str) -> Option<i64> {
    let lower = folder.trim().to_lowercase();
    if lower == "specials" || lower == "extras" {
        return Some(0);
    }
    let number = lower.strip_prefix("season").or_else(|| lower.strip_prefix('s'))?;
    number.trim_matches([' ', '.', '_', '-']).parse().ok()
}

/// The one number in a name that says nothing else: "05.mkv", "Episode 05", "Made Up Show 05".
fn lone_number(stem: &str) -> Option<i64> {
    let numbers: Vec<&str> =
        stem.split(|c: char| !c.is_ascii_digit()).filter(|n| !n.is_empty() && n.len() <= 3).collect();
    match numbers.as_slice() {
        [one] => one.parse().ok(),
        _ => None,
    }
}

/// The best guess for one file, named `name` inside the title's folder: the items it holds,
/// how the guess was made, and a note when its name says an episode the title does not have.
fn guess_episode(
    name: &str,
    episodes: &[Episode],
    anime: bool,
    names: &[String],
) -> (Vec<i64>, &'static str, Option<String>) {
    let file_name = name.rsplit('/').next().unwrap_or(name);
    let stem = file_name.rsplit_once('.').map(|(s, _)| s).unwrap_or(file_name);
    let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let in_season = |season: i64, numbers: &[i64]| -> Vec<i64> {
        // In the numbering releases use when the series has one, else TMDB's; then the other.
        let by_alt: Vec<i64> = episodes
            .iter()
            .filter(|e| e.alt.is_some_and(|(s, n)| s == season && numbers.contains(&n)))
            .map(|e| e.id)
            .collect();
        let by_own: Vec<i64> = episodes
            .iter()
            .filter(|e| {
                e.kind == "episode" && e.season == Some(season) && e.episode.is_some_and(|n| numbers.contains(&n))
            })
            .map(|e| e.id)
            .collect();
        let release_numbering = episodes.iter().any(|e| e.alt.is_some());
        if release_numbering && !by_alt.is_empty() {
            by_alt
        } else if !by_own.is_empty() {
            by_own
        } else {
            by_alt
        }
    };
    let from_first = |numbers: &[i64]| -> Vec<i64> {
        episodes.iter().filter(|e| e.absolute.is_some_and(|n| numbers.contains(&n))).map(|e| e.id).collect()
    };
    let not_there = |season: i64, numbers: &[i64]| {
        let list = numbers.iter().map(|n| format!("E{n:02}")).collect::<Vec<_>>().join("-");
        Some(format!("Its name says S{season:02}{list}, which the series does not have."))
    };

    // A movie: its one item, whatever the file is called.
    if let [movie] = episodes
        && movie.kind == "movie"
    {
        return (vec![movie.id], "name", None);
    }
    // "[Group] Show 05 S01 (29)": the number in brackets is the one from the first episode.
    if anime && let Some(absolute) = ar_parser::absolute_in_brackets(file_name) {
        let found = from_first(&[i64::from(absolute)]);
        if !found.is_empty() {
            return (found, "number", None);
        }
    }
    let read = episodes_named(file_name, anime).or_else(|| episodes_named(file_name, true));
    if let Some(named) = read {
        // "Made Up Show II - 05" is episode 5 of season 2.
        let series = ar_parser::parse_episode(file_name)
            .map(|p| p.release.title)
            .or_else(|| ar_parser::parse_anime(file_name).map(|p| p.title))
            .unwrap_or_default();
        let named = match (named, ar_parser::season_named(&series, &name_refs).map(i64::from)) {
            (Named::InSeason(own, numbers), Some(season)) if own <= 1 => Named::InSeason(season, numbers),
            (Named::FromFirst(numbers), Some(season)) => Named::InSeason(season, numbers),
            (named, _) => named,
        };
        match named {
            Named::InSeason(season, numbers) => {
                let found = in_season(season, &numbers);
                if found.len() == numbers.len() {
                    return (found, "name", None);
                }
                // An episode counted from the first, written in season 1: "S01E29".
                let found = if season == 1 { from_first(&numbers) } else { Vec::new() };
                if found.len() == numbers.len() {
                    return (found, "number", None);
                }
                return (Vec::new(), "none", not_there(season, &numbers));
            }
            Named::FromFirst(numbers) => {
                let found = from_first(&numbers);
                if found.len() == numbers.len() {
                    return (found, "number", None);
                }
                // A series without numbers from the first: "Show - 05" in its season folder, or season 1.
                let season = name.rsplit('/').nth(1).and_then(season_of_folder).unwrap_or(1);
                let found = in_season(season, &numbers);
                if found.len() == numbers.len() {
                    return (found, "folder", None);
                }
                return (Vec::new(), "none", not_there(season, &numbers));
            }
        }
    }
    // "Season 2/05.mkv": a season folder and one number.
    if let Some(season) = name.rsplit('/').nth(1).and_then(season_of_folder)
        && let Some(number) = lone_number(stem)
    {
        let found = in_season(season, &[number]);
        if !found.is_empty() {
            return (found, "folder", None);
        }
    }
    (Vec::new(), "none", None)
}

/// Files whose names say nothing get, in the order of their names, the episodes that have no
/// file and no other file's guess, first to last (specials left out).
fn fill_in_order(files: &mut [ManualFile], episodes: &[Episode]) {
    let order: Vec<&Episode> =
        episodes.iter().filter(|e| e.kind == "episode" && e.season.is_some_and(|s| s > 0)).collect();
    let mut used: HashSet<i64> = files.iter().flat_map(|f| f.guess.iter().copied()).collect();
    let mut next = 0;
    for file in files.iter_mut() {
        if !file.guess.is_empty() || file.how != "none" || file.note.is_some() || file.unreadable.is_some() {
            continue;
        }
        while let Some(episode) = order.get(next) {
            next += 1;
            if episode.file.is_none() && !used.contains(&episode.id) {
                file.guess = vec![episode.id];
                file.how = "order";
                used.insert(episode.id);
                break;
            }
        }
    }
}

/// How long a file replaced by an import by hand is kept in [`REPLACED_FOLDER`], in days.
pub const KEEP_REPLACED_DAYS: i64 = 30;

/// Days since 1970-01-01 of a date (proleptic Gregorian calendar).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// "2026-12-12": the day (UTC) of a time in seconds, as a folder name.
pub fn day_name(secs: i64) -> String {
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z - era * 146_097;
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let mp = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// The days since 1970 of a folder named "2026-12-12".
fn day_of_name(name: &str) -> Option<i64> {
    let mut parts = name.splitn(3, '-');
    let (year, month, day) = (parts.next()?, parts.next()?, parts.next()?);
    if year.len() != 4 || month.len() != 2 || day.len() != 2 {
        return None;
    }
    let (year, month, day): (i64, i64, i64) = (year.parse().ok()?, month.parse().ok()?, day.parse().ok()?);
    ((1..=12).contains(&month) && (1..=31).contains(&day)).then(|| days_from_civil(year, month, day))
}

/// Delete the files in a library's [`REPLACED_FOLDER`] that were moved there at least
/// [`KEEP_REPLACED_DAYS`] days before `now`, as told by the day folder they are in, and the
/// folders that leaves empty. Each removal is logged. Anything not in a day folder is left
/// alone. Returns the files removed.
pub fn clear_replaced(library_root: &Path, now: i64) -> Vec<PathBuf> {
    let kept = library_root.join(REPLACED_FOLDER);
    let Ok(days) = std::fs::read_dir(&kept) else { return Vec::new() };
    let today = now.div_euclid(86_400);
    let mut removed = Vec::new();
    for day in days.flatten() {
        let name = day.file_name().to_string_lossy().into_owned();
        // A file moved there late on that day has been there the full time once the next day is
        // KEEP_REPLACED_DAYS days past.
        let Some(moved) = day_of_name(&name) else { continue };
        if today < moved + 1 + KEEP_REPLACED_DAYS || !day.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let mut files = Vec::new();
        walk(&day.path(), 0, &mut files);
        for file in files {
            match std::fs::remove_file(&file) {
                Ok(()) => {
                    tracing::info!(file = %file.display(), "a replaced file kept for {KEEP_REPLACED_DAYS} days is deleted");
                    removed.push(file);
                }
                Err(error) => tracing::warn!(file = %file.display(), %error, "a replaced file could not be deleted"),
            }
        }
        remove_empty_folders(&day.path());
    }
    // The folder itself goes once it holds nothing; one from before gets what hides it.
    ar_db::remove_hidden_folder(&kept);
    ar_db::hide_folder(&kept);
    removed
}

/// Remove `folder` and every folder inside it that holds no file, deepest first.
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

    #[test]
    fn days_are_named_and_read_back() {
        assert_eq!(day_name(0), "1970-01-01");
        assert_eq!(day_name(1_797_033_600 + 86_399), "2026-12-12");
        assert_eq!(day_name(951_782_400), "2000-02-29");
        for name in ["1970-01-01", "2000-02-29", "2026-12-12", "2099-12-31"] {
            assert_eq!(day_name(day_of_name(name).unwrap() * 86_400), name);
        }
        assert_eq!(day_of_name("Made Up Show (2019)"), None);
        assert_eq!(day_of_name("2026-13-01"), None);
    }
}
