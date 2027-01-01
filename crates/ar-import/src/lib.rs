//! Moves a finished download into its library and records the file.

pub mod convert;
pub mod facts;
pub mod folders;
pub mod kept;
pub mod manual;
pub mod rename;
pub mod switch;

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use ar_catalog::{Catalog, CatalogError, Found};
use ar_db::rusqlite::{self, OptionalExtension, params};
use ar_db::{Db, DbError, hands_off, now};
use ar_jobs::Jobs;
use ar_lifecycle::{ItemState, JOB_LIBRARY_CHANGED, Lifecycle, LifecycleError};
use serde::Serialize;
use serde_json::json;

const AUDIO_EXTENSIONS: &[&str] = &["flac", "mp3", "m4a", "ogg", "opus", "wav", "ape", "wv", "alac", "aac", "wma"];
const VIDEO_EXTENSIONS: &[&str] = &["mkv", "mp4", "m4v", "avi", "mov", "wmv", "ts", "m2ts", "webm", "mpg", "mpeg"];
/// A real movie file is larger than this; smaller video files are samples and extras.
const MIN_MOVIE_BYTES: u64 = 50 * 1024 * 1024;
/// The same for an episode, which can be short and small.
const MIN_EPISODE_BYTES: u64 = 15 * 1024 * 1024;
/// How the reason starts when a release taken as a pack holds no file of its own episode.
pub const NO_FILE_FOR_EPISODE: &str = "The release holds no file for";

/// The folder inside a library where a replaced file is kept: hidden, so that media servers leave it
/// out. AlphaReign never looks inside it for new files.
pub use ar_lifecycle::replaced::REPLACED_FOLDER;

/// Folders of a library whose name begins so are AlphaReign's own: `.alphareign-replaced`,
/// `.alphareign-versions`.
const HIDDEN_FOLDERS: &str = ".alphareign-";

/// The reason a download is refused when it holds no video file.
pub const NO_VIDEO_FILE: &str = "The download has no video file.";

/// How the reason starts when a video in the download cannot be read: a broken or incomplete file.
pub const VIDEO_UNREADABLE: &str = "The video cannot be read";

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error(transparent)]
    Db(#[from] DbError),
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Catalog(#[from] CatalogError),
    #[error(transparent)]
    Lifecycle(#[from] LifecycleError),
    #[error("{0} was not found")]
    NotFound(&'static str),
    /// The download holds nothing usable. Another release should be tried.
    #[error("{0}")]
    Unusable(String),
    /// The item does not want the download any more: another release filled it, or its request
    /// went. No fault of the release.
    #[error("the item is no longer wanted")]
    NotWanted,
    /// The file rules do not want it in the place of the file that is there, which stays. The release is
    /// not broken: no other is tried at once, and a torrent goes on seeding. Each item it was for, and why.
    #[error("{}", .0.first().map_or("", |refusal| &refusal.why))]
    Unwanted(Vec<Refusal>),
    /// These files are to take the place of others, and have to be read to their end first; each with the
    /// items it is for.
    #[error("the new file has to be read to its end first")]
    NotProven(FilesForItems),
    /// Somebody watches the file that is to be replaced. The import is to be tried again later.
    #[error("somebody is watching the file that is there")]
    Watched,
    /// Whether it may take the place of a file could not be found out just now. The import is to be tried again later.
    #[error("the new file could not be checked ({0})")]
    CannotTell(String),
    /// What a person asked for cannot be done, with the reason.
    #[error("{0}")]
    Refused(String),
    #[error("file error: {0}")]
    Io(#[from] std::io::Error),
}

pub type ImportResult<T> = Result<T, ImportError>;

/// Videos, each with the items it is for.
pub type FilesForItems = Vec<(PathBuf, Vec<i64>)>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Imported {
    pub item_id: i64,
    /// Every item placed on disk by this import (all episodes of a season pack, or the single item).
    pub item_ids: Vec<i64>,
    pub title_id: i64,
    pub library_id: i64,
    /// Path of the file, relative to the library folder.
    pub path: String,
    pub size_bytes: u64,
    pub quality: Option<String>,
    /// A season pack for the file rules: the episodes it was also for and did not serve, and why.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub refused: Vec<Refusal>,
}

/// Why a new file does not take the place of the one an item has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Refusal {
    pub item_id: i64,
    pub why: String,
    /// Nothing but some minutes are missing: a person may take it all the same.
    pub short: bool,
}

/// A video of a download that is about to go into a library.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub download_id: i64,
    pub item_ids: Vec<i64>,
    pub source: PathBuf,
    /// The quality its release has by its name.
    pub quality: Option<String>,
}

/// What the file rules say to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// It goes in. `keep_replaced`: the file it replaces is kept in [`REPLACED_FOLDER`].
    Take { keep_replaced: bool },
    /// The file that is there stays, and why.
    Refuse(String),
    /// Shorter than the file that is there, and why. `offer`: by so little that a person may want it all the
    /// same, and nothing else is wrong with it.
    Shorter { why: String, offer: bool },
    /// First it has to be read to its end.
    NotProven,
    /// Nobody waits for it any more.
    NotWanted,
    /// It could not be looked at just now, and why: that says nothing about the release. The import is tried again.
    CannotTell(String),
}

pub type Judge = std::sync::Arc<
    dyn Fn(Candidate) -> std::pin::Pin<Box<dyn std::future::Future<Output = Verdict> + Send>> + Send + Sync,
>;

#[derive(Clone)]
pub struct Importer {
    db: Db,
    jobs: Jobs,
    catalog: Catalog,
    lifecycle: Lifecycle,
    /// Path lookup for `ffmpeg` used during library video conversion.
    ffmpeg: std::sync::Arc<dyn Fn() -> PathBuf + Send + Sync>,
    /// Reads what a video file is. ffprobe for now; see [`facts`] for the shared reader that replaces it.
    read_facts: facts::ReadFacts,
    /// Checks that a video can be read before it goes into a library.
    check_video: facts::CheckVideo,
    /// What the file rules say to a video; none: everything goes in.
    judge: Option<Judge>,
    /// The free room on the disk of a folder. None when it cannot be told.
    room: switch::FreeRoom,
    /// How often ffmpeg was ended from outside at the conversion of a file, since the start.
    ended: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<i64, u32>>>,
    /// For tests: what happens at each step when a converted file takes the place of its original.
    turns: Option<switch::Turns>,
}

fn cannot_tell(ended: &ar_db::ended::Ended) -> ImportError {
    ImportError::CannotTell(format!("ffprobe: {}", ended.why()))
}

/// Whether subtitle files of its own lie beside a video of a download.
pub fn has_subtitles_beside(video: &Path) -> bool {
    !ar_catalog::downloaded_subtitles(video, false).is_empty()
}

/// The job that imports a finished download; its payload is `{"downloadId": id}`.
pub const JOB_IMPORT: &str = "import_download";

/// Downloads that wait to be imported with no import job queued or running for them: an import
/// that was given up on (an older version left such a download "importing" for ever), or one
/// whose job was lost. Each gets a new import job. Run at start-up; returns their ids.
pub fn requeue_stranded_imports(db: &Db, jobs: &Jobs) -> ImportResult<Vec<i64>> {
    let stranded: Vec<i64> = {
        let conn = db.read()?;
        let mut stmt = conn.prepare(
            "SELECT d.id FROM download d WHERE d.state = 'importing'
                AND NOT EXISTS (SELECT 1 FROM job j WHERE j.kind IN (?1, 'prove_replacement') AND j.state IN ('queued', 'running')
                                  AND json_extract(j.payload, '$.downloadId') = d.id)
              ORDER BY d.id",
        )?;
        stmt.query_map([JOB_IMPORT], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
    };
    for id in &stranded {
        jobs.enqueue(JOB_IMPORT, json!({"downloadId": id}), 15)?;
    }
    Ok(stranded)
}

impl Importer {
    /// The folder a title's new files go in: the one its files on disk are in already (the one
    /// most of them are in), so that a series is never split over two folders when the naming
    /// changed since its first file; else the folder AlphaReign names it now. "Rename to the
    /// current naming" moves an older folder to the new name.
    pub fn title_folder(&self, title_id: i64, name: &str, year: Option<i64>) -> ImportResult<String> {
        let existing: Option<String> = self
            .db
            .read()?
            .query_row(
                "SELECT substr(f.path, 1, instr(f.path, '/') - 1) AS top FROM media_file f JOIN item i ON i.id = f.item_id
                  WHERE i.title_id = ?1 AND f.deleted_at IS NULL AND instr(f.path, '/') > 1
                  GROUP BY top ORDER BY count(*) DESC, max(f.id) DESC LIMIT 1",
                [title_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(existing.unwrap_or_else(|| folder_name(name, year)))
    }
}

/// Job that reads the quality of files whose quality was never recorded, a batch at a time.
pub const JOB_FILL_QUALITIES: &str = "fill_qualities";

impl Importer {
    pub fn new(db: Db, jobs: Jobs, catalog: Catalog, lifecycle: Lifecycle) -> Self {
        Self {
            db,
            jobs,
            catalog,
            lifecycle,
            ffmpeg: std::sync::Arc::new(|| PathBuf::from("ffmpeg")),
            read_facts: facts::ffprobe_reader(),
            check_video: facts::ffprobe_check(),
            judge: None,
            ended: std::sync::Arc::default(),
            room: std::sync::Arc::new(ar_lifecycle::free_room),
            turns: None,
        }
    }

    /// Configure dynamic `ffmpeg` and `ffprobe` resolvers (e.g. backed by `streaming.ffmpeg_path`).
    pub fn with_tools<F1, F2>(mut self, ffmpeg: F1, ffprobe: F2) -> Self
    where
        F1: Fn() -> PathBuf + Send + Sync + 'static,
        F2: Fn() -> PathBuf + Send + Sync + 'static,
    {
        let ffprobe = std::sync::Arc::new(ffprobe);
        let p1 = ffprobe.clone();
        let p2 = ffprobe;
        self.ffmpeg = std::sync::Arc::new(ffmpeg);
        self.read_facts = std::sync::Arc::new(move |path: PathBuf| {
            let bin = p1();
            Box::pin(async move { facts::read_with(&bin, &path).await })
        });
        self.check_video = std::sync::Arc::new(move |path: PathBuf| {
            let bin = p2();
            Box::pin(async move { facts::check_with(&bin, &path).await })
        });
        self
    }

    /// Read file facts with this reader instead of ffprobe: the shared file-facts reader once it
    /// is on main, or a made-up one in tests.
    pub fn with_facts_reader(mut self, read_facts: facts::ReadFacts) -> Self {
        self.read_facts = read_facts;
        self
    }

    /// Check videos with this instead of the ffprobe on the path: the streaming ffprobe, or a
    /// made-up check in tests.
    pub fn with_video_check(mut self, check_video: facts::CheckVideo) -> Self {
        self.check_video = check_video;
        self
    }

    /// Ask the file rules before a video of a download takes the place of a file.
    pub fn with_judge(mut self, judge: Judge) -> Self {
        self.judge = Some(judge);
        self
    }

    /// Give a quality to files on disk whose quality was never recorded (an import from another
    /// app, a file found by a look through the folder), from their stream facts and their names.
    /// Each file is read once; one that cannot be read keeps no quality and is not replaced by
    /// a pack. With `title_id`, only that title's files. Returns how many got a quality.
    pub async fn fill_unknown_qualities(&self, title_id: Option<i64>, limit: i64) -> ImportResult<usize> {
        // (file id, path in the library, library id, release name)
        let files: Vec<(i64, String, i64, Option<String>)> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT f.id, f.path, f.library_id, f.release_name FROM media_file f JOIN item i ON i.id = f.item_id
                  WHERE f.deleted_at IS NULL AND (f.quality IS NULL OR f.quality = 'Unknown')
                    AND f.quality_checked_at IS NULL AND (?1 IS NULL OR i.title_id = ?1)
                  ORDER BY f.id LIMIT ?2",
            )?;
            stmt.query_map(params![title_id, limit], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect::<rusqlite::Result<_>>()?
        };
        let mut filled = 0;
        for (id, path, library_id, release_name) in files {
            let quality = match self.catalog.library(library_id) {
                // A path that tries to leave the library is not read.
                Ok(library) if !path.split(['/', '\\']).any(|part| part == "..") => {
                    let file = self.catalog.library_path(&library).join(&path);
                    let name = release_name.clone().unwrap_or_else(|| path.clone());
                    let facts = (self.read_facts)(file.clone()).await;
                    // When ffprobe was ended, the file is looked at the next time.
                    if facts.is_none()
                        && let facts::VideoCheck::Ended(how) = (self.check_video)(file).await
                        && !how.is_crash()
                    {
                        continue;
                    }
                    facts.and_then(|facts| {
                        facts::quality_from_facts(&facts, &name).map(|quality| (quality, facts.to_json()))
                    })
                }
                _ => None,
            };
            match &quality {
                Some((quality, media_info)) => {
                    self.db.write().execute(
                        "UPDATE media_file SET quality = ?1, media_info = coalesce(media_info, ?2), quality_checked_at = ?3
                          WHERE id = ?4",
                        params![quality, media_info.to_string(), now(), id],
                    )?;
                    filled += 1;
                }
                None => {
                    self.db
                        .write()
                        .execute("UPDATE media_file SET quality_checked_at = ?1 WHERE id = ?2", params![now(), id])?;
                }
            }
        }
        Ok(filled)
    }

    /// Import the files of download `download_id` from `folder`.
    ///
    /// On success the item is on disk, the download is marked imported and its folder is gone.
    /// A season pack or a release of several episodes puts every episode it holds on disk.
    pub async fn import_download(&self, download_id: i64, folder: &Path) -> ImportResult<Imported> {
        let (item_id, release_name, is_upgrade, protocol, by_hand, for_rule): (i64, String, bool, String, bool, i64) =
            self.db
                .read()?
                .query_row(
                    "SELECT item_id, name, is_upgrade, protocol, by_hand, for_rule FROM download WHERE id = ?1",
                    [download_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
                )
                .optional()?
                .ok_or(ImportError::NotFound("The download"))?;
        let title_id: i64 =
            self.db.read()?.query_row("SELECT title_id FROM item WHERE id = ?1", [item_id], |r| r.get(0))?;
        let title = self.catalog.title(title_id)?;
        let library = self.catalog.library(title.library_id.ok_or(ImportError::NotFound("The title's library"))?)?;
        // The server was killed between the last file and what comes after it.
        if let Some(imported) = self.imported_before(download_id, item_id, title_id, &release_name)? {
            return Ok(imported);
        }
        self.settle_before(folder).await?;

        let mut for_dub = dub_pack_items(&self.db, download_id)?;
        if !for_dub.is_empty() {
            // Those that got their file before the import was broken off have it.
            let done = self.brought_by(download_id, title_id, &release_name)?;
            for_dub.retain(|item| !done.iter().any(|file| file.item == *item));
            let torrent = protocol == "torrent";
            return self
                .import_pack_for_dub(download_id, folder, &for_dub, &title, &library, &release_name, torrent)
                .await;
        }
        if for_rule == 2 {
            let torrent = protocol == "torrent";
            return self
                .import_pack_for_rules(download_id, folder, item_id, &title, &library, &release_name, torrent)
                .await;
        }

        // A first download finds the item downloading; an upgrade finds it on disk.
        let expected = if is_upgrade { ItemState::OnDisk } else { ItemState::Downloading };
        let state = self.lifecycle.item_state(item_id)?;
        // A release a person chose by hand is kept wherever the item stands by now: another
        // download may have come first, or a search may have given up in between. With a file
        // there already, it replaces that file.
        let chosen = by_hand && !matches!(state, ItemState::Watched);
        let is_upgrade = is_upgrade || (chosen && state == ItemState::OnDisk);
        if state != expected && !chosen {
            // The request was cancelled while the download finished.
            let _ = std::fs::remove_dir_all(folder);
            return Err(ImportError::NotWanted);
        }

        // An album is a folder of sound files, not one video.
        let album: Option<(Option<String>, Option<String>)> = self
            .db
            .read()?
            .query_row("SELECT name, air_date FROM item WHERE id = ?1 AND kind = 'album'", [item_id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?;
        if let Some((album_name, released)) = album {
            return self
                .import_album(
                    download_id,
                    folder,
                    item_id,
                    &title,
                    &library,
                    &release_name,
                    album_name,
                    released,
                    protocol == "torrent",
                )
                .await;
        }

        let episode: Option<(i64, i64)> = self
            .db
            .read()?
            .query_row(
                "SELECT season_number, episode_number FROM item WHERE id = ?1 AND kind = 'episode'",
                [item_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let parsed_episode = episode.and_then(|_| ar_parser::parse_episode(&release_name));
        let parsed = match (&episode, &parsed_episode) {
            (Some(_), parsed) => parsed.as_ref().map(|e| e.release.clone()),
            (None, _) => ar_parser::parse_movie(&release_name),
        };
        let (quality, release_group) = quality_and_group(parsed.as_ref(), episode.is_some(), &release_name);
        let mut place = Place {
            unjudged: !by_hand,
            title_name: self.title_folder(title_id, &title.name, title.year)?,
            library_id: library.id,
            library_root: self.catalog.library_path(&library),
            release_name: release_name.clone(),
            quality,
            release_group,
            // A torrent goes on seeding from its download folder, so its files are not moved away.
            keep_source: protocol == "torrent",
            only_video: video_files(folder, MIN_EPISODE_BYTES).len() == 1,
            season_folders: library.season_folders,
            keep_replaced: None,
        };

        // What goes where: each video file with the items it holds.
        let anime = library.kind == "anime";
        // The seasons the pack holds, read from its name in the numbering releases use: a pack of
        // several seasons or of the whole series holds files of each.
        let pack_seasons = ar_parser::pack_seasons(&release_name).map(|(seasons, _)| seasons).or_else(|| {
            parsed_episode
                .as_ref()
                .filter(|p| p.episodes.len() > 1)
                .map(|p| ar_parser::PackSeasons::One(i64::from(p.season)))
        });
        let is_pack = match &parsed_episode {
            _ if ar_parser::pack_seasons(&release_name).is_some() => true,
            Some(p) => p.full_season || p.episodes.len() > 1,
            // An anime batch: "[Group] Title - 01-12".
            None => anime && ar_parser::parse_anime(&release_name).is_some_and(|p| p.episodes.len() > 1),
        };
        let plan: Vec<(PathBuf, Vec<i64>)> = match (episode, is_pack) {
            (Some((season, number)), true) => {
                // A file on disk whose quality was never recorded is read first: the pack replaces it
                // only when it is better.
                self.fill_unknown_qualities(Some(title_id), 1000).await?;
                let qualities = self.catalog.effective_quality_profile(title_id)?.qualities;
                // A name of the series that stands for a later season ("Made Up Show II S01") is that season.
                let names = names_of(&title);
                let pack_seasons = seasons_by_name(pack_seasons, parsed_episode.as_ref(), &names);
                let pack = PackPlan {
                    own_item: item_id,
                    download_id,
                    seasons: pack_seasons,
                    names,
                    anime,
                    quality: place.quality.as_deref(),
                    qualities: &qualities,
                    only: None,
                    also: &[],
                };
                let mut plan = self.plan_pack(video_files(folder, MIN_EPISODE_BYTES), title_id, &pack)?;
                // Taken as a pack but holding one video that names no other episode: it is the
                // episode it was taken for.
                let videos = video_files(folder, MIN_EPISODE_BYTES);
                let names_no_episode = |video: &Path| {
                    video.file_name().is_none_or(|n| episodes_named(&n.to_string_lossy(), anime).is_none())
                };
                if !plan.iter().any(|(_, items)| items.contains(&item_id))
                    && videos.len() == 1
                    && names_no_episode(&videos[0])
                {
                    tracing::warn!(download = download_id, release = %release_name, "a release taken as a pack holds one video; it is imported as the episode");
                    plan = vec![(videos[0].clone(), vec![item_id])];
                }
                if !plan.iter().any(|(_, items)| items.contains(&item_id)) {
                    return Err(ImportError::Unusable(format!(
                        "{NO_FILE_FOR_EPISODE} season {season} episode {number}."
                    )));
                }
                plan
            }
            // One episode, but several videos: the file is the one whose own name is this episode,
            // never just the largest. A batch read as one episode would otherwise put another
            // episode, or another season's, in its place.
            (Some((season, number)), false) if video_files(folder, MIN_EPISODE_BYTES).len() > 1 => {
                let qualities = self.catalog.effective_quality_profile(title_id)?.qualities;
                let names = names_of(&title);
                let pack = PackPlan {
                    own_item: item_id,
                    download_id,
                    seasons: None,
                    names,
                    anime,
                    quality: place.quality.as_deref(),
                    qualities: &qualities,
                    only: None,
                    also: &[],
                };
                let own = self
                    .plan_pack(video_files(folder, MIN_EPISODE_BYTES), title_id, &pack)?
                    .into_iter()
                    .filter(|(_, items)| items.contains(&item_id))
                    .max_by_key(|(video, _)| std::fs::metadata(video).map(|m| m.len()).unwrap_or(0));
                match own {
                    Some((video, _)) => vec![(video, vec![item_id])],
                    None => {
                        return Err(ImportError::Unusable(format!(
                            "{NO_FILE_FOR_EPISODE} season {season} episode {number}."
                        )));
                    }
                }
            }
            (Some(_), false) => vec![(find_video_file(folder, MIN_EPISODE_BYTES)?, vec![item_id])],
            (None, _) => vec![(find_video_file(folder, MIN_MOVIE_BYTES)?, vec![item_id])],
        };

        // Each video is read before it goes in: a broken or incomplete file never reaches the
        // library. One for the download's own item fails the download; another episode's in a
        // pack is left out, and that episode is searched for on its own.
        let mut checked = Vec::with_capacity(plan.len());
        for (source, item_ids) in plan {
            let name = source.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            match (self.check_video)(source.clone()).await {
                facts::VideoCheck::Readable => checked.push((source, item_ids)),
                facts::VideoCheck::CannotCheck(why) => {
                    tracing::warn!(download = download_id, file = %name, %why, "the video could not be checked; it is imported unchecked");
                    checked.push((source, item_ids));
                }
                // A whole new file is not refused for it, and a broken one does not go in unseen.
                facts::VideoCheck::Ended(ended) => return Err(cannot_tell(&ended)),
                facts::VideoCheck::Unreadable(why) if item_ids.contains(&item_id) => {
                    return Err(ImportError::Unusable(format!("{VIDEO_UNREADABLE} ({name}): {why}.")));
                }
                facts::VideoCheck::Unreadable(why) => {
                    tracing::warn!(download = download_id, file = %name, %why, "a video in the pack cannot be read; it is left out");
                }
            }
        }
        // A file rule may not want one of them in the place of the file that is there. What a person
        // chose by hand goes before every rule.
        let mut plan = Vec::with_capacity(checked.len());
        let mut not_proven = Vec::new();
        for (source, item_ids) in checked {
            let verdict = match &self.judge {
                Some(judge) if !by_hand => {
                    judge(Candidate {
                        download_id,
                        item_ids: item_ids.clone(),
                        source: source.clone(),
                        quality: place.quality.clone(),
                    })
                    .await
                }
                _ => Verdict::Take { keep_replaced: false },
            };
            let is_own = item_ids.contains(&item_id);
            match verdict {
                Verdict::Take { keep_replaced } => plan.push((source, item_ids, keep_replaced)),
                Verdict::Refuse(why) if is_own => {
                    return Err(ImportError::Unwanted(vec![Refusal { item_id, why, short: false }]));
                }
                Verdict::Shorter { why, offer: short } if is_own => {
                    return Err(ImportError::Unwanted(vec![Refusal { item_id, why, short }]));
                }
                Verdict::NotProven => not_proven.push((source, item_ids)),
                Verdict::NotWanted if is_own => return Err(ImportError::NotWanted),
                Verdict::CannotTell(why) => return Err(ImportError::CannotTell(why)),
                left_out => {
                    let file = source.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    tracing::info!(download = download_id, %file, verdict = ?left_out, "a file rule leaves a video of the pack out");
                }
            }
        }
        if !not_proven.is_empty() {
            return Err(ImportError::NotProven(not_proven));
        }

        self.nobody_watches(plan.iter().flat_map(|(_, items, _)| items))?;
        // Its own item goes last, and the download ends in the same moment: after a kill before that, the import is done
        // again for what is not in place yet.
        plan.sort_by_key(|(_, items, _)| items.contains(&item_id));
        let mut own: Option<Imported> = None;
        let mut all_item_ids: Vec<i64> = Vec::new();
        let mut names = Vec::new();
        for (source, item_ids, keep_replaced) in &plan {
            place.keep_replaced =
                keep_replaced.then(|| place.library_root.join(REPLACED_FOLDER).join(manual::day_name(ar_db::now())));
            let ends = item_ids.contains(&item_id).then_some(download_id);
            let (relative, size_bytes, file_name) = self.place_file(&place, source, item_ids, ends).await?;
            for placed in item_ids {
                if !all_item_ids.contains(placed) {
                    all_item_ids.push(*placed);
                }
            }
            if item_ids.contains(&item_id) {
                own = Some(Imported {
                    item_id,
                    item_ids: Vec::new(),
                    title_id,
                    library_id: library.id,
                    path: relative,
                    size_bytes,
                    quality: place.quality.clone(),
                    refused: Vec::new(),
                });
            }
            names.push(file_name);
        }
        let mut own = own.ok_or_else(|| ImportError::Unusable("The download has no file for the item.".into()))?;
        own.item_ids = all_item_ids;
        self.add_placed_before(download_id, title_id, &release_name, &mut own.item_ids)?;
        self.lifecycle.transition(item_id, ItemState::OnDisk, None)?;
        let what = if is_upgrade { "Upgraded to" } else { "Imported" };
        let message = match names.as_slice() {
            [one] => format!("{what} {one}"),
            many => format!("{what} {} episodes from {release_name}", many.len()),
        };
        self.lifecycle.record("imported", Some(title_id), Some(item_id), None, &message)?;
        self.jobs
            .enqueue(JOB_LIBRARY_CHANGED, json!({"libraryId": library.id, "titleId": title_id}), 15)
            .map_err(ImportError::Db)?;
        // Whatever is left (samples, .nfo, proof images) goes with the download folder.
        if !place.keep_source {
            let _ = std::fs::remove_dir_all(folder);
        }
        Ok(own)
    }

    /// Put the sound files of an album download in `Artist/Album (Year)/`, under their own names.
    #[allow(clippy::too_many_arguments)]
    async fn import_album(
        &self,
        download_id: i64,
        folder: &Path,
        item_id: i64,
        title: &ar_catalog::TitleDetail,
        library: &ar_catalog::Library,
        release_name: &str,
        album_name: Option<String>,
        released: Option<String>,
        keep_source: bool,
    ) -> ImportResult<Imported> {
        let mut files = Vec::new();
        walk(folder, 0, &mut files);
        let has_ending = |path: &Path, endings: &[&str]| {
            path.extension().is_some_and(|e| endings.contains(&e.to_string_lossy().to_lowercase().as_str()))
        };
        let mut tracks: Vec<PathBuf> = files.iter().filter(|p| has_ending(p, AUDIO_EXTENSIONS)).cloned().collect();
        tracks.sort();
        if tracks.is_empty() {
            return Err(ImportError::Unusable("The download has no sound files.".into()));
        }
        // An album with tracks missing is not worth keeping: another release may be whole. One
        // long file with a cue sheet is a whole album too, so it is not counted.
        let has_cue = files.iter().any(|p| has_ending(p, &["cue"]));
        // A music library can have its own answer; without one, the setting for all counts.
        let check_complete = library
            .type_settings
            .check_complete
            .unwrap_or_else(|| self.catalog.settings().get_bool("music.check_complete"));
        if check_complete && !has_cue {
            let release_group: Option<String> = self
                .db
                .read()?
                .query_row("SELECT external_id FROM item WHERE id = ?1", [item_id], |r| r.get(0))
                .optional()?
                .flatten();
            // MusicBrainz not answering only means the check is left out.
            if let Some(release_group) = release_group
                && let Ok(counts) = self.catalog.album_track_counts(&release_group).await
                && let Some(fewest) = counts.iter().min()
                && tracks.len() < *fewest
            {
                return Err(ImportError::Unusable(format!(
                    "The download has {} sound files and the album has at least {fewest} tracks.",
                    tracks.len()
                )));
            }
        }
        // The cover and the booklet pictures go with the album.
        let extras: Vec<PathBuf> = files
            .iter()
            .filter(|p| has_ending(p, &["jpg", "jpeg", "png"]))
            .filter(|p| std::fs::metadata(p).is_ok_and(|m| m.len() < 30 * 1024 * 1024))
            .cloned()
            .collect();

        let year = released.as_deref().and_then(|d| d.get(..4)).and_then(|y| y.parse::<i64>().ok());
        let artist_folder = self.title_folder(title.id, &title.name, None)?;
        let album_folder = folder_name(album_name.as_deref().unwrap_or("Album"), year);
        let base = format!("{artist_folder}/{album_folder}");
        let library_root = self.catalog.library_path(library);
        let target_folder = library_root.join(&artist_folder).join(&album_folder);
        std::fs::create_dir_all(&target_folder)?;

        let quality =
            Some(match tracks.iter().filter(|t| has_ending(t, &["flac", "alac", "wav", "ape", "wv"])).count() {
                0 => "MP3".to_string(),
                _ => "FLAC".to_string(),
            });
        let write_tags =
            library.type_settings.write_tags.unwrap_or_else(|| self.catalog.settings().get_bool("music.write_tags"));
        let mut placed: Vec<(String, u64)> = Vec::new();
        // An album of several discs has its tracks in a folder per disc, and the discs use the
        // same file names. Each disc keeps its folder, so no track replaces another.
        let disc_folders: std::collections::BTreeSet<&Path> = tracks.iter().filter_map(|t| t.parent()).collect();
        let by_disc = disc_folders.len() > 1;
        let mut taken = std::collections::HashSet::new();
        for source in tracks.iter().chain(extras.iter()) {
            // The file keeps its own name (capped to MAX_NAME_BYTES): the track number and title are in it.
            let Some(raw_name) = source.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
            let mut name = match raw_name.rsplit_once('.') {
                Some((stem, ext)) if !stem.is_empty() && ext.len() < 16 => {
                    let cleaned_stem = movie_name(stem, None);
                    let tail = format!(".{}", clean_name(ext));
                    let cut = cut_to_bytes(&cleaned_stem, MAX_NAME_BYTES.saturating_sub(tail.len()));
                    format!("{cut}{tail}")
                }
                _ => cut_to_bytes(&movie_name(&raw_name, None), MAX_NAME_BYTES).to_string(),
            };
            let is_track = has_ending(source, AUDIO_EXTENSIONS);
            if by_disc
                && is_track
                && let Some(disc) = source.parent().filter(|p| *p != folder).and_then(|p| p.file_name())
            {
                let disc_cleaned = movie_name(&disc.to_string_lossy(), None);
                let disc_name = cut_to_bytes(&disc_cleaned, MAX_NAME_BYTES);
                name = format!("{disc_name}/{name}");
            }
            if !taken.insert(name.to_lowercase()) {
                // Two files would land on one name: the first stays. A track is never lost this way,
                // because tracks of the same name are in different disc folders.
                if is_track {
                    tracing::warn!(file = %source.display(), "a track with a name already used was left out");
                }
                continue;
            }
            let target = target_folder.join(&name);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let size = std::fs::metadata(source)?.len();
            if keep_source {
                link_or_copy(source, &target)?
            } else {
                move_file(source, &target)?
            }
            if is_track {
                // A torrent's files are shared with the download that goes on seeding: they must not change.
                if write_tags && !keep_source {
                    let album = album_name.as_deref().unwrap_or("Album");
                    if let Err(error) = write_album_tags(&target, &title.name, album, year) {
                        tracing::warn!(file = %target.display(), %error, "the tags of a track could not be written");
                    }
                }
                let size = std::fs::metadata(&target).map(|m| m.len()).unwrap_or(size);
                placed.push((format!("{base}/{name}"), size));
            }
        }
        let total: u64 = placed.iter().map(|(_, size)| size).sum();
        let old_paths: Vec<String> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare("SELECT path FROM media_file WHERE item_id = ?1 AND deleted_at IS NULL")?;
            stmt.query_map([item_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        {
            let mut conn = self.db.write();
            let tx = conn.transaction()?;
            tx.execute(
                "UPDATE media_file SET deleted_at = ?1 WHERE item_id = ?2 AND deleted_at IS NULL",
                params![now(), item_id],
            )?;
            for (relative, size) in &placed {
                tx.execute(
                    "INSERT INTO media_file (item_id, library_id, path, size_bytes, quality, release_name, added_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![item_id, library.id, relative, *size as i64, quality, release_name, now()],
                )?;
            }
            tx.execute(
                "UPDATE download SET state = 'imported', error = NULL, finished_at = ?1 WHERE id = ?2",
                params![now(), download_id],
            )?;
            tx.commit()?;
        }
        // The tracks this download replaces go last, once the new ones are on record. On a disk that
        // does not tell case apart an old name can be the very file that was just put there.
        for old in &old_paths {
            let old_file = library_root.join(old);
            let is_new = placed
                .iter()
                .any(|(path, _)| path == old || crate::rename::same_entry(&library_root.join(path), &old_file));
            if !is_new && !old.split(['/', '\\']).any(|part| part == "..") && !Path::new(old).is_absolute() {
                let _ = std::fs::remove_file(old_file);
            }
        }
        self.lifecycle.transition(item_id, ItemState::OnDisk, None)?;
        self.lifecycle.record(
            "imported",
            Some(title.id),
            Some(item_id),
            None,
            &format!("Imported {} tracks of {} by {}", placed.len(), album_folder, title.name),
        )?;
        self.jobs
            .enqueue(JOB_LIBRARY_CHANGED, json!({"libraryId": library.id, "titleId": title.id}), 15)
            .map_err(ImportError::Db)?;
        if !keep_source {
            let _ = std::fs::remove_dir_all(folder);
        }
        Ok(Imported {
            item_id,
            item_ids: vec![item_id],
            title_id: title.id,
            library_id: library.id,
            path: base,
            size_bytes: total,
            quality,
            refused: Vec::new(),
        })
    }

    /// Import a season pack the file rules took: only the episodes whose cases wait for it get a file. Every
    /// other episode stays as it is, whatever the pack has of it, and one without a file stays without.
    ///
    /// Nothing is placed before each file that may be was read to its end. An episode whose file is not
    /// right is refused by itself; the others go in.
    #[allow(clippy::too_many_arguments)]
    async fn import_pack_for_rules(
        &self,
        download_id: i64,
        folder: &Path,
        own_item: i64,
        title: &ar_catalog::TitleDetail,
        library: &ar_catalog::Library,
        release_name: &str,
        torrent: bool,
    ) -> ImportResult<Imported> {
        let meant = self.meant_for(download_id, title.id)?;
        if meant.is_empty() {
            return Err(ImportError::NotWanted);
        }
        let parsed = ar_parser::parse_episode(release_name);
        let (quality, release_group) = quality_and_group(parsed.as_ref().map(|p| &p.release), true, release_name);
        let size = |video: &Path| std::fs::metadata(video).map(|m| m.len()).unwrap_or(0);
        let videos: Vec<(PathBuf, u64)> =
            video_files(folder, MIN_EPISODE_BYTES).into_iter().map(|video| (video.clone(), size(&video))).collect();
        let (plan, files) =
            self.files_for_rules(download_id, own_item, title, library, release_name, &meant, &videos)?;
        let mut refused: Vec<Refusal> = Vec::new();
        for item in meant.iter().filter(|item| !files.iter().any(|(_, items)| items.contains(item))) {
            let why = if plan.iter().any(|(_, items)| items.contains(item)) {
                "In the season pack it is in one file with an episode that stays as it is."
            } else {
                "The season pack holds no file for it."
            };
            refused.push(Refusal { item_id: *item, why: why.into(), short: false });
        }

        let (mut ready, mut offered) = (Vec::new(), Vec::new());
        let mut not_proven = Vec::new();
        for (source, items) in files {
            let mut refuse = |why: String, short: bool| {
                refused.extend(items.iter().map(|item| Refusal { item_id: *item, why: why.clone(), short }));
            };
            let candidate =
                Candidate { download_id, item_ids: items.clone(), source: source.clone(), quality: quality.clone() };
            match self.readable_and_wanted(candidate).await {
                Verdict::Take { .. } => ready.push((source, items)),
                Verdict::Refuse(why) => refuse(why, false),
                Verdict::Shorter { why, offer } => {
                    refuse(why, offer);
                    if offer {
                        offered.push(source);
                    }
                }
                Verdict::NotProven => not_proven.push((source, items)),
                Verdict::NotWanted => {}
                Verdict::CannotTell(why) => return Err(ImportError::CannotTell(why)),
            }
        }
        if !not_proven.is_empty() {
            return Err(ImportError::NotProven(not_proven));
        }
        // Of a pack that stays for what a person may take from it, the rest is not kept.
        if !torrent && !offered.is_empty() {
            let kept = |video: &PathBuf| offered.contains(video) || ready.iter().any(|(source, _)| source == video);
            for (video, _) in videos.iter().filter(|(video, _)| !kept(video)) {
                let _ = std::fs::remove_file(video);
            }
        }
        if ready.is_empty() {
            return Err(if refused.is_empty() { ImportError::NotWanted } else { ImportError::Unwanted(refused) });
        }

        let mut imported = self
            .place_pack(download_id, title, library, release_name, (quality, release_group), &ready, torrent)
            .await?;
        imported.refused = refused;
        // The episodes nobody took from it go with the folder; a torrent's when it has seeded.
        if !torrent && offered.is_empty() {
            let _ = std::fs::remove_dir_all(folder);
        }
        Ok(imported)
    }

    /// Import a season pack that was taken for its dub. Each file is judged by itself: an episode that lacks the dub gets its
    /// file when that is right, a missing one gets it too, and every other one stays as it is. What is not right is
    /// refused for that episode alone.
    #[allow(clippy::too_many_arguments)]
    async fn import_pack_for_dub(
        &self,
        download_id: i64,
        folder: &Path,
        meant: &[i64],
        title: &ar_catalog::TitleDetail,
        library: &ar_catalog::Library,
        release_name: &str,
        torrent: bool,
    ) -> ImportResult<Imported> {
        let parsed = ar_parser::parse_episode(release_name);
        let (quality, release_group) = quality_and_group(parsed.as_ref().map(|p| &p.release), true, release_name);
        self.fill_unknown_qualities(Some(title.id), 1000).await?;
        let qualities = self.catalog.effective_quality_profile(title.id)?.qualities;
        let names = names_of(title);
        let seasons = ar_parser::pack_seasons(release_name).map(|(seasons, _)| seasons);
        let pack = PackPlan {
            own_item: 0,
            download_id,
            seasons: seasons_by_name(seasons, parsed.as_ref(), &names),
            names,
            anime: library.kind == "anime",
            quality: quality.as_deref(),
            qualities: &qualities,
            only: None,
            also: meant,
        };
        let mut plan = self.plan_pack(video_files(folder, MIN_EPISODE_BYTES), title.id, &pack)?;
        // Of two files with the same episode the larger one.
        plan.sort_by_key(|(video, _)| std::cmp::Reverse(std::fs::metadata(video).map(|m| m.len()).unwrap_or(0)));
        let mut files: FilesForItems = Vec::new();
        for (video, mut items) in plan {
            items.retain(|item| !files.iter().any(|(_, taken)| taken.contains(item)));
            if !items.is_empty() {
                files.push((video, items));
            }
        }

        let mut refused: Vec<Refusal> = meant
            .iter()
            .filter(|item| !files.iter().any(|(_, items)| items.contains(item)))
            .map(|item| Refusal { item_id: *item, why: "The season pack holds no file for it.".into(), short: false })
            .collect();
        let (mut ready, mut not_proven) = (Vec::new(), Vec::new());
        for (source, items) in files {
            let candidate =
                Candidate { download_id, item_ids: items.clone(), source: source.clone(), quality: quality.clone() };
            match self.readable_and_wanted(candidate).await {
                Verdict::Take { .. } => ready.push((source, items)),
                Verdict::NotProven => not_proven.push((source, items)),
                Verdict::NotWanted => {}
                Verdict::CannotTell(why) => return Err(ImportError::CannotTell(why)),
                Verdict::Refuse(why) | Verdict::Shorter { why, .. } => {
                    let file = source.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    tracing::info!(download = download_id, %file, %why, "a video of a season pack is left out");
                    let meant = items.iter().filter(|item| meant.contains(item));
                    refused.extend(meant.map(|item| Refusal { item_id: *item, why: why.clone(), short: false }));
                }
            }
        }
        if !not_proven.is_empty() {
            return Err(ImportError::NotProven(not_proven));
        }
        if ready.is_empty() {
            return Err(if refused.is_empty() { ImportError::NotWanted } else { ImportError::Unwanted(refused) });
        }
        ready.sort_by(|(a, _), (b, _)| a.cmp(b));
        let mut imported = self
            .place_pack(download_id, title, library, release_name, (quality, release_group), &ready, torrent)
            .await?;
        imported.refused = refused;
        if !torrent {
            let _ = std::fs::remove_dir_all(folder);
        }
        Ok(imported)
    }

    /// Put these files of a season pack in the library, each for its items, and note the download as imported. What they
    /// replace is kept for a while.
    #[allow(clippy::too_many_arguments)]
    async fn place_pack(
        &self,
        download_id: i64,
        title: &ar_catalog::TitleDetail,
        library: &ar_catalog::Library,
        release_name: &str,
        (quality, release_group): (Option<String>, Option<String>),
        ready: &[(PathBuf, Vec<i64>)],
        torrent: bool,
    ) -> ImportResult<Imported> {
        let library_root = self.catalog.library_path(library);
        let place = Place {
            unjudged: true,
            title_name: self.title_folder(title.id, &title.name, title.year)?,
            library_id: library.id,
            keep_replaced: Some(library_root.join(REPLACED_FOLDER).join(manual::day_name(now()))),
            library_root,
            release_name: release_name.to_string(),
            quality: quality.clone(),
            release_group,
            keep_source: torrent,
            only_video: false,
            season_folders: library.season_folders,
        };
        self.nobody_watches(ready.iter().flat_map(|(_, items)| items))?;
        let mut first: Option<Imported> = None;
        for (at, (source, items)) in ready.iter().enumerate() {
            let mut had = Vec::new();
            for item in items {
                had.push(matches!(self.lifecycle.item_state(*item)?, ItemState::OnDisk | ItemState::Watched));
            }
            // The download ends in the same moment as its last file is known.
            let ends = (at + 1 == ready.len()).then_some(download_id);
            let (path, size_bytes, file_name) = self.place_file(&place, source, items, ends).await?;
            for (item, had_file) in items.iter().zip(had) {
                let what = if had_file { "Upgraded to" } else { "Imported" };
                let message = format!("{what} {file_name} from {release_name}");
                self.lifecycle.record("imported", Some(title.id), Some(*item), None, &message)?;
            }
            first
                .get_or_insert_with(|| Imported {
                    item_id: items[0],
                    item_ids: Vec::new(),
                    title_id: title.id,
                    library_id: library.id,
                    path,
                    size_bytes,
                    quality: quality.clone(),
                    refused: Vec::new(),
                })
                .item_ids
                .extend(items);
        }
        let mut imported = first.ok_or(ImportError::NotWanted)?;
        self.add_placed_before(download_id, title.id, release_name, &mut imported.item_ids)?;
        self.jobs
            .enqueue(JOB_LIBRARY_CHANGED, json!({"libraryId": library.id, "titleId": title.id}), 15)
            .map_err(ImportError::Db)?;
        Ok(imported)
    }

    /// No file goes while somebody watches it or a device fetches it.
    fn nobody_watches<'a>(&self, items: impl IntoIterator<Item = &'a i64>) -> ImportResult<()> {
        if items.into_iter().any(|item| self.lifecycle.is_item_active(*item)) {
            return Err(ImportError::Watched);
        }
        Ok(())
    }

    /// The episodes a pack of the file rules is for, first to last. One that is there no more, or that a person
    /// decided about meanwhile, is not among them.
    fn meant_for(&self, download_id: i64, title_id: i64) -> ImportResult<Vec<i64>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT DISTINCT c.item_id FROM file_case c JOIN item i ON i.id = c.item_id
               JOIN media_file f ON f.id = c.media_file_id AND f.deleted_at IS NULL
              WHERE c.download_id = ?1 AND c.state = 'downloading' AND i.state IN ('on_disk', 'watched')
                AND i.title_id = ?2 ORDER BY i.season_number, i.episode_number, i.id",
        )?;
        Ok(stmt.query_map(params![download_id, title_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    /// The videos of a pack that hold one of the `meant` episodes, and those that serve them: one for each.
    #[allow(clippy::too_many_arguments)]
    fn files_for_rules(
        &self,
        download_id: i64,
        own_item: i64,
        title: &ar_catalog::TitleDetail,
        library: &ar_catalog::Library,
        release_name: &str,
        meant: &[i64],
        videos: &[(PathBuf, u64)],
    ) -> ImportResult<(FilesForItems, FilesForItems)> {
        let parsed = ar_parser::parse_episode(release_name);
        let names = names_of(title);
        let seasons = ar_parser::pack_seasons(release_name).map(|(seasons, _)| seasons);
        let pack = PackPlan {
            own_item,
            download_id,
            seasons: seasons_by_name(seasons, parsed.as_ref(), &names),
            names,
            anime: library.kind == "anime",
            quality: None,
            qualities: &[],
            only: Some(meant),
            also: &[],
        };
        let size = |video: &Path| videos.iter().find(|(path, _)| path == video).map_or(0, |(_, size)| *size);
        let mut plan = self.plan_pack(videos.iter().map(|(video, _)| video.clone()).collect(), title.id, &pack)?;
        // Of two files with the same episode: the one of that episode alone, then the larger one.
        plan.sort_by_key(|(video, items)| (items.len(), std::cmp::Reverse(size(video))));
        let mut files: FilesForItems = Vec::new();
        for (video, items) in &plan {
            let free = |item: &i64| meant.contains(item) && !files.iter().any(|(_, taken)| taken.contains(item));
            if items.iter().all(free) {
                files.push((video.clone(), items.clone()));
            }
        }
        Ok((plan, files))
    }

    /// For a pack of the file rules whose list of files is known and whose data is not there yet: which of its
    /// videos (name and size) serve an episode it was taken for, in the order of the episodes, each with its items.
    /// None for another download, and for one a person took though it is shorter.
    pub fn wanted_of_pack(&self, download_id: i64, videos: &[(PathBuf, u64)]) -> ImportResult<Option<FilesForItems>> {
        let row: Option<(i64, String, i64)> = self
            .db
            .read()?
            .query_row(
                "SELECT d.item_id, d.name, i.title_id FROM download d JOIN item i ON i.id = d.item_id
                  WHERE d.id = ?1 AND d.for_rule = 2
                    AND NOT EXISTS (SELECT 1 FROM file_offer WHERE download_id = d.id AND taken = 1)",
                [download_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((own_item, name, title_id)) = row else { return Ok(None) };
        let title = self.catalog.title(title_id)?;
        let library = self.catalog.library(title.library_id.ok_or(ImportError::NotFound("The title's library"))?)?;
        let meant = self.meant_for(download_id, title_id)?;
        let (_, mut files) = self.files_for_rules(download_id, own_item, &title, &library, &name, &meant, videos)?;
        files.sort_by_key(|(_, items)| meant.iter().position(|item| items.contains(item)));
        Ok(Some(files))
    }

    /// Judge the first files of a pack that is still being fetched. It is not read to its end here.
    pub async fn judge_early(&self, download_id: i64, source: PathBuf, item_ids: Vec<i64>) -> ImportResult<Verdict> {
        let name: String =
            self.db.read()?.query_row("SELECT name FROM download WHERE id = ?1", [download_id], |r| r.get(0))?;
        let parsed = ar_parser::parse_episode(&name);
        let (quality, _) = quality_and_group(parsed.as_ref().map(|p| &p.release), true, &name);
        Ok(self.readable_and_wanted(Candidate { download_id, item_ids, source, quality }).await)
    }

    async fn readable_and_wanted(&self, new: Candidate) -> Verdict {
        match (self.check_video)(new.source.clone()).await {
            facts::VideoCheck::Unreadable(why) => return Verdict::Refuse(format!("{VIDEO_UNREADABLE}: {why}.")),
            facts::VideoCheck::Ended(ended) => return Verdict::CannotTell(format!("ffprobe: {}", ended.why())),
            _ => {}
        }
        match &self.judge {
            Some(judge) => judge(new).await,
            None => Verdict::Refuse("It could not be checked.".into()),
        }
    }

    /// The episode files of a pack, each with the items it is for.
    ///
    /// A file is taken for the download's own item, for an episode that waits for this pack, and
    /// for an episode that has no file and no download of its own: the whole pack is kept, also
    /// episodes nobody asked for. An episode on disk gets the pack's file when that is of a
    /// better quality than its own. With `only`, a file is taken for those episodes and no other, and is
    /// listed with every episode it holds. One deleted after it was watched stays deleted. Files are matched in the numbering
    /// releases use: each episode by its number in the other ordering of the series, or by its own where it has none there.
    fn plan_pack(&self, videos: Vec<PathBuf>, title_id: i64, pack: &PackPlan) -> ImportResult<FilesForItems> {
        // (id, season, episode, state, pack download, number from the first, season and episode
        // as releases number them, quality of its file)
        type Row = (i64, i64, i64, String, Option<i64>, Option<i64>, Option<i64>, Option<i64>, Option<String>);
        let items: Vec<Row> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT i.id, i.season_number, i.episode_number, i.state, i.pack_download_id, i.absolute_number,
                        i.alt_season, i.alt_episode,
                        -- None where a person said that the file is good enough: it is not replaced then.
                        iif(i.good_enough, NULL, (SELECT f.quality FROM media_file f WHERE f.item_id = i.id
                                                     AND f.deleted_at IS NULL ORDER BY f.id DESC LIMIT 1))
                   FROM item i WHERE i.title_id = ?1 AND i.kind = 'episode'
                    AND NOT EXISTS (SELECT 1 FROM hands_off h WHERE h.item_id = i.id)",
            )?;
            stmt.query_map([title_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?))
            })?
            .collect::<rusqlite::Result<_>>()?
        };
        // Only the episodes that are numbered otherwise have such a number: often the later seasons alone.
        let numbered_otherwise: HashSet<(i64, i64)> = items.iter().filter_map(|row| row.6.zip(row.7)).collect();
        let rank = |quality: Option<&str>| quality.and_then(|q| pack.qualities.iter().position(|known| known == q));
        let pack_rank = rank(pack.quality);
        // Better than the file on disk: a quality higher in the profile, or one the profile has
        // where the file's is not in it. A file of no known quality is left alone.
        let better = |own: Option<&str>| match (pack_rank, own.map(|q| rank(Some(q)))) {
            (Some(new), Some(Some(old))) => new < old,
            (Some(_), Some(None)) => true,
            _ => false,
        };
        let mut plan = Vec::new();
        for video in videos {
            let Some(name) = video.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
            // A file in a pack names its episode: by season and number, or the anime way.
            let Some(named) = episodes_named(&name, pack.anime) else { continue };
            // "Made Up Show IV - 12.mkv" is episode 12 of season 4.
            let series = ar_parser::parse_episode(&name)
                .map(|p| p.release.title)
                .or_else(|| ar_parser::parse_anime(&name).map(|p| p.title))
                .unwrap_or_default();
            let names: Vec<&str> = pack.names.iter().map(String::as_str).collect();
            let named = match (named, ar_parser::season_named(&series, &names).map(i64::from)) {
                (Named::InSeason(own, numbers), Some(season)) if own <= 1 => Named::InSeason(season, numbers),
                (Named::FromFirst(numbers), Some(season)) => Named::InSeason(season, numbers),
                (named, _) => named,
            };
            // A file of a season the pack does not hold is not taken.
            if let (Named::InSeason(season, _), Some(seasons)) = (&named, pack.seasons)
                && !seasons.holds(*season)
            {
                continue;
            }
            let held =
                items.iter().filter(|(_, season, episode, _, _, absolute, alt_season, alt_episode, _)| match &named {
                    Named::InSeason(s, numbers) => match (*alt_season).zip(*alt_episode) {
                        Some((season, episode)) => *s == season && numbers.contains(&episode),
                        None => {
                            s == season
                                && numbers.contains(episode)
                                && !numbered_otherwise.contains(&(*season, *episode))
                        }
                    },
                    Named::FromFirst(numbers) => absolute.is_some_and(|n| numbers.contains(&n)),
                });
            if let Some(only) = pack.only {
                let held: Vec<i64> = held.map(|row| row.0).collect();
                if held.iter().any(|id| only.contains(id)) {
                    plan.push((video, held));
                }
                continue;
            }
            let wanted: Vec<i64> = held
                .filter(|(id, _, _, state, waits, _, _, _, quality)| {
                    *id == pack.own_item
                        || matches!(state.as_str(), "not_on_disk" | "wanted" | "unavailable")
                        || (state == "downloading" && *waits == Some(pack.download_id))
                        || (matches!(state.as_str(), "on_disk" | "watched") && better(quality.as_deref()))
                        || (state == "on_disk" && pack.also.contains(id))
                })
                .map(|row| row.0)
                .collect();
            if !wanted.is_empty() {
                plan.push((video, wanted));
            }
        }
        Ok(plan)
    }

    /// Move one video file into the library and record it for each item it holds, which is on disk then. `ends`: the
    /// download this is the last file of. All the database learns of it, it learns at once.
    /// Returns its path relative to the library, its size and its file name.
    async fn place_file(
        &self,
        place: &Place,
        source: &Path,
        item_ids: &[i64],
        ends: Option<i64>,
    ) -> ImportResult<(String, u64, String)> {
        // The only way a video gets into a library: none comes to what is left alone until its takeover.
        for item_id in item_ids {
            if let Some(why) = hands_off::reason_for_item(&*self.db.read()?, *item_id)? {
                return Err(ImportError::Refused(why));
            }
        }
        let size_bytes = std::fs::metadata(source)?.len();
        let extension = source.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_else(|| "mkv".into());
        let mut episodes: Vec<(i64, i64, Option<String>)> = Vec::new();
        for item_id in item_ids {
            let row: Option<(i64, i64, Option<String>)> = self
                .db
                .read()?
                .query_row(
                    "SELECT season_number, episode_number, name FROM item WHERE id = ?1 AND kind = 'episode'",
                    [item_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            episodes.extend(row);
        }
        episodes.sort();

        let (base, file_name) =
            library_name(&place.title_name, place.season_folders, &episodes, place.quality.as_deref(), &extension);
        let relative = format!("{base}/{file_name}");
        let target = place.library_root.join(&base).join(&file_name);
        // A file of this name that serves another episode is not written over.
        let of_another: bool = self.db.read()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM media_file WHERE library_id = ?1 AND path = ?2 AND deleted_at IS NULL
                            AND item_id NOT IN (SELECT value FROM json_each(?3)))",
            params![place.library_id, relative, json!(item_ids).to_string()],
            |r| r.get(0),
        )?;
        if of_another && source != target.as_path() {
            return Err(ImportError::Refused(format!("{relative} is the file of another episode too; it stays.")));
        }
        // A file of the old app that the import could not match is not written over.
        if source != target.as_path() && target.exists() && hands_off::library(&self.db, place.library_id)? {
            let known: bool = self.db.read()?.query_row(
                "SELECT EXISTS(SELECT 1 FROM media_file WHERE library_id = ?1 AND path = ?2 AND deleted_at IS NULL)",
                params![place.library_id, relative],
                |r| r.get(0),
            )?;
            if !known {
                return Err(ImportError::Refused(format!(
                    "{relative} is there already, and AlphaReign does not know that file; it stays."
                )));
            }
        }
        std::fs::create_dir_all(place.library_root.join(&base))?;

        let media_info = (self.read_facts)(source.to_path_buf()).await.map(|facts| facts.to_json());
        // Files this one replaces. They are removed once the new file is in place.
        let mut replaced: Vec<String> = Vec::new();
        for item_id in item_ids {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare("SELECT path FROM media_file WHERE item_id = ?1 AND deleted_at IS NULL")?;
            replaced.extend(stmt.query_map([item_id], |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?);
        }
        replaced.sort();
        replaced.dedup();
        let old: Vec<switch::Old> = replaced
            .iter()
            .filter(|old| **old != relative)
            .filter_map(|old| {
                switch::Old::of(place.library_id, &place.library_root, old, &relative, place.keep_replaced.is_some())
            })
            .collect();
        // Subtitles the download brought go beside the video, under its new name.
        let subtitles = ar_catalog::downloaded_subtitles(source, place.only_video);
        let same_file = source == target.as_path();
        let note = |tx: &rusqlite::Transaction<'_>| -> rusqlite::Result<()> {
            for item_id in item_ids {
                // A file imported earlier for this item is replaced by this one.
                tx.execute(
                    "UPDATE media_file SET deleted_at = ?1 WHERE item_id = ?2 AND deleted_at IS NULL",
                    params![now(), item_id],
                )?;
                tx.execute(
                    "INSERT INTO media_file (item_id, library_id, path, size_bytes, quality, release_name, release_group, media_info, added_at, unjudged)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                    params![
                        item_id,
                        place.library_id,
                        relative,
                        size_bytes as i64,
                        place.quality,
                        place.release_name,
                        place.release_group,
                        media_info.as_ref().map(|v| v.to_string()),
                        now(),
                        place.unjudged
                    ],
                )?;
                // An episode on disk whose file is replaced stays as it was, watched or not.
                tx.execute("UPDATE item SET pack_download_id = NULL WHERE id = ?1", [item_id])?;
                tx.execute(
                    "UPDATE item SET state = 'on_disk', state_changed_at = ?1, state_detail = NULL
                      WHERE id = ?2 AND state NOT IN ('on_disk', 'watched')",
                    params![now(), item_id],
                )?;
            }
            for (subtitle, ending) in &subtitles {
                let stem = relative.rsplit_once('.').map_or(relative.as_str(), |(stem, _)| stem);
                tx.execute(
                    "INSERT INTO file_beside (library_id, path, source, stays) VALUES (?1, ?2, ?3, ?4)",
                    params![place.library_id, format!("{stem}{ending}"), subtitle.to_string_lossy(), place.keep_source],
                )?;
            }
            for old in &old {
                old.write_down(tx)?;
            }
            if let Some(download) = ends {
                tx.execute(
                    "UPDATE download SET state = 'imported', error = NULL, finished_at = ?1 WHERE id = ?2",
                    params![now(), download],
                )?;
            }
            Ok(())
        };
        let same_letters = !same_file && crate::rename::same_entry(source, &target);
        if same_file || same_letters || is_one_file(source, &target) {
            // It is there already, maybe with other letters, or under a second name.
            if same_letters {
                ar_db::names::rename_new(source, &target)?;
            }
            self.db.write_through(note)?;
            if !same_file && !same_letters && !place.keep_source {
                std::fs::remove_file(source)?;
            }
        } else if target.is_file() {
            // The two change places so that a stop at any moment leaves one of them there.
            self.change_places(place, source, &relative, replaced.contains(&relative), &note)?;
        } else {
            let put = switch::Put { library: place.library_id, root: &place.library_root, source, target: &target };
            self.put(put, place.keep_source, note)?;
        }
        self.settle_beside()?;
        self.settle_old()?;
        Ok((relative, size_bytes, file_name))
    }

    /// Put the file of a download in the place of the one that has its name, which is kept with its subtitles. Where
    /// nothing is kept, one that is `known` goes when the new one is there.
    fn change_places(
        &self,
        place: &Place,
        source: &Path,
        relative: &str,
        known: bool,
        note: &dyn Fn(&rusqlite::Transaction<'_>) -> rusqlite::Result<()>,
    ) -> ImportResult<()> {
        let target = place.library_root.join(relative);
        let kept_at = std::cell::RefCell::new(String::new());
        let change = |working: &Path, brought: switch::Brought| {
            readable_by_all(working);
            let new = switch::New {
                library: place.library_id,
                root: &place.library_root,
                path: relative,
                becomes: relative,
                working,
                keep: true,
                brought: Some(brought),
            };
            self.replace(new, |tx, kept| {
                note(tx)?;
                if place.keep_replaced.is_some() {
                    kept::note_kept(tx, place.library_id, relative, kept)?;
                }
                *kept_at.borrow_mut() = kept.to_string();
                Ok(())
            })
        };
        let bring = |stays| self.bring(place.library_id, &place.library_root, source, &target, stays);
        let change_part = |ready: switch::Ready| match ready {
            switch::Ready::Part(part) => {
                change(&part.path, switch::Brought::Copy).inspect_err(|_| self.end_unused(&part))
            }
            switch::Ready::Itself => change(source, switch::Brought::Itself),
        };
        let ready = bring(place.keep_source)?;
        let is_itself = matches!(ready, switch::Ready::Itself);
        match change_part(ready) {
            // The download lies on another disk, and that showed only now.
            Err(ImportError::Io(error)) if is_itself && source.is_file() => {
                tracing::debug!(%error, "a download could not be moved into the library; it is copied");
                change_part(bring(true)?)?;
            }
            done => done?,
        }
        self.known_now()?;
        let kept = place.library_root.join(kept_at.into_inner());
        if place.keep_replaced.is_some() || !known {
            // The subtitles from before lie beside the kept file now.
            switch::drop_subtitles(&target, &kept);
        } else {
            remove_with_subtitles(&kept);
            switch::remove_kept_folders(&kept, &place.library_root);
        }
        if !place.keep_source
            && source.exists()
            && let Err(error) = std::fs::remove_file(source)
        {
            tracing::warn!(file = %source.display(), %error, "a file that came into the library could not be removed from its old place");
        }
        Ok(())
    }
}

/// A file that a download brought, as the records have it.
struct Brought {
    item: i64,
    library: i64,
    path: String,
    size: i64,
    quality: Option<String>,
}

impl Importer {
    /// The files a download has put in place, each for its item.
    fn brought_by(&self, download_id: i64, title_id: i64, release_name: &str) -> ImportResult<Vec<Brought>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT f.item_id, f.library_id, f.path, f.size_bytes, f.quality FROM media_file f JOIN item i ON i.id = f.item_id
              WHERE i.title_id = ?1 AND f.release_name = ?2 AND f.deleted_at IS NULL
                AND f.added_at >= (SELECT created_at FROM download WHERE id = ?3) ORDER BY f.id",
        )?;
        let rows = stmt.query_map(params![title_id, release_name, download_id], |r| {
            Ok(Brought { item: r.get(0)?, library: r.get(1)?, path: r.get(2)?, size: r.get(3)?, quality: r.get(4)? })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The episodes an import that was broken off had put in place before this one went on with it.
    fn add_placed_before(
        &self,
        download_id: i64,
        title_id: i64,
        release_name: &str,
        items: &mut Vec<i64>,
    ) -> ImportResult<()> {
        for file in self.brought_by(download_id, title_id, release_name)? {
            if !items.contains(&file.item) {
                items.push(file.item);
            }
        }
        Ok(())
    }

    /// What an import did that came to its end but for what follows it: the history, and what the caller does then. None:
    /// the download is not imported.
    fn imported_before(
        &self,
        download_id: i64,
        item_id: i64,
        title_id: i64,
        release_name: &str,
    ) -> ImportResult<Option<Imported>> {
        let ended: Option<i64> = self
            .db
            .read()?
            .query_row("SELECT finished_at FROM download WHERE id = ?1 AND state = 'imported'", [download_id], |r| {
                Ok(r.get::<_, Option<i64>>(0)?.unwrap_or(0))
            })
            .optional()?;
        let Some(ended) = ended else { return Ok(None) };
        self.settle_beside()?;
        self.settle_old()?;
        let files = self.brought_by(download_id, title_id, release_name)?;
        let Some(own) = files.iter().find(|file| file.item == item_id).or(files.first()) else {
            return Err(ImportError::NotWanted);
        };
        if self.lifecycle.item_state(own.item)? == ItemState::Downloading {
            self.lifecycle.transition(own.item, ItemState::OnDisk, None)?;
        }
        let said: bool = self.db.read()?.query_row(
            "SELECT EXISTS (SELECT 1 FROM history WHERE kind = 'imported' AND title_id = ?1 AND at >= ?2)",
            params![title_id, ended],
            |r| r.get(0),
        )?;
        if !said {
            let name = own.path.rsplit('/').next().unwrap_or(&own.path);
            self.lifecycle.record("imported", Some(title_id), Some(own.item), None, &format!("Imported {name}"))?;
        }
        self.jobs
            .enqueue(JOB_LIBRARY_CHANGED, json!({"libraryId": own.library, "titleId": title_id}), 15)
            .map_err(ImportError::Db)?;
        let mut item_ids = Vec::new();
        for file in &files {
            if !item_ids.contains(&file.item) {
                item_ids.push(file.item);
            }
        }
        Ok(Some(Imported {
            item_id: own.item,
            item_ids,
            title_id,
            library_id: own.library,
            path: own.path.clone(),
            size_bytes: own.size.max(0) as u64,
            quality: own.quality.clone(),
            refused: Vec::new(),
        }))
    }
}

/// Whether two names are one file on the disk, so that nothing is replaced by giving it the other.
fn is_one_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(a), Ok(b)) = (std::fs::metadata(a), std::fs::metadata(b)) {
            return (a.dev(), a.ino()) == (b.dev(), b.ino());
        }
    }
    crate::rename::same_entry(a, b)
}

/// Write the artist, the album and the year in a sound file's tags. The track's own title,
/// number and artist stay; the artist is filled in only where the file names none.
fn write_album_tags(path: &Path, artist: &str, album: &str, year: Option<i64>) -> Result<(), String> {
    use lofty::config::WriteOptions;
    use lofty::file::{AudioFile, TaggedFileExt};
    use lofty::tag::{Accessor, ItemKey, Tag, TagExt};

    let mut file = lofty::read_from_path(path).map_err(|e| e.to_string())?;
    let kind = file.primary_tag_type();
    if file.primary_tag().is_none() {
        let mut fresh = Tag::new(kind);
        // Preserve fields from a fallback tag (such as ID3v1) before inserting the primary tag.
        if let Some(existing) = file.first_tag() {
            if let Some(t) = existing.title() {
                fresh.set_title(t.into_owned());
            }
            if let Some(a) = existing.artist() {
                fresh.set_artist(a.into_owned());
            }
            if let Some(tr) = existing.track() {
                fresh.set_track(tr);
            }
            if let Some(d) = existing.disk() {
                fresh.set_disk(d);
            }
            if let Some(date) =
                existing.get_string(ItemKey::RecordingDate).or_else(|| existing.get_string(ItemKey::Year))
            {
                fresh.insert_text(ItemKey::RecordingDate, date.to_string());
            }
        }
        file.insert_tag(fresh);
    }
    let Some(tag) = file.primary_tag_mut() else { return Ok(()) };
    tag.insert_text(ItemKey::AlbumArtist, artist.to_string());
    tag.set_album(album.to_string());
    if tag.artist().is_none() {
        tag.set_artist(artist.to_string());
    }
    if let Some(year) = year
        && tag.get_string(ItemKey::RecordingDate).is_none()
    {
        tag.insert_text(ItemKey::RecordingDate, year.to_string());
    }
    tag.save_to_path(path, WriteOptions::default()).map_err(|e| e.to_string())?;
    let _ = file.properties();
    Ok(())
}

/// The episodes on disk that a download is a season pack for, because they lack the dub. None for every other one.
pub fn dub_pack_items(db: &Db, download_id: i64) -> Result<Vec<i64>, DbError> {
    let conn = db.read()?;
    let mut stmt = conn.prepare("SELECT item_id FROM pack_item WHERE download_id = ?1 ORDER BY item_id")?;
    Ok(stmt.query_map([download_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
}

/// What every file of one download has in common.
struct Place {
    /// "Heat (1995)": the folder of the title and the start of each file name.
    title_name: String,
    library_id: i64,
    library_root: PathBuf,
    release_name: String,
    quality: Option<String>,
    release_group: Option<String>,
    /// Leave the download's files in place and put a link or a copy in the library.
    keep_source: bool,
    /// The download holds one video, so every subtitle file in it belongs to that video.
    only_video: bool,
    /// Episodes go in "Season 01" folders.
    season_folders: bool,
    /// Where a file this one replaces is moved to, kept. `None`: it is deleted, as after a download.
    keep_replaced: Option<PathBuf>,
    /// It came by a download, and the file rules have not looked at it yet.
    unjudged: bool,
}

/// A name made safe as a file or folder name on every platform, and still easy to read:
///
/// - A colon between words is a dash with a space on each side: "Beheneko: The Elf-Girl's Cat"
///   is "Beheneko - The Elf-Girl's Cat", "Title: Subtitle: More" is "Title - Subtitle - More".
///   Between two digits it is a dash alone, as Sonarr and Radarr write it: "12:30" is "12-30",
///   "1:1" is "1-1". Glued to words, as in "Re:Zero", also a dash alone: "Re-Zero".
/// - A bar is a dash with spaces: "Title | Sub" is "Title - Sub".
/// - A slash or backslash is a space: "Face/Off" is "Face Off".
/// - A double quote is a single one: `The "Best" Show` is "The 'Best' Show".
/// - An asterisk inside a word goes ("M*A*S*H" is "MASH"); elsewhere, like a question mark and
///   angle brackets, it is a space.
/// - Control characters are spaces; spaces never double; a dash left alone at the start or the
///   end, or twice in a row, goes; dots and spaces at either end go (a leading dot would hide
///   the folder, a trailing one is refused on Windows).
pub fn clean_name(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let word = |c: Option<&char>| c.is_some_and(|c| c.is_alphanumeric());
    let mut out = String::with_capacity(text.len() + 8);
    for (i, c) in chars.iter().enumerate() {
        let (before, after) = (if i > 0 { chars.get(i - 1) } else { None }, chars.get(i + 1));
        match c {
            ':' if before.is_some_and(char::is_ascii_digit) && after.is_some_and(char::is_ascii_digit) => out.push('-'),
            ':' if word(before) && word(after) => out.push('-'),
            ':' | '|' => out.push_str(" - "),
            '/' | '\\' | '?' | '<' | '>' => out.push(' '),
            '*' if word(before) && word(after) => {}
            '*' => out.push(' '),
            '"' => out.push('\''),
            c if c.is_control() => out.push(' '),
            c => out.push(*c),
        }
    }
    // Words, with a dash standing alone kept once and never at either end.
    let mut words: Vec<&str> = Vec::new();
    for word in out.split_whitespace() {
        if word == "-" && words.last().is_none_or(|last| *last == "-") {
            continue;
        }
        words.push(word);
    }
    while words.last() == Some(&"-") {
        words.pop();
    }
    let joined = words.join(" ");
    joined.trim_matches(|c: char| c == '.' || c == ' ').to_string()
}

/// Where a file goes in its library, as (folder, file name): "Heat (1995)" and
/// "Heat (1995) Bluray-1080p.mkv"; "Dark (2017)/Season 01" and
/// "Dark (2017) - S01E02 - Lies Bluray-1080p.mkv"; for a file of two episodes
/// "Dark (2017) - S01E02-E03 Bluray-1080p.mkv". `title_folder` is the title's folder, which is
/// also how each file name starts. Without season folders every episode is in the title's folder.
pub fn library_name(
    title_folder: &str,
    season_folders: bool,
    episodes: &[(i64, i64, Option<String>)],
    quality: Option<&str>,
    extension: &str,
) -> (String, String) {
    let quality_part = quality.map(|q| format!(" {q}")).unwrap_or_default();
    let tail = format!("{quality_part}.{extension}");
    let season_folder = |season: &i64| {
        if season_folders { season_folder(title_folder, *season) } else { title_folder.to_string() }
    };
    match episodes {
        [] => (title_folder.to_string(), file_name_within(title_folder, "", None, &tail)),
        [(season, number, name)] => {
            let episode_name = name.as_deref().map(|n| movie_name(n, None)).filter(|n| n != "Untitled");
            (
                season_folder(season),
                file_name_within(title_folder, &format!(" - S{season:02}E{number:02}"), episode_name.as_deref(), &tail),
            )
        }
        [(season, first, _), .., (_, last, _)] => (
            season_folder(season),
            file_name_within(title_folder, &format!(" - S{season:02}E{first:02}-E{last:02}"), None, &tail),
        ),
    }
}

/// "Dark (2017)/Season 01": the folder of a season in its title's folder. Specials are season 0.
pub fn season_folder(title_folder: &str, season: i64) -> String {
    format!("{title_folder}/Season {season:02}")
}

/// "Heat (1995)", safe as a file or folder name on every platform: see [`clean_name`].
pub fn movie_name(title: &str, year: Option<i64>) -> String {
    let cleaned = clean_name(title);
    let cleaned = if cleaned.is_empty() { "Untitled".to_string() } else { cleaned };
    match year {
        Some(y) => format!("{cleaned} ({y})"),
        None => cleaned,
    }
}

/// The longest a file or folder name made by AlphaReign may be, in bytes. File systems allow
/// 255; the rest leaves room for a subtitle beside the video (".en.forced.srt").
pub const MAX_NAME_BYTES: usize = 240;

/// `text` cut to at most `max` bytes, never inside a character, without spaces, dots or dashes
/// left dangling at the end.
fn cut_to_bytes(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].trim_end_matches([' ', '.', '-', ','])
}

/// [`movie_name`] for a folder: the name is cut so that the folder name, year and all, fits.
pub fn folder_name(title: &str, year: Option<i64>) -> String {
    let year_part = year.map(|y| format!(" ({y})")).unwrap_or_default();
    let full = movie_name(title, None);
    let name = cut_to_bytes(&full, MAX_NAME_BYTES - year_part.len());
    format!("{name}{year_part}")
}

/// "Series (2017) - S01E02 - Episode name Bluray-1080p.mkv" within [`MAX_NAME_BYTES`]. The
/// episode name is cut first, then the series name; the episode number and `tail` (quality and
/// extension) always stay whole.
fn file_name_within(series: &str, code: &str, episode_name: Option<&str>, tail: &str) -> String {
    let series = cut_to_bytes(series, MAX_NAME_BYTES.saturating_sub(code.len() + tail.len()));
    let room = MAX_NAME_BYTES.saturating_sub(series.len() + code.len() + tail.len() + " - ".len());
    let name_part = episode_name
        .map(|name| cut_to_bytes(name, room))
        .filter(|name| !name.is_empty())
        .map(|name| format!(" - {name}"))
        .unwrap_or_default();
    format!("{series}{code}{name_part}{tail}")
}

fn walk(folder: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        // Symbolic links are not followed: a download must not reach outside its folder.
        let Ok(kind) = entry.file_type() else { continue };
        // Not into our own hidden folders: replaced files and kept versions are no new films.
        let ours = entry.file_name().to_string_lossy().starts_with(HIDDEN_FOLDERS);
        if kind.is_dir() && depth < 4 && !ours {
            walk(&path, depth + 1, out);
        } else if kind.is_file() {
            out.push(path);
        }
    }
}

/// Whether a file is a video, by its name.
pub fn is_video_name(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, end)| VIDEO_EXTENSIONS.contains(&end.to_lowercase().as_str()))
}

/// Every video file in a download folder that is large enough and not a sample, in name order.
pub fn video_files(folder: &Path, min_bytes: u64) -> Vec<PathBuf> {
    let mut files = Vec::new();
    walk(folder, 0, &mut files);
    let mut videos: Vec<PathBuf> = files
        .into_iter()
        .filter(|path| {
            path.extension().is_some_and(|e| VIDEO_EXTENSIONS.contains(&e.to_string_lossy().to_lowercase().as_str()))
        })
        .filter(|path| !path.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase().contains("sample")))
        .filter(|path| std::fs::metadata(path).is_ok_and(|m| m.len() >= min_bytes))
        .collect();
    videos.sort();
    videos
}

/// The movie or episode in a download folder: the largest video file that is not a sample.
pub fn find_video_file(folder: &Path, min_bytes: u64) -> ImportResult<PathBuf> {
    let mut files = Vec::new();
    walk(folder, 0, &mut files);
    let mut videos: Vec<(u64, PathBuf)> = files
        .into_iter()
        .filter(|path| {
            path.extension().is_some_and(|e| VIDEO_EXTENSIONS.contains(&e.to_string_lossy().to_lowercase().as_str()))
        })
        .filter_map(|path| std::fs::metadata(&path).ok().map(|m| (m.len(), path)))
        .collect();
    videos.sort_by_key(|video| std::cmp::Reverse(video.0));
    let Some((size, largest)) = videos.into_iter().next() else {
        return Err(ImportError::Unusable(NO_VIDEO_FILE.into()));
    };
    let name = largest.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    if size < min_bytes || name.contains("sample") {
        return Err(ImportError::Unusable(format!(
            "The largest video in the download is {} MB, which is a sample and not the real file.",
            size / 1_048_576
        )));
    }
    Ok(largest)
}

/// Whether a folder in an album is one of its discs: "CD1", "Disc 2", "disk-03".
fn is_disc_folder(name: &str) -> bool {
    let name = name.to_lowercase();
    ["cd", "disc", "disk"].iter().any(|word| {
        name.strip_prefix(word).is_some_and(|rest| {
            let number = rest.trim_start_matches([' ', '-', '_', '.']);
            number.starts_with(|c: char| c.is_ascii_digit())
        })
    })
}

/// The album folder of a track that is in a disc folder: `Artist/Album/CD 1/01.flac`.
fn disc_album(path: &str) -> Option<String> {
    let parts: Vec<&str> = path.split('/').collect();
    (parts.len() == 4 && is_disc_folder(parts[2])).then(|| parts[..2].join("/"))
}

/// The name of a file as a part of a hidden one, which has to fit on the disk too. Two long names stay two.
fn hidden_stem(file: &Path) -> String {
    use std::hash::{Hash, Hasher};
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    if name.len() <= 200 {
        return name;
    }
    let mut hash = std::hash::DefaultHasher::new();
    name.hash(&mut hash);
    format!("{} {:016x}", cut_to_bytes(&name, 180), hash.finish())
}

/// A hidden name beside a file that nothing has. One that a kill left can be a second name of the file of a download: a
/// copy on it would empty both. The process can have the same number again, in a container it always has.
fn temp_part_path(to: &Path) -> PathBuf {
    static NEXT_PART: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let name = hidden_stem(to);
    loop {
        let seq = NEXT_PART.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let part = to.with_file_name(format!(".{name}.{}.{seq}.part", std::process::id()));
        if std::fs::symlink_metadata(&part).is_err() {
            return part;
        }
    }
}

/// Put a file in the library and leave the original where it is. On the same filesystem this
/// is a hard link: one file on disk under two names, with no second copy. Else it is a copy.
fn link_or_copy(from: &Path, to: &Path) -> std::io::Result<()> {
    // Made under another name first: what is at `to` stays until the new file is whole.
    let partial = temp_part_path(to);
    if std::fs::hard_link(from, &partial).is_err()
        && let Err(err) = std::fs::copy(from, &partial)
    {
        let _ = std::fs::remove_file(&partial);
        return Err(err);
    }
    let renamed = std::fs::rename(&partial, to);
    // When `to` is this very file already, renaming one link onto the other leaves both.
    let _ = std::fs::remove_file(&partial);
    renamed?;
    readable_by_all(to);
    Ok(())
}

/// Let every user read a file that came into a library, and its owner change it. A file keeps
/// the mode its archive gave it, which is often for the owner and group alone, and a media
/// server that runs as another user could then not play it. Failing to change it is no error.
fn readable_by_all(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(path) {
            let mode = meta.permissions().mode();
            let wanted = mode | 0o644;
            if wanted != mode {
                let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(wanted));
            }
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Whether a folder has a file of this name, or one that goes with it: with another ending, or its subtitles.
fn has_named(folder: &Path, stem: &str) -> std::io::Result<bool> {
    let start = format!("{}.", stem.to_lowercase());
    match std::fs::read_dir(folder) {
        Ok(mut entries) => entries.try_fold(false, |found, entry| {
            Ok(found || entry?.file_name().to_string_lossy().to_lowercase().starts_with(&start))
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

impl Importer {
    /// A name for the library file at `relative` in the folder of a day for kept ones, which is made. Nothing has the
    /// name, on the disk or in the records: a file can be away for the moment. Only for one who holds [`switch::one`]
    /// until the name is written down or taken; and the step that lays the file there never writes over another.
    fn kept_name(&self, library_root: &Path, relative: &str, day: &Path) -> ImportResult<PathBuf> {
        let wanted = day.join(relative);
        let folder = wanted.parent().unwrap_or(day);
        let stem = wanted.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let extension = wanted.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
        std::fs::create_dir_all(folder)?;
        ar_db::hide_folder(&library_root.join(REPLACED_FOLDER));
        let time = now();
        let with = |what: String| {
            let most = MAX_NAME_BYTES.saturating_sub(what.len() + extension.len());
            format!("{}{what}", cut_to_bytes(&stem, most))
        };
        let mut names = std::iter::once(stem.clone())
            .chain(std::iter::once(with(format!(" (replaced {time})"))))
            .chain((2..).map(|n| with(format!(" (replaced {time} {n})"))));
        loop {
            let name = names.next().unwrap_or_default();
            if !has_named(folder, &name)? && !self.is_kept_name(library_root, &folder.join(&name))? {
                return Ok(folder.join(format!("{name}{extension}")));
            }
        }
    }

    /// Whether a record has a kept file of this name, which is without its ending. In any library: a title can have moved
    /// to another one, and its kept files stay.
    fn is_kept_name(&self, library_root: &Path, name: &Path) -> ImportResult<bool> {
        let Ok(inside) = name.strip_prefix(library_root) else { return Ok(false) };
        Ok(self.db.read()?.query_row(
            "SELECT EXISTS (SELECT 1 FROM media_file WHERE substr(kept_path, 1, length(?1)) = ?1 COLLATE NOCASE)
                 OR EXISTS (SELECT 1 FROM file_switch WHERE substr(kept, 1, length(?1)) = ?1 COLLATE NOCASE)
                 OR EXISTS (SELECT 1 FROM file_old WHERE substr(kept, 1, length(?1)) = ?1 COLLATE NOCASE)",
            [format!("{}.", inside.to_string_lossy())],
            |r| r.get(0),
        )?)
    }
}

/// Lay a copy of the subtitles beside a video beside another. What is there already stays.
fn copy_subtitles(file: &Path, to: &Path) {
    let (from, to) = (file.with_extension(""), to.with_extension(""));
    for subtitle in ar_catalog::subtitle_siblings(file) {
        let name = subtitle.to_string_lossy().into_owned();
        let Some(ending) = name.strip_prefix(&*from.to_string_lossy()) else { continue };
        let copy = PathBuf::from(format!("{}{ending}", to.display()));
        let Ok(mut new) = std::fs::File::create_new(&copy) else { continue };
        let copied = std::fs::File::open(&subtitle).and_then(|mut old| std::io::copy(&mut old, &mut new));
        if let Err(error) = copied {
            tracing::warn!(file = %subtitle.display(), %error, "a subtitle file could not be kept with its video");
            let _ = std::fs::remove_file(&copy);
        }
    }
}

/// Move a video and the subtitles named like it. Nothing is written over: a subtitle whose name is taken stays.
fn move_with_subtitles(file: &Path, to: &Path) -> std::io::Result<()> {
    let file_stem = file.with_extension("");
    let to_stem = to.with_extension("");
    for subtitle in ar_catalog::subtitle_siblings(file) {
        let name = subtitle.to_string_lossy().into_owned();
        if let Some(ending) = name.strip_prefix(&*file_stem.to_string_lossy())
            && let Err(error) = move_new(&subtitle, &PathBuf::from(format!("{}{ending}", to_stem.display())))
        {
            tracing::warn!(file = %name, %error, "a subtitle file could not go with its video");
        }
    }
    move_new(file, to)
}

/// Delete a video and the subtitles named like it.
fn remove_with_subtitles(file: &Path) {
    for subtitle in ar_catalog::subtitle_siblings(file) {
        let _ = std::fs::remove_file(subtitle);
    }
    if let Err(error) = std::fs::remove_file(file) {
        tracing::warn!(file = %file.display(), %error, "a replaced file could not be deleted");
    }
}

/// Put a file that was set aside back to where it was.
fn put_back(aside: &Path, to: &Path) -> std::io::Result<()> {
    move_with_subtitles(aside, to)
}

/// Move a file to a name that nothing has. What is there is never written over.
fn move_new(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::io::ErrorKind::{AlreadyExists, NotFound};
    match ar_db::names::rename_new(from, to) {
        Ok(()) => {}
        Err(error) if matches!(error.kind(), AlreadyExists | NotFound) => return Err(error),
        // To another disk.
        Err(_) => {
            switch::copy(from, to)?;
            std::fs::remove_file(from)?;
        }
    }
    readable_by_all(to);
    Ok(())
}

/// Move a file. On the same filesystem this is instant; across filesystems it copies, then removes.
/// What is at `to` is replaced, and stays until the new file is whole.
fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    if !rename_to(from, to)? {
        let partial = temp_part_path(to);
        if let Err(err) = std::fs::copy(from, &partial).and_then(|_| std::fs::rename(&partial, to)) {
            let _ = std::fs::remove_file(&partial);
            return Err(err);
        }
        std::fs::remove_file(from)?;
        readable_by_all(to);
    }
    Ok(())
}

/// Move a file by its name alone. False: that does not go, as to another disk, and it is where it was.
fn rename_to(from: &Path, to: &Path) -> std::io::Result<bool> {
    if std::fs::rename(from, to).is_err() {
        return Ok(false);
    }
    // Two names of one file: the rename changed nothing, and the old name is still there.
    if from.exists() && !crate::rename::same_entry(from, to) {
        std::fs::remove_file(from)?;
    }
    readable_by_all(to);
    Ok(true)
}

// ----- files that were there before AlphaReign ------------------------------------------------

/// Job that looks through a library folder for files AlphaReign does not know yet.
pub const JOB_LIBRARY_SCAN: &str = "library_scan";

/// What a look through a library folder found.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanReport {
    pub library_id: i64,
    /// Video files in the folder.
    pub files: usize,
    /// Files AlphaReign knew already.
    pub known: usize,
    /// Files that were put in the catalogue now.
    pub added: usize,
    /// Files AlphaReign could not match to a title, with the reason. At most 200 are listed.
    pub unmatched: Vec<(String, String)>,
}

/// "Heat (1995)" or "Heat.1995.1080p.BluRay.x264-GRP" to a name and a year.
pub fn name_and_year(text: &str) -> (String, Option<i64>) {
    if let Some(parsed) = ar_parser::parse_movie(text)
        && parsed.year.is_some()
    {
        return (parsed.title, parsed.year.map(i64::from));
    }
    // "Name (1995)" with nothing after the year that looks like a release name.
    let cleaned = text.replace(['.', '_'], " ");
    let trimmed = cleaned.trim();
    if let Some(open) = trimmed.rfind('(')
        && let Some(year) = trimmed.get(open + 1..open + 5).and_then(|y| y.parse::<i64>().ok())
        && (1880..=2100).contains(&year)
    {
        return (trimmed[..open].trim().to_string(), Some(year));
    }
    (trimmed.to_string(), None)
}

fn same_name(a: &str, b: &str) -> bool {
    ar_parser::normalize_title(a) == ar_parser::normalize_title(b)
}

impl Importer {
    /// Look through a library's folder and put every video file AlphaReign does not know in the
    /// catalogue, where it is. Files are not moved or renamed.
    pub async fn scan_library(&self, library_id: i64) -> ImportResult<ScanReport> {
        let library = self.catalog.library(library_id)?;
        let root = self.catalog.library_path(&library);
        let series = library.kind == "series" || library.kind == "anime";
        let mut report = ScanReport { library_id, ..Default::default() };
        if library.kind == "music" {
            self.scan_music(&library, &root, &mut report).await?;
            return self.finish_scan(&library, report);
        }

        let known: std::collections::HashSet<String> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare("SELECT path FROM media_file WHERE library_id = ?1 AND deleted_at IS NULL")?;
            stmt.query_map([library_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        // One search at TMDB for each folder name, not for each file.
        let mut titles: std::collections::HashMap<String, Result<i64, String>> = std::collections::HashMap::new();

        for file in video_files(&root, if series { MIN_EPISODE_BYTES } else { MIN_MOVIE_BYTES }) {
            report.files += 1;
            let Ok(inside) = file.strip_prefix(&root) else { continue };
            let relative = inside.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
            if relative.split('/').any(|part| part == REPLACED_FOLDER || part.contains(".converting.")) {
                continue;
            }
            if known.contains(&relative) {
                report.known += 1;
                continue;
            }
            let file_name = file.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            // The first folder under the library names the title: "Heat (1995)" or "Dark (2017)".
            let top_folder = inside
                .components()
                .next()
                .filter(|_| inside.components().count() > 1)
                .map(|c| c.as_os_str().to_string_lossy().into_owned());
            let outcome = if series {
                self.scan_episode(&library, &relative, &file, &file_name, top_folder.as_deref(), &mut titles).await
            } else {
                self.scan_movie(&library, &relative, &file, &file_name, top_folder.as_deref(), &mut titles).await
            };
            match outcome {
                Ok(()) => report.added += 1,
                Err(ScanMiss::Skip(reason)) => {
                    if report.unmatched.len() < 200 {
                        report.unmatched.push((relative, reason));
                    }
                }
                Err(ScanMiss::Stop(error)) => return Err(error),
            }
        }
        self.finish_scan(&library, report)
    }

    fn finish_scan(&self, library: &ar_catalog::Library, report: ScanReport) -> ImportResult<ScanReport> {
        if report.added > 0 {
            self.lifecycle.record(
                "imported",
                None,
                None,
                None,
                &format!("Found {} files that were already in {}", report.added, library.name),
            )?;
            self.jobs.enqueue(JOB_LIBRARY_CHANGED, json!({"libraryId": library.id}), 5).map_err(ImportError::Db)?;
        }
        Ok(report)
    }

    /// Look through a music library. An album is a folder of sound files two levels down:
    /// `Artist/Album (Year)/01 - Track.flac`. The artist is found at MusicBrainz by the name of
    /// the first folder, the album among the artist's albums by the name of the second.
    async fn scan_music(
        &self,
        library: &ar_catalog::Library,
        root: &Path,
        report: &mut ScanReport,
    ) -> ImportResult<()> {
        let known: std::collections::HashSet<String> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare("SELECT path FROM media_file WHERE library_id = ?1 AND deleted_at IS NULL")?;
            stmt.query_map([library.id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        let mut files = Vec::new();
        walk(root, 0, &mut files);
        files.sort();
        // Album folder (relative) to its sound files (relative path and size).
        let mut albums: std::collections::BTreeMap<String, Vec<(String, u64)>> = std::collections::BTreeMap::new();
        for file in files {
            let is_sound = file
                .extension()
                .is_some_and(|e| AUDIO_EXTENSIONS.contains(&e.to_string_lossy().to_lowercase().as_str()));
            let Ok(inside) = file.strip_prefix(root) else { continue };
            if !is_sound {
                continue;
            }
            report.files += 1;
            let parts: Vec<String> =
                inside.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
            let relative = parts.join("/");
            if known.contains(&relative) {
                report.known += 1;
                continue;
            }
            let size = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
            // The discs of an album (`Artist/Album/CD 1/track.flac`) are one album. Another folder in it,
            // such as `MP3` beside `FLAC`, is another copy and is looked at by itself.
            let folder = if parts.len() == 4 && is_disc_folder(&parts[2]) {
                parts[..2].join("/")
            } else {
                parts[..parts.len().saturating_sub(1)].join("/")
            };
            albums.entry(folder).or_default().push((relative, size));
        }
        // One search at MusicBrainz for each artist folder.
        let mut artists: std::collections::HashMap<String, Result<i64, String>> = std::collections::HashMap::new();
        for (folder, tracks) in albums {
            let miss = |reason: String, report: &mut ScanReport| {
                if report.unmatched.len() < 200 {
                    report.unmatched.push((folder.clone(), reason));
                }
            };
            let parts: Vec<&str> = folder.split('/').collect();
            let [artist_folder, album_folder, ..] = parts.as_slice() else {
                miss("it is not in an artist folder and an album folder".into(), report);
                continue;
            };
            let title_id = match artists.get(*artist_folder) {
                Some(found) => found.clone(),
                None => {
                    let found = self.artist_for(library.id, artist_folder).await;
                    artists.insert(artist_folder.to_string(), found.clone());
                    found
                }
            };
            let title_id = match title_id {
                Ok(id) => id,
                Err(reason) => {
                    miss(reason, report);
                    continue;
                }
            };
            let title = self.catalog.title(title_id)?;
            let (album_name, _) = name_and_year(album_folder);
            // "Album [FLAC]" and "Album (Deluxe Edition)" are the album with words added.
            let plain = album_name.split(['[', '(']).next().unwrap_or(&album_name).trim().to_string();
            let item = title.items.iter().filter(|i| i.kind == "album").find(|i| {
                i.name.as_deref().is_some_and(|name| same_name(name, &album_name) || same_name(name, &plain))
            });
            let Some(item) = item else {
                miss(format!("MusicBrainz lists no album “{album_name}” for {}", title.name), report);
                continue;
            };
            let its_files: Vec<String> = {
                let conn = self.db.read()?;
                let mut stmt = conn.prepare("SELECT path FROM media_file WHERE item_id = ?1 AND deleted_at IS NULL")?;
                stmt.query_map([item.id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
            };
            // More discs of the album that is known, in the same folder, are taken in.
            let more_discs = !its_files.is_empty()
                && its_files.iter().all(|path| disc_album(path).is_some_and(|album| album == folder))
                && tracks.iter().all(|(path, _)| disc_album(path).is_some_and(|album| album == folder));
            if !its_files.is_empty() && !more_discs {
                miss("AlphaReign already has files for this album in another folder".into(), report);
                continue;
            }
            let state = self.lifecycle.item_state(item.id)?;
            if !more_discs && !state.can_become(ItemState::OnDisk) {
                miss(format!("the album is {} in AlphaReign", state.as_str().replace('_', " ")), report);
                continue;
            }
            let lossless = tracks.iter().any(|(path, _)| {
                ["flac", "alac", "wav", "ape", "wv"]
                    .iter()
                    .any(|ending| path.to_lowercase().ends_with(&format!(".{ending}")))
            });
            {
                let mut conn = self.db.write();
                let tx = conn.transaction()?;
                for (relative, size) in &tracks {
                    tx.execute(
                        "INSERT INTO media_file (item_id, library_id, path, size_bytes, quality, release_name, added_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                        params![item.id, library.id, relative, *size as i64, if lossless { "FLAC" } else { "MP3" }, album_folder, file_date(&root.join(relative))],
                    )?;
                }
                tx.commit()?;
            }
            if !more_discs {
                self.lifecycle.transition(item.id, ItemState::OnDisk, None)?;
            }
            report.added += tracks.len();
        }
        Ok(())
    }

    /// The artist in this library for a folder name, added from MusicBrainz when new.
    async fn artist_for(&self, library_id: i64, name: &str) -> Result<i64, String> {
        let known: Vec<(i64, String)> = {
            let conn = self.db.read().map_err(|e| e.to_string())?;
            let mut stmt = conn
                .prepare("SELECT id, name FROM title WHERE library_id = ?1 AND kind = 'artist'")
                .map_err(|e| e.to_string())?;
            stmt.query_map([library_id], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(|e| e.to_string())?
                .collect::<rusqlite::Result<_>>()
                .map_err(|e| e.to_string())?
        };
        if let Some((id, _)) = known.iter().find(|(_, known)| same_name(known, name)) {
            return Ok(*id);
        }
        let found = self
            .catalog
            .musicbrainz()
            .search_artists(name)
            .await
            .map_err(|e| format!("MusicBrainz could not be asked: {e}"))?;
        // The search is by likeness; only an artist of this very name is taken.
        let artist = found
            .iter()
            .find(|artist| same_name(&artist.name, name))
            .ok_or_else(|| format!("MusicBrainz has no artist “{name}”"))?;
        self.catalog
            .add_artist(&artist.id, library_id)
            .await
            .map(|title| title.id)
            .map_err(|e| format!("the artist could not be added: {e}"))
    }

    /// Put a file in the catalogue that was identified by its content and not by its name.
    ///
    /// `title_id` is the series when AlphaReign knows it already. Else the series with the TVDB id
    /// `tvdb_id` in this library is taken, else TMDB is searched by each of `names`.
    /// `season` is the season the episode is in, or `None` when `number` counts from the first
    /// episode of the series. Returns the series it was put in.
    #[allow(clippy::too_many_arguments)]
    pub async fn place_identified(
        &self,
        library_id: i64,
        relative: &str,
        title_id: Option<i64>,
        tvdb_id: Option<&str>,
        names: &[String],
        season: Option<i64>,
        number: i64,
    ) -> Result<i64, String> {
        let library = self.catalog.library(library_id).map_err(|e| e.to_string())?;
        let file = self.catalog.library_path(&library).join(relative);
        let by_tvdb = |tvdb: &str| -> Result<Option<i64>, String> {
            self.db
                .read()
                .map_err(|e| e.to_string())?
                .query_row(
                    "SELECT t.id FROM title t JOIN external_id e ON e.title_id = t.id
                      WHERE t.library_id = ?1 AND e.source = 'tvdb' AND e.value = ?2 LIMIT 1",
                    params![library_id, tvdb],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| e.to_string())
        };
        let mut title_id = match (title_id, tvdb_id) {
            (Some(id), _) => Some(id),
            (None, Some(tvdb)) => by_tvdb(tvdb)?,
            (None, None) => None,
        };
        if title_id.is_none() {
            let mut titles = std::collections::HashMap::new();
            let mut why = "AniDB gave no name to search TMDB with".to_string();
            for name in names.iter().filter(|n| !n.trim().is_empty()) {
                match self.title_for(library_id, true, name, &mut titles).await {
                    Ok(id) => {
                        title_id = Some(id);
                        break;
                    }
                    Err(ScanMiss::Skip(reason)) => why = reason,
                    Err(ScanMiss::Stop(error)) => return Err(error.to_string()),
                }
            }
            if title_id.is_none() {
                return Err(why);
            }
        }
        let title_id = title_id.expect("set above");
        let title = self.catalog.title(title_id).map_err(|e| e.to_string())?;
        let in_order: Vec<&ar_catalog::Item> =
            title.items.iter().filter(|i| i.kind == "episode" && i.season_number.unwrap_or(0) > 0).collect();
        let item = match season {
            Some(season) => {
                title.items.iter().find(|i| i.season_number == Some(season) && i.episode_number == Some(number))
            }
            None => usize::try_from(number - 1).ok().and_then(|at| in_order.get(at).copied()),
        };
        let Some(item) = item else {
            return Err(match season {
                Some(season) => format!("{} has no season {season} episode {number} at TMDB", title.name),
                None => format!("{} has no episode {number} at TMDB", title.name),
            });
        };
        let file_name = file.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match self.record_found(library_id, item.id, relative, &file, &file_name, None) {
            Ok(()) => Ok(title_id),
            Err(ScanMiss::Skip(reason)) => Err(reason),
            Err(ScanMiss::Stop(error)) => Err(error.to_string()),
        }
    }

    /// A title of this library with that name, when there is exactly one. A year in the name
    /// must fit the title's year.
    fn title_in_library(
        &self,
        library_id: i64,
        series: bool,
        name: &str,
        year: Option<i64>,
    ) -> Result<Option<i64>, String> {
        type Row = (i64, String, Option<String>, Option<i64>);
        let rows: Vec<Row> = {
            let conn = self.db.read().map_err(|e| e.to_string())?;
            let mut stmt = conn
                .prepare("SELECT id, name, original_name, year FROM title WHERE library_id = ?1 AND kind = ?2")
                .map_err(|e| e.to_string())?;
            stmt.query_map(params![library_id, if series { "series" } else { "movie" }], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<_>>()
            .map_err(|e| e.to_string())?
        };
        let mut fitting = rows.iter().filter(|(_, title, original, title_year)| {
            (same_name(title, name) || original.as_deref().is_some_and(|o| same_name(o, name)))
                && match (year, title_year) {
                    (Some(want), Some(got)) => (want - got).abs() <= 1,
                    _ => true,
                }
        });
        match (fitting.next(), fitting.next()) {
            (Some(only), None) => Ok(Some(only.0)),
            _ => Ok(None),
        }
    }

    /// Which title a folder or file name tells of, in the library or else at TMDB. Nothing is added. The inner error
    /// says why no title fits; the outer one that TMDB could not be asked.
    pub async fn find_by_name(
        &self,
        library_id: Option<i64>,
        series: bool,
        key: &str,
    ) -> Result<Result<Found, String>, CatalogError> {
        let (name, year) = name_and_year(key);
        let tmdb = self.catalog.tmdb();
        if name.is_empty() {
            return Ok(Err("its name could not be read".to_string()));
        }
        // A title of that name that is in this library already is the one: TMDB is not asked.
        if let Some(library_id) = library_id {
            match self.title_in_library(library_id, series, &name, year) {
                Ok(Some(id)) => return Ok(Ok(Found::Here(id))),
                Ok(None) => {}
                Err(why) => return Ok(Err(why)),
            }
        }
        // (TMDB id, name, original name, year) of each search result.
        let results: Vec<(i64, String, Option<String>, Option<i64>)> = if series {
            let shows = tmdb.search_shows(&name).await?;
            shows.into_iter().map(|s| (s.id, s.name.clone(), s.original_name.clone(), s.year())).collect()
        } else {
            let movies = tmdb.search_movies(&name).await?;
            movies.into_iter().map(|m| (m.id, m.title.clone(), m.original_title.clone(), m.year())).collect()
        };
        let year_fits = |candidate: Option<i64>| match (year, candidate) {
            (Some(want), Some(got)) => (want - got).abs() <= 1,
            // With no year in the name, the name alone must decide.
            (None, _) => true,
            (Some(_), None) => false,
        };
        Ok(results
            .iter()
            .find(|(_, title, original, y)| {
                year_fits(*y) && (same_name(title, &name) || original.as_deref().is_some_and(|o| same_name(o, &name)))
            })
            // A name written a little differently is taken when the year is given and fits.
            .or_else(|| results.iter().find(|(_, _, _, y)| year.is_some() && year_fits(*y)))
            .map(|found| Found::AtTmdb(found.0))
            .ok_or_else(|| {
                format!("TMDB has no title “{name}”{}", year.map(|y| format!(" of {y}")).unwrap_or_default())
            }))
    }

    /// The catalogue title for a name, added from TMDB when it is new. Remembered by `key`.
    async fn title_for(
        &self,
        library_id: i64,
        series: bool,
        key: &str,
        titles: &mut std::collections::HashMap<String, Result<i64, String>>,
    ) -> Result<i64, ScanMiss> {
        if let Some(found) = titles.get(key) {
            return found.clone().map_err(ScanMiss::Skip);
        }
        let found: Result<i64, String> = async {
            let found = self
                .find_by_name(Some(library_id), series, key)
                .await
                .map_err(|e| format!("TMDB could not be asked: {e}"))??;
            let tmdb = match found {
                Found::Here(id) => return Ok(id),
                Found::AtTmdb(tmdb) => tmdb,
            };
            let title = if series {
                self.catalog.add_series(tmdb, library_id).await
            } else {
                self.catalog.add_movie(tmdb, library_id).await
            }
            .map_err(|e| format!("the title could not be added: {e}"))?;
            Ok(title.id)
        }
        .await;
        titles.insert(key.to_string(), found.clone());
        found.map_err(ScanMiss::Skip)
    }

    /// Take a file where it is for an item, for the import (docs/takeover.md). `added_at` is the day it was added as
    /// the apps tell it. Whoever calls this has marked the library as one the import took files from, so the item is
    /// left alone before its file is known. The inner error says why it was not taken.
    pub fn take_where_it_is(
        &self,
        library_id: i64,
        item_id: i64,
        relative: &str,
        added_at: Option<i64>,
    ) -> ImportResult<Result<(), String>> {
        let library = self.catalog.library(library_id)?;
        let root = self.catalog.library_path(&library);
        let file = root.join(relative);
        if !file.is_file() {
            return Ok(Err("the file is not there any more".into()));
        }
        if hands_off::item(&self.db, item_id)? {
            // The old app replaced or renamed what it had. Nothing is deleted: the old file is gone already.
            let old: Vec<(i64, String)> = {
                let conn = self.db.read()?;
                let mut stmt = conn.prepare(
                    "SELECT id, path FROM media_file WHERE item_id = ?1 AND library_id = ?2 AND deleted_at IS NULL",
                )?;
                stmt.query_map([item_id, library_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<rusqlite::Result<_>>()?
            };
            for (id, path) in old {
                if path != relative && !root.join(path).exists() {
                    self.db.write().execute("UPDATE media_file SET deleted_at = ?1 WHERE id = ?2", [now(), id])?;
                }
            }
        }
        let release = file.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match self.record_found(library_id, item_id, relative, &file, &release, added_at) {
            Ok(()) => Ok(Ok(())),
            Err(ScanMiss::Skip(why)) => Ok(Err(why)),
            Err(ScanMiss::Stop(error)) => Err(error),
        }
    }

    /// Record a file that is already in its place for an item, and mark the item on disk.
    fn record_found(
        &self,
        library_id: i64,
        item_id: i64,
        relative: &str,
        file: &Path,
        release: &str,
        added_at: Option<i64>,
    ) -> Result<(), ScanMiss> {
        let stop = |e: ImportError| ScanMiss::Stop(e);
        let state = self.lifecycle.item_state(item_id).map_err(|e| stop(e.into()))?;
        let has_file: i64 = self
            .db
            .read()
            .map_err(|e| stop(e.into()))?
            .query_row("SELECT count(*) FROM media_file WHERE item_id = ?1 AND deleted_at IS NULL", [item_id], |r| {
                r.get(0)
            })
            .map_err(|e| stop(e.into()))?;
        if has_file > 0 {
            return Err(ScanMiss::Skip("AlphaReign already has another file for this title or episode".into()));
        }
        // On disk without a file: the one it had was replaced by the old app.
        let replaced = matches!(state, ItemState::OnDisk | ItemState::Watched);
        if !replaced && !state.can_become(ItemState::OnDisk) {
            return Err(ScanMiss::Skip(format!("the title is {} in AlphaReign", state.as_str().replace('_', " "))));
        }
        if hands_off::library(&self.db, library_id).map_err(|e| stop(e.into()))? {
            // The old app put it there: it is left alone like what the import brought.
            self.db
                .write()
                .execute(
                    "INSERT OR IGNORE INTO hands_off_item (item_id, at)
                     SELECT ?1, ?2 WHERE NOT EXISTS (SELECT 1 FROM hands_off WHERE item_id = ?1)",
                    [item_id, now()],
                )
                .map_err(|e| stop(e.into()))?;
        }
        let size = std::fs::metadata(file).map(|m| m.len()).unwrap_or(0);
        let parsed = ar_parser::parse_movie(release);
        let quality = parsed.as_ref().map(|p| p.quality.to_string()).filter(|q| q != "Unknown");
        self.db
            .write()
            .execute(
                "INSERT INTO media_file (item_id, library_id, path, size_bytes, quality, release_name, release_group, added_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    item_id,
                    library_id,
                    relative,
                    size as i64,
                    quality,
                    release,
                    parsed.and_then(|p| p.release_group),
                    added_at.unwrap_or_else(|| file_date(file))
                ],
            )
            .map_err(|e| stop(e.into()))?;
        if !replaced {
            self.lifecycle.transition(item_id, ItemState::OnDisk, None).map_err(|e| stop(e.into()))?;
        }
        Ok(())
    }

    async fn scan_movie(
        &self,
        library: &ar_catalog::Library,
        relative: &str,
        file: &Path,
        file_name: &str,
        top_folder: Option<&str>,
        titles: &mut std::collections::HashMap<String, Result<i64, String>>,
    ) -> Result<(), ScanMiss> {
        // A folder for each movie names it best; a loose file is named by itself.
        let key = top_folder.unwrap_or(file_name);
        let title_id = self.title_for(library.id, false, key, titles).await?;
        let title = self.catalog.title(title_id).map_err(|e| ScanMiss::Stop(e.into()))?;
        let Some(item) = title.items.first() else {
            return Err(ScanMiss::Skip("the title has no item".into()));
        };
        self.record_found(library.id, item.id, relative, file, file_name, None)
    }

    async fn scan_episode(
        &self,
        library: &ar_catalog::Library,
        relative: &str,
        file: &Path,
        file_name: &str,
        top_folder: Option<&str>,
        titles: &mut std::collections::HashMap<String, Result<i64, String>>,
    ) -> Result<(), ScanMiss> {
        let anime = library.kind == "anime";
        let Some(named) = episodes_named(file_name, anime) else {
            return Err(ScanMiss::Skip("the file name names no season and episode".into()));
        };
        // The series folder names the series; a loose file is named by the start of its own name.
        let key = top_folder.map(str::to_string).unwrap_or_else(|| series_named(file_name));
        let title_id = self.title_for(library.id, true, &key, titles).await?;
        let title = self.catalog.title(title_id).map_err(|e| ScanMiss::Stop(e.into()))?;
        let mut placed = 0;
        let mut last_miss = None;
        // An episode counted from the first one is found by its place among the episodes in order.
        let in_order: Vec<&ar_catalog::Item> =
            title.items.iter().filter(|i| i.kind == "episode" && i.season_number.unwrap_or(0) > 0).collect();
        let (season_text, numbers) = match &named {
            Named::InSeason(season, numbers) => (format!("season {season} "), numbers.clone()),
            Named::FromFirst(numbers) => (String::new(), numbers.clone()),
        };
        for number in &numbers {
            let item = match &named {
                Named::InSeason(season, _) => {
                    title.items.iter().find(|i| i.season_number == Some(*season) && i.episode_number == Some(*number))
                }
                Named::FromFirst(_) => usize::try_from(*number - 1).ok().and_then(|at| in_order.get(at).copied()),
            };
            let Some(item) = item else {
                last_miss =
                    Some(ScanMiss::Skip(format!("{} has no {season_text}episode {number} at TMDB", title.name)));
                continue;
            };
            match self.record_found(library.id, item.id, relative, file, file_name, None) {
                Ok(()) => placed += 1,
                Err(ScanMiss::Stop(error)) => return Err(ScanMiss::Stop(error)),
                Err(miss) => last_miss = Some(miss),
            }
        }
        match (placed, last_miss) {
            (0, Some(miss)) => Err(miss),
            _ => Ok(()),
        }
    }
}

/// The series a loose file names: the start of its own name.
pub fn series_named(file_name: &str) -> String {
    match ar_parser::parse_episode(file_name) {
        Some(parsed) => match parsed.release.year {
            Some(year) => format!("{} ({year})", parsed.release.title),
            None => parsed.release.title.clone(),
        },
        None => ar_parser::parse_anime(file_name).map(|p| p.title).unwrap_or_default(),
    }
}

/// The episodes a file name tells of.
pub enum Named {
    /// A season and the numbers in it: S01E02.
    InSeason(i64, Vec<i64>),
    /// Numbers counted from the first episode of the series, the anime way: "- 30".
    FromFirst(Vec<i64>),
}

/// Read which episodes a file holds. The anime way of naming is only tried when `anime` says
/// the library is one, since a plain number in a name can be many other things.
pub fn episodes_named(name: &str, anime: bool) -> Option<Named> {
    if let Some(parsed) = ar_parser::parse_episode(name).filter(|p| !p.full_season && !p.episodes.is_empty()) {
        return Some(Named::InSeason(
            i64::from(parsed.season),
            parsed.episodes.iter().map(|e| i64::from(*e)).collect(),
        ));
    }
    if !anime {
        return None;
    }
    let parsed = ar_parser::parse_anime(name)?;
    let numbers: Vec<i64> = parsed.episodes.iter().map(|e| i64::from(*e)).collect();
    Some(match parsed.season {
        Some(season) => Named::InSeason(i64::from(season), numbers),
        None => Named::FromFirst(numbers),
    })
}

/// What a pack download is, for matching its files to episodes.
struct PackPlan<'a> {
    own_item: i64,
    download_id: i64,
    /// The seasons it holds, as releases number them. `None` when its name does not say.
    seasons: Option<ar_parser::PackSeasons>,
    /// The names of the series, to read a later season from a file's name ("Made Up Show IV - 12").
    names: Vec<String>,
    anime: bool,
    /// Its quality, and the profile's qualities best first.
    quality: Option<&'a str>,
    qualities: &'a [String],
    /// Only these episodes, whatever the others have: a pack the file rules took.
    only: Option<&'a [i64]>,
    /// Episodes on disk that get its file whatever its quality: they lack the dub.
    also: &'a [i64],
}

/// The quality and the group a release names. "Unknown" is no quality.
fn quality_and_group(
    parsed: Option<&ar_parser::ParsedRelease>,
    episode: bool,
    release_name: &str,
) -> (Option<String>, Option<String>) {
    let anime = if parsed.is_none() && episode { ar_parser::parse_anime_posted(release_name) } else { None };
    let quality = parsed
        .map(|p| p.quality.to_string())
        .or_else(|| anime.as_ref().map(|a| a.quality.to_string()))
        .filter(|q| q != "Unknown");
    (quality, parsed.and_then(|p| p.release_group.clone()).or_else(|| anime.and_then(|a| a.group)))
}

/// Every name a title goes by.
fn names_of(title: &ar_catalog::TitleDetail) -> Vec<String> {
    let mut names = vec![title.name.clone()];
    names.extend(title.original_name.clone());
    names.extend(title.aliases.iter().cloned());
    names
}

/// The seasons a pack holds, when a name of the series stands for a later one ("Made Up Show II S01").
fn seasons_by_name(
    seasons: Option<ar_parser::PackSeasons>,
    parsed: Option<&ar_parser::ParsedEpisode>,
    names: &[String],
) -> Option<ar_parser::PackSeasons> {
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let series = parsed.map(|p| p.release.title.as_str()).unwrap_or_default();
    match (seasons, ar_parser::season_named(series, &names)) {
        (Some(ar_parser::PackSeasons::One(own)), Some(named)) if own <= 1 => {
            Some(ar_parser::PackSeasons::One(i64::from(named)))
        }
        (seasons, _) => seasons,
    }
}

/// The day a file that was there before AlphaReign was added: its own date. One that cannot be true is the day of today.
pub fn file_date(file: &Path) -> i64 {
    const YEAR_1990: i64 = 631_152_000;
    let today = now();
    std::fs::metadata(file)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|at| at.as_secs() as i64)
        .filter(|at| (YEAR_1990..=today).contains(at))
        .unwrap_or(today)
}

/// Why a file was not taken: a reason to list it, or an error that ends the scan.
enum ScanMiss {
    Skip(String),
    Stop(ImportError),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hidden_name_that_a_kill_left_is_not_taken_again() {
        let dir = std::env::temp_dir().join(format!("ar-import-left-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (from, to) = (dir.join("new.mkv"), dir.join("film.mkv"));
        std::fs::write(&from, b"new").unwrap();
        // Second names of the download, as a process with the same number left them.
        for n in 1..200 {
            std::fs::hard_link(&from, dir.join(format!(".film.mkv.{}.{n}.part", std::process::id()))).unwrap();
        }
        link_or_copy(&from, &to).unwrap();
        assert_eq!((std::fs::read(&from).unwrap(), std::fs::read(&to).unwrap()), (b"new".to_vec(), b"new".to_vec()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_replaced_file_is_there_until_the_new_one_is_whole() {
        let dir = std::env::temp_dir().join(format!("ar-import-replace-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (from, to) = (dir.join("new.mkv"), dir.join("film.mkv"));
        std::fs::write(&to, b"old").unwrap();
        // The source is gone: the old file is not.
        assert!(move_file(&from, &to).is_err());
        assert!(link_or_copy(&from, &to).is_err());
        assert_eq!(std::fs::read(&to).unwrap(), b"old");
        std::fs::write(&from, b"new").unwrap();
        link_or_copy(&from, &to).unwrap();
        // Again, now that both names are one file.
        link_or_copy(&from, &to).unwrap();
        move_file(&from, &to).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"new");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "nothing half-made is left");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn disc_folders_are_told_from_other_folders_of_an_album() {
        for name in ["CD1", "cd 02", "Disc 1", "disk-3", "CD1 - Live"] {
            assert!(is_disc_folder(name), "{name}");
        }
        for name in ["FLAC", "MP3", "Scans", "CD", "Discography"] {
            assert!(!is_disc_folder(name), "{name}");
        }
        assert_eq!(disc_album("Pink Floyd/The Wall (1979)/CD1/01.flac").as_deref(), Some("Pink Floyd/The Wall (1979)"));
        assert_eq!(disc_album("Pink Floyd/The Wall (1979)/01.flac"), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_comes_into_a_library_can_be_read_by_every_user() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("ar-import-mode-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        for (name, moved) in [("moved", true), ("linked", false)] {
            let from = dir.join(format!("{name}.src"));
            let to = dir.join(format!("{name}.mkv"));
            std::fs::write(&from, b"x").unwrap();
            std::fs::set_permissions(&from, std::fs::Permissions::from_mode(0o640)).unwrap();
            if moved {
                move_file(&from, &to).unwrap()
            } else {
                link_or_copy(&from, &to).unwrap()
            }
            assert_eq!(mode(&to), 0o644, "{name}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn album_tags_are_written_and_the_track_keeps_its_own() {
        use lofty::file::TaggedFileExt;
        use lofty::tag::{Accessor, ItemKey};
        // The smallest sound file: a WAV header and one second of silence.
        let folder = std::env::temp_dir().join(format!("alphareign-tags-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("01 - Song.wav");
        let samples = vec![0u8; 8000];
        let mut wav = Vec::new();
        wav.extend(b"RIFF");
        wav.extend((36 + samples.len() as u32).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        wav.extend(1u16.to_le_bytes()); // PCM
        wav.extend(1u16.to_le_bytes()); // one channel
        wav.extend(8000u32.to_le_bytes()); // samples a second
        wav.extend(8000u32.to_le_bytes()); // bytes a second
        wav.extend(1u16.to_le_bytes()); // bytes a sample
        wav.extend(8u16.to_le_bytes()); // bits a sample
        wav.extend(b"data");
        wav.extend((samples.len() as u32).to_le_bytes());
        wav.extend(&samples);
        std::fs::write(&path, wav).unwrap();

        write_album_tags(&path, "The Artist", "The Album", Some(1999)).unwrap();
        let file = lofty::read_from_path(&path).unwrap();
        let tag = file.primary_tag().unwrap();
        assert_eq!(tag.album().as_deref(), Some("The Album"));
        assert_eq!(tag.get_string(ItemKey::AlbumArtist), Some("The Artist"));
        assert_eq!(tag.artist().as_deref(), Some("The Artist"));
        // A second write, for another artist, keeps the artist the track has.
        write_album_tags(&path, "Various", "The Album", None).unwrap();
        let file = lofty::read_from_path(&path).unwrap();
        assert_eq!(file.primary_tag().unwrap().artist().as_deref(), Some("The Artist"));
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn names_are_safe_on_every_platform() {
        assert_eq!(movie_name("Heat", Some(1995)), "Heat (1995)");
        assert_eq!(movie_name("Mission: Impossible", Some(1996)), "Mission - Impossible (1996)");
        assert_eq!(movie_name("Face/Off", Some(1997)), "Face Off (1997)");
        assert_eq!(movie_name("What If...?", None), "What If");
        assert_eq!(movie_name("../../etc", Some(2000)), "etc (2000)");
        assert_eq!(movie_name("???", None), "Untitled");
    }

    #[test]
    fn a_colon_and_the_other_unsafe_marks_read_well_in_a_name() {
        let cases = [
            (
                "Beheneko: The Elf-Girl's Cat Is Secretly an S-Ranked Monster!",
                "Beheneko - The Elf-Girl's Cat Is Secretly an S-Ranked Monster!",
            ),
            ("Title: Subtitle: More", "Title - Subtitle - More"),
            ("Star Wars: Episode IV - A New Hope", "Star Wars - Episode IV - A New Hope"),
            ("Re:Zero kara Hajimeru Isekai Seikatsu", "Re-Zero kara Hajimeru Isekai Seikatsu"),
            ("Re: Zero", "Re - Zero"),
            ("Title :Odd", "Title - Odd"),
            ("Ending:", "Ending"),
            (": Opening", "Opening"),
            ("Title: - Sub", "Title - Sub"),
            ("3:10 to Yuma", "3-10 to Yuma"),
            ("1:1 Scale", "1-1 Scale"),
            ("Face/Off", "Face Off"),
            ("Fate / Zero", "Fate Zero"),
            ("AC\\DC", "AC DC"),
            ("What If...?", "What If"),
            ("Who? Me", "Who Me"),
            ("M*A*S*H", "MASH"),
            ("Star *", "Star"),
            ("The \"Best\" Show", "The 'Best' Show"),
            ("Left | Right", "Left - Right"),
            ("<Infinite> Stratos", "Infinite Stratos"),
            (".hack//Sign", "hack Sign"),
            ("  Spaced   out  ", "Spaced out"),
            ("Tab\tand\nline", "Tab and line"),
        ];
        for (title, wanted) in cases {
            assert_eq!(clean_name(title), wanted, "{title}");
        }
        assert_eq!(
            folder_name("Beheneko: The Elf-Girl's Cat Is Secretly an S-Ranked Monster!", Some(2025)),
            "Beheneko - The Elf-Girl's Cat Is Secretly an S-Ranked Monster! (2025)"
        );
        // The 240-byte limit holds with the wider dashes.
        let long = "Word: ".repeat(80);
        assert!(folder_name(&long, Some(2020)).len() <= MAX_NAME_BYTES);
        let (_, file) = library_name(
            &folder_name(&long, Some(2020)),
            true,
            &[(1, 2, Some(long.clone()))],
            Some("WEB-1080p"),
            "mkv",
        );
        assert!(file.len() <= MAX_NAME_BYTES && file.ends_with(" WEB-1080p.mkv"), "{file}");
    }

    #[test]
    fn a_long_episode_name_is_cut_to_fit_the_file_system() {
        let tail = " Bluray-1080p.mkv";
        // 300 letters, and the same with letters of two and three bytes.
        for word in ["Word ", "Wört ", "言葉 "] {
            let long = word.repeat(300 / word.chars().count());
            let name = file_name_within("Made Up Show (2019)", " - S01E10", Some(&long), tail);
            assert!(name.len() <= MAX_NAME_BYTES, "{} bytes", name.len());
            assert!(name.starts_with("Made Up Show (2019) - S01E10 - "), "{name}");
            assert!(name.ends_with(tail), "{name}");
            assert!(!name.contains(" .mkv") && !name.contains("  "), "{name}");
        }
        // A short name is left whole.
        assert_eq!(
            file_name_within("Dark (2017)", " - S01E02", Some("Lies"), tail),
            "Dark (2017) - S01E02 - Lies Bluray-1080p.mkv"
        );
        // A series name too long on its own keeps the episode number and the tail.
        let name = file_name_within(&folder_name(&"Long ".repeat(80), Some(2001)), " - S01E02-E03", None, tail);
        assert!(name.len() <= MAX_NAME_BYTES && name.ends_with(" - S01E02-E03 Bluray-1080p.mkv"), "{name}");
        let folder = folder_name(&"Ünïcode ".repeat(60), Some(2001));
        assert!(
            folder.len() <= MAX_NAME_BYTES && folder.starts_with("Ünïcode") && folder.ends_with(" (2001)"),
            "{folder}"
        );
    }
}

#[cfg(test)]
mod hidden_folder_tests {
    #[test]
    fn replaced_files_and_kept_versions_are_no_new_films() {
        let root = std::env::temp_dir().join(format!("ar-import-hidden-{}", std::process::id()));
        for name in ["Film (2020)/film.mkv", ".alphareign-versions/1-1/film.mp4", ".alphareign-replaced/a/film.mkv"] {
            let file = root.join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "a film").unwrap();
        }
        assert_eq!(super::video_files(&root, 1), [root.join("Film (2020)/film.mkv")]);
        std::fs::remove_dir_all(root).unwrap();
    }
}
