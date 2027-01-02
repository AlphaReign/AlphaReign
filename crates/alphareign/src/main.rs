//! The AlphaReign binary: read the start-up config, open the database, start the job
//! queue and the HTTP server, and stop cleanly on a signal.

mod announce;
mod config;
mod log_file;
mod log_lines;
mod restore;
mod seed;

use std::net::SocketAddr;

use anyhow::{Context, Result};
use ar_db::{Db, Settings};
use ar_jobs::{JobHandler, Jobs};
use ar_server::AppState;
use async_trait::async_trait;
use clap::Parser;
use serde_json::{Value, json};
use tokio::sync::watch;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

use config::{Cli, Config};

/// Removes expired sessions and old finished jobs.
struct Housekeeping {
    db: Db,
    settings: Settings,
    jobs: Jobs,
    data_dir: std::path::PathBuf,
    /// For the libraries' folders, where replaced files are kept for a while.
    catalog: ar_catalog::Catalog,
}

#[async_trait]
impl JobHandler for Housekeeping {
    async fn run(&self, _payload: Value) -> Result<Value, String> {
        let sessions = ar_server::auth::prune_sessions(&self.db).map_err(|e| e.message)?;
        let _ = self.db.write().execute("DELETE FROM device_code WHERE expires_at < ?1", [ar_db::now()]);
        let jobs = self.jobs.prune(self.settings.get_int("jobs.history_days").max(1)).map_err(|e| e.to_string())?;
        // The notes on how indexers were asked are kept for a month; synced offline event ids for 90 days.
        let _ = self.db.write().execute("DELETE FROM indexer_query WHERE at < ?1", [ar_db::now() - 30 * 86_400]);
        let _ = self
            .db
            .write()
            .execute("DELETE FROM offline_sync_event WHERE synced_at < ?1", [ar_db::now() - 90 * 86_400]);
        // A copy of the database once a week. A failure is said and does not stop the rest.
        let keep = self.settings.get_int("backup.keep").clamp(0, 52) as usize;
        let backup = match self.db.backup(&self.data_dir.join("backups"), keep, 7 * 86_400 - 3600) {
            Ok(written) => written.map(|path| path.display().to_string()),
            Err(error) => {
                tracing::error!(%error, "the weekly backup of the database could not be written");
                None
            }
        };
        // Files replaced by an import by hand are kept for a while, then go. So do the half-written
        // files of a conversion that a stop cut off, after a day, in libraries that convert.
        let mut replaced_removed = 0;
        let mut stale_conversions = 0;
        let now = ar_db::now();
        for library in self.catalog.libraries().map_err(|e| e.to_string())? {
            let root = self.catalog.library_path(&library);
            // Those of a takeover stay until it is done, and as long again.
            if ar_lifecycle::replaced::may_go(&self.db, library.id, now).map_err(|e| e.to_string())? {
                replaced_removed += ar_import::manual::clear_replaced(&root, now).len();
            }
            if library.convert.is_some() {
                stale_conversions += clear_stale_conversions(&root);
            }
        }
        Ok(
            json!({"expiredSessions": sessions, "oldJobs": jobs, "backup": backup, "replacedRemoved": replaced_removed, "staleConversionsRemoved": stale_conversions}),
        )
    }
}

/// Remove `.converting.` temporary video files left behind when a conversion was interrupted over a day ago.
fn clear_stale_conversions(dir: &std::path::Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    let mut removed = 0;
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        let path = entry.path();
        if ft.is_dir() {
            removed += clear_stale_conversions(&path);
        } else if ft.is_file() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".converting.mkv") || name.ends_with(".converting.mp4") {
                let stale = entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| std::time::SystemTime::now().duration_since(t).ok())
                    .is_some_and(|age| age.as_secs() > 86_400);
                if stale && std::fs::remove_file(&path).is_ok() {
                    removed += 1;
                }
            }
        }
    }
    removed
}

/// Deletes watched files whose delay has passed.
struct Sweep(ar_lifecycle::Lifecycle);

#[async_trait]
impl JobHandler for Sweep {
    async fn run(&self, _payload: Value) -> Result<Value, String> {
        let report = self.0.sweep().map_err(|e| e.to_string())?;
        serde_json::to_value(report).map_err(|e| e.to_string())
    }
}

/// Lets the downloads go on after a pause for a set time.
struct ResumeDownloads(Settings);

#[async_trait]
impl JobHandler for ResumeDownloads {
    async fn run(&self, _payload: Value) -> Result<Value, String> {
        self.0.set("downloads.paused", json!(false)).map_err(|e| e.to_string())?;
        Ok(json!({"outcome": "downloads go on"}))
    }
}

/// Looks at the indexers' feeds for releases of what is wanted.
struct PollFeeds {
    indexers: ar_indexers::Indexers,
    rules: ar_rules::FileRules,
    settings: Settings,
}

#[async_trait]
impl JobHandler for PollFeeds {
    async fn run(&self, _payload: Value) -> Result<Value, String> {
        if !self.settings.get_bool("indexers.poll_feeds") {
            return Ok(json!({"outcome": "off"}));
        }
        let lacking = self.rules.files_without_dub().map_err(|e| e.to_string())?;
        let report = self.indexers.poll_feeds(&lacking).await.map_err(|e| e.to_string())?;
        serde_json::to_value(report).map_err(|e| e.to_string())
    }
}

/// Notices files that were deleted outside AlphaReign.
struct CheckFiles(ar_lifecycle::Lifecycle);

#[async_trait]
impl JobHandler for CheckFiles {
    async fn run(&self, _payload: Value) -> Result<Value, String> {
        let lifecycle = self.0.clone();
        // Looking at every file can take a while on a slow disk, so it does not hold a worker thread.
        let report = tokio::task::spawn_blocking(move || lifecycle.forget_vanished_files())
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
        serde_json::to_value(report).map_err(|e| e.to_string())
    }
}

/// Searches the indexers for one wanted item and grabs the best release.
struct SearchItem(ar_indexers::Indexers, ar_db::Settings);

#[async_trait]
impl JobHandler for SearchItem {
    async fn run(&self, payload: Value) -> Result<Value, String> {
        let item_id = payload["itemId"].as_i64().ok_or("the job has no itemId")?;
        let attempt = payload["attempt"].as_u64().unwrap_or(0) as usize;
        // A person's "search now" goes ahead also while the item's grabs are paused.
        let by_hand = payload["byHand"].as_bool().unwrap_or(false);
        let outcome = self.0.search_item_with(item_id, attempt, by_hand).await.map_err(|e| e.to_string())?;
        serde_json::to_value(outcome).map_err(|e| e.to_string())
    }

    fn concurrency(&self) -> usize {
        // Each indexer answers one search at a time however many run, so more at once only
        // asks different indexers side by side and clears a long queue sooner.
        self.1.get_int("indexers.searches_at_once").clamp(1, 6) as usize
    }
}

/// Job that moves a finished download into its library.
const JOB_IMPORT: &str = ar_import::JOB_IMPORT;

/// When an import is tried again that waits for somebody who is watching.
const WATCHED_AGAIN_SECS: i64 = 600;

/// Job that runs one torrent download. Torrents can take hours, so they have their own job
/// and do not hold up the Usenet queue.
const JOB_TORRENT: &str = ar_indexers::JOB_TORRENT;
/// Job that stops torrents that have seeded enough.
const JOB_SEEDING: &str = "torrent_seeding";

/// Runs one Usenet download, then hands it to import or moves on to the next release.
/// A torrent download is passed on to its own job.
struct Download {
    usenet: ar_usenet::Usenet,
    indexers: ar_indexers::Indexers,
    rules: ar_rules::FileRules,
    jobs: Jobs,
    db: ar_db::Db,
    settings: ar_db::Settings,
}

/// False when the download is not there any more: its title was removed while the job waited.
/// Such a job has nothing to do, and that is not a failure.
fn download_exists(db: &ar_db::Db, download_id: i64) -> Result<bool, String> {
    db.read()
        .map_err(|e| e.to_string())?
        .query_row("SELECT EXISTS(SELECT 1 FROM download WHERE id = ?1)", [download_id], |r| r.get(0))
        .map_err(|e| e.to_string())
}

fn protocol_of(db: &ar_db::Db, download_id: i64) -> Result<String, String> {
    use ar_db::rusqlite::OptionalExtension;
    let protocol: Option<String> = db
        .read()
        .map_err(|e| e.to_string())?
        .query_row("SELECT protocol FROM download WHERE id = ?1", [download_id], |r| r.get(0))
        .optional()
        .map_err(|e| e.to_string())?;
    Ok(protocol.unwrap_or_else(|| "usenet".into()))
}

/// Runs one torrent download to its end.
struct TorrentDownload {
    torrents: ar_torrent::Torrents,
    indexers: ar_indexers::Indexers,
    rules: ar_rules::FileRules,
    jobs: Jobs,
    db: ar_db::Db,
    settings: ar_db::Settings,
}

#[async_trait]
impl JobHandler for TorrentDownload {
    async fn run(&self, payload: Value) -> Result<Value, String> {
        let id = payload["downloadId"].as_i64().ok_or("the job has no downloadId")?;
        if !download_exists(&self.db, id)? {
            return Ok(json!({"outcome": "nothing to do: the download was removed"}));
        }
        // Some sites give only the page of a release; the download link is looked up now.
        if let Err(error) = self.indexers.resolve_download(id).await {
            let reason = format!("the download link could not be found: {error}");
            self.torrents.mark(id, "failed", Some(&reason)).map_err(|e| e.to_string())?;
            // The site may be down for now: the release is tried again later.
            self.indexers.download_failed(id, &reason, ar_indexers::Blame::Moment).map_err(|e| e.to_string())?;
            return Ok(json!({"outcome": "failed", "reason": reason}));
        }
        match self.torrents.run(id).await.map_err(|e| e.to_string())? {
            ar_torrent::Outcome::Ready { .. } => {
                self.jobs.enqueue(JOB_IMPORT, json!({"downloadId": id}), 15).map_err(|e| e.to_string())?;
                Ok(json!({"outcome": "ready"}))
            }
            ar_torrent::Outcome::Failed { reason } => {
                // Its file list names only other episodes: the release is good for those, so it is
                // not blocked, and the episode takes no pack again.
                if reason.starts_with(ar_indexers::NO_FILE_FOR_EPISODE) {
                    // One the file rules took was a try for each episode it was meant for.
                    if self.rules.pack_held_none(id).map_err(|e| e.to_string())? {
                        return Ok(json!({"outcome": "failed", "reason": reason}));
                    }
                    self.indexers.refuse_packs_for_download(id).map_err(|e| e.to_string())?;
                    self.indexers
                        .download_failed(id, &reason, ar_indexers::Blame::NotTheRelease)
                        .map_err(|e| e.to_string())?;
                    return Ok(json!({"outcome": "failed", "reason": reason}));
                }
                // No peer, nothing arriving, a file that could not be fetched: the torrent may be
                // fine another time. It is kept off for a while, and blocked for good only when
                // it fails again and again.
                let blame = match ar_torrent::had_no_peers(&reason) {
                    true => ar_indexers::Blame::NoPeers,
                    false => ar_indexers::Blame::Moment,
                };
                self.indexers.download_failed(id, &reason, blame).map_err(|e| e.to_string())?;
                Ok(json!({"outcome": "failed", "reason": reason}))
            }
            // Its first episodes were not right: that is a try for each episode it was meant for.
            ar_torrent::Outcome::Stopped { reason, offer } => {
                self.rules.pack_stopped(id, &reason, offer).map_err(|e| e.to_string())?;
                Ok(json!({"outcome": "stopped after its first episodes", "reason": reason}))
            }
            ar_torrent::Outcome::Cancelled => Ok(json!({"outcome": "cancelled"})),
            // The downloader could not start, which is no fault of this torrent: it stays queued,
            // with the cause as its note, and is tried again in a minute.
            ar_torrent::Outcome::Waiting { reason } => {
                self.jobs.enqueue_at(JOB_TORRENT, payload, 10, ar_db::now() + 60).map_err(|e| e.to_string())?;
                Ok(json!({"outcome": "waiting", "reason": reason}))
            }
        }
    }

    fn concurrency(&self) -> usize {
        // Torrents share the line well; a slow one must not hold up the others.
        4
    }

    fn ready(&self, _running: usize) -> bool {
        !self.settings.get_bool("downloads.paused")
    }
}

/// Asks AniDB about anime files it was not asked about yet.
struct IdentifyAnime {
    db: ar_db::Db,
    settings: ar_db::Settings,
    catalog: ar_catalog::Catalog,
    lifecycle: ar_lifecycle::Lifecycle,
    anidb: ar_anidb::AniDb,
    data_dir: std::path::PathBuf,
}

#[async_trait]
impl JobHandler for IdentifyAnime {
    async fn run(&self, _payload: Value) -> Result<Value, String> {
        if !self.anidb.is_configured() {
            return Ok(json!({"outcome": "AniDB is switched off or not filled in"}));
        }
        let pending = self.files_to_ask()?;
        let (mut known, mut unknown) = (0, 0);
        // Series that got their AniDB anime in this run: their other names are asked for once.
        let mut new_anime: Vec<(i64, i64)> = Vec::new();
        for (file_id, library_id, path, saved_hash, title_id, item_id) in pending {
            let library = self.catalog.library(library_id).map_err(|e| e.to_string())?;
            let file = self.catalog.library_path(&library).join(&path);
            let Ok(size) = std::fs::metadata(&file).map(|m| m.len()) else { continue };
            let hash = match saved_hash {
                Some(hash) => hash,
                None => {
                    let computed =
                        ar_anidb::ed2k::hash_file(&file).await.map_err(|e| format!("{}: {e}", file.display()))?;
                    // Save the hash before asking AniDB so a UDP timeout never re-hashes a large file.
                    self.db
                        .write()
                        .execute(
                            "UPDATE media_file SET ed2k = ?1 WHERE id = ?2",
                            ar_db::rusqlite::params![computed, file_id],
                        )
                        .map_err(|e| e.to_string())?;
                    computed
                }
            };
            // A refusal or a ban holds for the next file too: stop and let the next run try.
            let info = self.anidb.file(size, &hash).await.map_err(|e| e.to_string())?;
            {
                // The database is not held while AlphaReign waits for AniDB.
                let conn = self.db.write();
                match &info {
                    Some(info) => {
                        known += 1;
                        conn.execute(
                        "UPDATE media_file SET ed2k = ?1, anidb_fid = ?2, anidb_aid = ?3, anidb_eid = ?4, anidb_group = ?5,
                                anidb_episode = ?6, anidb_checked_at = ?7 WHERE id = ?8",
                        ar_db::rusqlite::params![
                            hash,
                            info.fid,
                            info.aid,
                            info.eid,
                            if info.group_short.is_empty() { &info.group_name } else { &info.group_short },
                            info.episode_number,
                            ar_db::now(),
                            file_id
                        ],
                    )
                    .map_err(|e| e.to_string())?;
                        // The first AniDB anime found for a series is noted on the series.
                        let first_time = conn
                            .execute(
                                "INSERT OR IGNORE INTO external_id (title_id, source, value) VALUES (?1, 'anidb', ?2)",
                                ar_db::rusqlite::params![title_id, info.aid.to_string()],
                            )
                            .map_err(|e| e.to_string())?
                            > 0;
                        // The names AniDB has are names releases are posted under.
                        for name in [&info.anime_romaji, &info.anime_english] {
                            add_alias(&conn, title_id, name)?;
                        }
                        if first_time {
                            new_anime.push((title_id, info.aid));
                        }
                    }
                    None => {
                        unknown += 1;
                        conn.execute(
                            "UPDATE media_file SET ed2k = ?1, anidb_checked_at = ?2 WHERE id = ?3",
                            ar_db::rusqlite::params![hash, ar_db::now(), file_id],
                        )
                        .map_err(|e| e.to_string())?;
                    }
                }
            }
            if let Some(info) = &info {
                self.say_when_misplaced(item_id, title_id, &path, info.aid, &info.episode_number).await?;
            }
            if let Some(info) = info
                && self.settings.get_bool("anidb.mylist")
            {
                self.anidb.mylist_add(info.fid).await.map_err(|e| e.to_string())?;
            }
        }
        let mut names = 0;
        for (title_id, aid) in new_anime {
            for name in self.anidb.anime_names(aid).await.map_err(|e| e.to_string())? {
                names += add_alias(&self.db.write(), title_id, &name)?;
            }
        }
        let viewed = self.send_watched_marks().await?;
        let gone = self.send_deleted_marks().await?;
        Ok(json!({"known": known, "unknown": unknown, "names": names, "markedWatched": viewed, "markedDeleted": gone}))
    }
}

/// Add a name a title also goes by. Returns 1 when it is new.
fn add_alias(conn: &ar_db::rusqlite::Connection, title_id: i64, name: &str) -> Result<usize, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 200 {
        return Ok(0);
    }
    conn.execute(
        "INSERT INTO title_alias (title_id, name, source)
         SELECT ?1, ?2, 'anidb' WHERE NOT EXISTS (SELECT 1 FROM title WHERE id = ?1 AND (name = ?2 OR original_name = ?2))
         ON CONFLICT(title_id, name) DO UPDATE SET source = 'anidb'",
        ar_db::rusqlite::params![title_id, name],
    )
    .map_err(|e| e.to_string())
}

/// A file to ask AniDB about: its id, library, path and hash, and the title and item it is of.
type FileToAsk = (i64, i64, String, Option<String>, i64, i64);

impl IdentifyAnime {
    /// Files in anime libraries that were never asked about, or that AniDB did not know a
    /// week ago: a new release is often added to AniDB some days after it comes out.
    /// A few at a time: each question takes four seconds.
    fn files_to_ask(&self) -> Result<Vec<FileToAsk>, String> {
        let conn = self.db.read().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare(
                "SELECT f.id, f.library_id, f.path, f.ed2k, i.title_id, i.id FROM media_file f
                       JOIN library l ON l.id = f.library_id JOIN item i ON i.id = f.item_id
                      WHERE l.kind = 'anime' AND f.deleted_at IS NULL
                        AND NOT EXISTS (SELECT 1 FROM hands_off h WHERE h.item_id = i.id)
                        AND coalesce(json_extract(l.type_settings, '$.anidb'), 1) = 1
                        AND (f.anidb_checked_at IS NULL
                             OR (f.anidb_fid IS NULL AND f.anidb_checked_at < ?1 AND f.added_at > ?2))
                      ORDER BY f.anidb_checked_at IS NOT NULL, f.id LIMIT 15",
            )
            .map_err(|e| e.to_string())?;
        let now = ar_db::now();
        stmt.query_map([now - 7 * 86_400, now - 60 * 86_400], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
    }

    /// Tell the AniDB MyList which files an admin has watched. Only with the MyList switch on.
    async fn send_watched_marks(&self) -> Result<usize, String> {
        if !self.settings.get_bool("anidb.mylist") {
            return Ok(0);
        }
        // The AniDB account is the admin's, so the admin's viewing is what counts.
        let watched: Vec<(i64, i64, i64, bool)> = {
            let conn = self.db.read().map_err(|e| e.to_string())?;
            let mut stmt = conn
                .prepare(
                    "SELECT f.id, f.anidb_fid, min(w.played_at), f.deleted_at IS NULL FROM media_file f
                       JOIN watch_state w ON w.item_id = f.item_id
                       JOIN user u ON u.id = w.user_id AND u.role = 'admin'
                      WHERE f.anidb_fid IS NOT NULL AND f.anidb_viewed_at IS NULL AND w.history_at IS NULL
                        AND NOT EXISTS (SELECT 1 FROM hands_off h WHERE h.item_id = f.item_id)
                      GROUP BY f.id ORDER BY f.id LIMIT 10",
                )
                .map_err(|e| e.to_string())?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                .map_err(|e| e.to_string())?
                .collect::<Result<_, _>>()
                .map_err(|e| e.to_string())?
        };
        let mut sent = 0;
        for (file_id, fid, played_at, on_disk) in watched {
            self.anidb.mylist_viewed(fid, played_at, on_disk).await.map_err(|e| e.to_string())?;
            self.db
                .write()
                .execute("UPDATE media_file SET anidb_viewed_at = ?1 WHERE id = ?2", [ar_db::now(), file_id])
                .map_err(|e| e.to_string())?;
            sent += 1;
        }
        Ok(sent)
    }
}

impl IdentifyAnime {
    /// Tell the MyList about files AlphaReign deleted, so it does not go on saying they are on disk.
    async fn send_deleted_marks(&self) -> Result<usize, String> {
        if !self.settings.get_bool("anidb.mylist") {
            return Ok(0);
        }
        let gone: Vec<(i64, i64)> = {
            let conn = self.db.read().map_err(|e| e.to_string())?;
            let mut stmt = conn
                .prepare(
                    "SELECT id, anidb_fid FROM media_file
                      WHERE deleted_at IS NOT NULL AND anidb_fid IS NOT NULL AND anidb_gone_at IS NULL
                        AND item_id NOT IN (SELECT item_id FROM hands_off)
                      ORDER BY id LIMIT 10",
                )
                .map_err(|e| e.to_string())?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(|e| e.to_string())?
                .collect::<Result<_, _>>()
                .map_err(|e| e.to_string())?
        };
        let mut sent = 0;
        for (file_id, fid) in gone {
            self.anidb.mylist_deleted(fid).await.map_err(|e| e.to_string())?;
            self.db
                .write()
                .execute("UPDATE media_file SET anidb_gone_at = ?1 WHERE id = ?2", [ar_db::now(), file_id])
                .map_err(|e| e.to_string())?;
            sent += 1;
        }
        Ok(sent)
    }

    /// AniDB knows each file by its content. When it says the file is another episode than the
    /// one AlphaReign has it as, the admin is told: the release was named wrongly.
    async fn say_when_misplaced(
        &self,
        item_id: i64,
        title_id: i64,
        path: &str,
        aid: i64,
        anidb_episode: &str,
    ) -> Result<(), String> {
        // Specials and other kinds have a letter in front ("S1", "C2"): only plain numbers are compared.
        let Ok(number) = anidb_episode.trim().parse::<i64>() else { return Ok(()) };
        type Numbers = (Option<i64>, Option<i64>, Option<i64>, Option<i64>, String);
        let (season, episode, absolute, alt, name): Numbers = self
            .db
            .read()
            .map_err(|e| e.to_string())?
            .query_row(
                "SELECT i.season_number, i.episode_number, i.absolute_number, i.alt_episode, t.name
                   FROM item i JOIN title t ON t.id = i.title_id WHERE i.id = ?1",
                [item_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .map_err(|e| e.to_string())?;
        // AniDB counts within one anime, which can be a season or the whole series.
        if [episode, absolute, alt].contains(&Some(number)) || episode.is_none() {
            return Ok(());
        }
        // An anime can also be the second half of a season: the anime list says where it starts.
        // Without the list nothing is said, because it could be a false alarm.
        let Ok(list) = ar_anidb::mapping::AnimeList::load(&self.data_dir.join("cache")).await else { return Ok(()) };
        let Some(place) = list.place(aid) else { return Ok(()) };
        if [episode, absolute].contains(&Some(number + place.offset)) {
            return Ok(());
        }
        let file = path.rsplit('/').next().unwrap_or(path);
        self.lifecycle
            .record(
                "problem",
                Some(title_id),
                Some(item_id),
                None,
                &format!(
                    "AniDB says the file {file} is episode {number}, but AlphaReign has it as {name} S{:02}E{:02}. Look at it, and remove the file if it is the wrong episode.",
                    season.unwrap_or(0),
                    episode.unwrap_or(0)
                ),
            )
            .map_err(|e| e.to_string())
    }
}

/// Fetches the newest site definitions, once the admin has fetched them a first time.
/// Reads the quality of files on disk whose quality was never recorded, a batch at a time.
struct FillQualities(ar_import::Importer);

#[async_trait]
impl JobHandler for FillQualities {
    async fn run(&self, _payload: Value) -> Result<Value, String> {
        let filled = self.0.fill_unknown_qualities(None, 100).await.map_err(|e| e.to_string())?;
        Ok(json!({"filled": filled}))
    }

    fn concurrency(&self) -> usize {
        1
    }
}

struct UpdateDefinitions(ar_indexers::Indexers);

#[async_trait]
impl JobHandler for UpdateDefinitions {
    async fn run(&self, _payload: Value) -> Result<Value, String> {
        // An install that uses no definition sites downloads nothing.
        let have = self.0.definitions().map(|store| store.all().len()).unwrap_or(0);
        if have == 0 {
            return Ok(json!({"outcome": "no definitions are in use"}));
        }
        let count = self.0.update_definitions().await.map_err(|e| e.to_string())?;
        Ok(json!({"count": count}))
    }
}

/// Brings in files and watch marks from Plex, Jellyfin, Sonarr and Radarr, or shows what would come in. Only reads from them.
struct TakeOver(ar_takeover::Takeover);

#[async_trait]
impl JobHandler for TakeOver {
    async fn run(&self, payload: Value) -> Result<Value, String> {
        let id = payload["runId"].as_i64().ok_or("the job has no runId")?;
        match self.0.work(id).await {
            Ok(run) => Ok(json!({"state": run.state})),
            // Ten newer ones were made since.
            Err(ar_takeover::TakeoverError::NotFound(_)) => Ok(json!({"state": "gone"})),
            Err(error) => Err(error.to_string()),
        }
    }
}

/// Makes the list of what AlphaReign will do with what was imported. Changes no file.
struct TakeOverList(ar_takeover::list::ListMaker);

#[async_trait]
impl JobHandler for TakeOverList {
    async fn run(&self, payload: Value) -> Result<Value, String> {
        let id = payload["listId"].as_i64().ok_or("the job has no listId")?;
        match self.0.work(id).await {
            Ok(list) => Ok(json!({"state": list.state})),
            Err(ar_takeover::TakeoverError::NotFound(_)) => Ok(json!({"state": "gone"})),
            Err(error) => Err(error.to_string()),
        }
    }
}

/// Carries out the list of a takeover, title by title, and takes it back. Says it once when the takeover is done.
struct TakeOverGo {
    go: ar_takeover::go::Go,
    done: ar_takeover::done::Done,
}

#[async_trait]
impl JobHandler for TakeOverGo {
    async fn run(&self, _payload: Value) -> Result<Value, String> {
        let said = self.go.work().await.map_err(|error| error.to_string())?;
        let done = self.done.clone();
        let told = tokio::task::spawn_blocking(move || done.say()).await.map_err(|error| error.to_string())?;
        if told.map_err(|error| error.to_string())? {
            tracing::info!("the takeover is done");
        }
        Ok(json!({"state": said}))
    }
}

/// Brings in the titles of a Sonarr, Radarr or Shoko: as requested, as watched or only added. Only reads from the app.
struct ImportFromApp(ar_sources::Sources);

#[async_trait]
impl JobHandler for ImportFromApp {
    async fn run(&self, payload: Value) -> Result<Value, String> {
        let source = payload["sourceId"].as_i64().ok_or("the job has no sourceId")?;
        let user = payload["userId"].as_i64().ok_or("the job has no userId")?;
        let mode = payload["mode"]
            .as_str()
            .and_then(ar_sources::ImportMode::parse)
            .ok_or("the job does not say how to import: requested, watched or added")?;
        let report = self.0.import_app(source, user, mode).await.map_err(|e| e.to_string())?;
        tracing::info!(source = %report.source, added = report.added, requested = report.requested, "import done");
        Ok(serde_json::to_value(report).unwrap_or_default())
    }
}

/// Adds one anime that was found at AniDB, asks for it when the person wanted that, and tells them.
struct AddAnime {
    sources: ar_sources::Sources,
    lifecycle: ar_lifecycle::Lifecycle,
    catalog: ar_catalog::Catalog,
    db: ar_db::Db,
}

#[async_trait]
impl JobHandler for AddAnime {
    async fn run(&self, payload: Value) -> Result<Value, String> {
        let aid = payload["aid"].as_i64().ok_or("the job has no aid")?;
        let library = payload["libraryId"].as_i64().ok_or("the job has no libraryId")?;
        let user = payload["userId"].as_i64().ok_or("the job has no userId")?;
        match self.sources.add_anime(aid, library).await {
            Ok((title_id, is_new)) => {
                let name = self.catalog.title(title_id).map(|t| t.name).unwrap_or_default();
                if payload["request"].as_bool().unwrap_or(false) {
                    let is_admin: bool = self
                        .db
                        .read()
                        .map_err(|e| e.to_string())?
                        .query_row("SELECT role = 'admin' FROM user WHERE id = ?1", [user], |r| r.get(0))
                        .map_err(|e| e.to_string())?;
                    self.lifecycle.request_title(user, is_admin, title_id).map_err(|e| e.to_string())?;
                }
                self.lifecycle
                    .tell(user, "ready", Some(title_id), &format!("{name} was added from AniDB"))
                    .map_err(|e| e.to_string())?;
                Ok(json!({"titleId": title_id, "new": is_new}))
            }
            // The person is told why; trying again at once would ask AniDB the same.
            Err(why) => {
                self.lifecycle
                    .tell(user, "problem", None, &format!("AniDB anime {aid} could not be added: {why}"))
                    .map_err(|e| e.to_string())?;
                Ok(json!({"outcome": "not added", "reason": why}))
            }
        }
    }
}

struct LibraryScan {
    importer: ar_import::Importer,
    db: ar_db::Db,
    catalog: ar_catalog::Catalog,
    anidb: ar_anidb::AniDb,
    data_dir: std::path::PathBuf,
}

/// The most files of one look through a folder that AniDB is asked about. Each takes four
/// seconds and the reading of the whole file; the next look goes on with the rest.
const ANIDB_FILES_A_SCAN: usize = 25;

#[async_trait]
impl JobHandler for LibraryScan {
    async fn run(&self, payload: Value) -> Result<Value, String> {
        let library = payload["libraryId"].as_i64().ok_or("the job has no libraryId")?;
        let mut report = self.importer.scan_library(library).await.map_err(|e| e.to_string())?;
        // In an anime library AniDB can tell what a file is when its name does not.
        let is_anime = self.catalog.library(library).map(|l| l.uses_anidb()).unwrap_or(false);
        if is_anime
            && !report.unmatched.is_empty()
            && self.anidb.is_configured()
            && let Err(error) = self.identify_by_content(library, &mut report).await
        {
            tracing::warn!(library, %error, "AniDB could not be asked about the files that were not recognised");
        }
        serde_json::to_value(report).map_err(|e| e.to_string())
    }
}

impl LibraryScan {
    async fn identify_by_content(&self, library_id: i64, report: &mut ar_import::ScanReport) -> Result<(), String> {
        let library = self.catalog.library(library_id).map_err(|e| e.to_string())?;
        let root = self.catalog.library_path(&library);
        let list = match ar_anidb::mapping::AnimeList::load(&self.data_dir.join("cache")).await {
            Ok(list) => list,
            Err(error) => {
                tracing::warn!(%error, "episodes are placed without the anime list");
                Default::default()
            }
        };
        let mut still: Vec<(String, String)> = Vec::new();
        let unmatched = std::mem::take(&mut report.unmatched);
        for (index, (relative, reason)) in unmatched.into_iter().enumerate() {
            if index >= ANIDB_FILES_A_SCAN {
                still.push((relative, reason));
                continue;
            }
            let file = root.join(&relative);
            let Ok(size) = std::fs::metadata(&file).map(|m| m.len()) else {
                still.push((relative, reason));
                continue;
            };
            let hash = ar_anidb::ed2k::hash_file(&file).await.map_err(|e| format!("{}: {e}", file.display()))?;
            // A refusal or a ban holds for the next file too: stop asking.
            let info = match self.anidb.file(size, &hash).await {
                Ok(info) => info,
                Err(error) => {
                    still.push((relative, format!("{reason}; AniDB could not be asked: {error}")));
                    continue;
                }
            };
            let Some(info) = info else {
                still.push((relative, format!("{reason}; AniDB does not know the file either")));
                continue;
            };
            let Ok(number) = info.episode_number.parse::<i64>() else {
                still.push((relative, format!("{reason}; AniDB says it is the special {}", info.episode_number)));
                continue;
            };
            let (known, anidb_only): (Option<i64>, bool) = {
                use ar_db::rusqlite::OptionalExtension;
                let conn = self.db.read().map_err(|e| e.to_string())?;
                let found: Option<i64> = conn
                    .query_row(
                        "SELECT t.id FROM title t JOIN external_id e ON e.title_id = t.id
                          WHERE t.library_id = ?1 AND e.source = 'anidb' AND e.value = ?2 LIMIT 1",
                        ar_db::rusqlite::params![library_id, info.aid.to_string()],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(|e| e.to_string())?;
                let anidb_only = match found {
                    Some(id) => !conn
                        .query_row(
                            "SELECT EXISTS(SELECT 1 FROM external_id WHERE title_id = ?1 AND source = 'tmdb_tv')",
                            [id],
                            |r| r.get::<_, bool>(0),
                        )
                        .unwrap_or(true),
                    None => false,
                };
                (found, anidb_only)
            };
            let place = list.place(info.aid);
            let (season, number_in_season) = match place {
                Some(place) if !anidb_only => match place.season {
                    ar_anidb::mapping::Season::Number(season) => (Some(season), number + place.offset),
                    ar_anidb::mapping::Season::FromFirst => (None, number + place.offset),
                },
                // Without the list (or for a title added from AniDB alone) the anime is season 1.
                _ => (Some(1), number),
            };
            let names = [info.anime_english.clone(), info.anime_romaji.clone()];
            let placed = self
                .importer
                .place_identified(
                    library_id,
                    &relative,
                    // A series known by this AniDB anime is used when the list says nothing or it is an AniDB-only series.
                    known.filter(|_| place.is_none() || anidb_only),
                    place.map(|p| p.tvdb_id.as_str()),
                    &names,
                    season,
                    number_in_season,
                )
                .await;
            match placed {
                Ok(title_id) => {
                    report.added += 1;
                    let conn = self.db.write();
                    conn.execute(
                        "UPDATE media_file SET ed2k = ?1, anidb_fid = ?2, anidb_aid = ?3, anidb_eid = ?4, anidb_group = ?5,
                                anidb_episode = ?6, anidb_checked_at = ?7
                          WHERE library_id = ?8 AND path = ?9 AND deleted_at IS NULL",
                        ar_db::rusqlite::params![
                            hash,
                            info.fid,
                            info.aid,
                            info.eid,
                            if info.group_short.is_empty() { &info.group_name } else { &info.group_short },
                            info.episode_number,
                            ar_db::now(),
                            library_id,
                            relative
                        ],
                    )
                    .map_err(|e| e.to_string())?;
                    conn.execute(
                        "INSERT OR IGNORE INTO external_id (title_id, source, value) VALUES (?1, 'anidb', ?2)",
                        ar_db::rusqlite::params![title_id, info.aid.to_string()],
                    )
                    .map_err(|e| e.to_string())?;
                    for name in &names {
                        add_alias(&conn, title_id, name)?;
                    }
                }
                Err(why) => still.push((
                    relative,
                    format!("AniDB says it is {} episode {}, but {why}", info.anime_romaji, info.episode_number),
                )),
            }
        }
        report.unmatched = still;
        Ok(())
    }
}

/// Looks for the subtitles of one item, or of every item that came on disk lately.
struct FindSubtitles {
    subtitles: ar_subtitles::Subtitles,
    settings: ar_db::Settings,
    db: ar_db::Db,
    jobs: Jobs,
}

#[async_trait]
impl JobHandler for FindSubtitles {
    async fn run(&self, payload: Value) -> Result<Value, String> {
        if !self.subtitles.is_configured() {
            return Ok(json!({"outcome": "subtitles are switched off"}));
        }
        let items = match payload["itemId"].as_i64() {
            Some(item) => vec![item],
            // The retry: everything of the last days. An item that has its subtitles costs no request.
            None => self
                .subtitles
                .recent_items(self.settings.get_int("subtitles.retry_days").max(0))
                .map_err(|e| e.to_string())?,
        };
        let (mut written, mut missing) = (0, 0);
        let mut changed_libraries = std::collections::BTreeSet::new();
        for item in items {
            match self.subtitles.find_for_item(item).await {
                Ok(found) => {
                    // The media server only sees a new subtitle file when it looks at the folder again.
                    if !found.written.is_empty() {
                        let library: Option<i64> = self.db.read().ok().and_then(|conn| {
                            conn.query_row(
                                "SELECT t.library_id FROM item i JOIN title t ON t.id = i.title_id WHERE i.id = ?1",
                                [item],
                                |r| r.get(0),
                            )
                            .ok()
                        });
                        if let Some(library_id) = library {
                            changed_libraries.insert(library_id);
                        }
                    }
                    written += found.written.len();
                    missing += found.missing.len();
                }
                // A limit or a refusal applies to the next item too: stop, and try at the next round.
                Err(ar_subtitles::SubtitleError::Refused(reason)) => {
                    for library_id in changed_libraries {
                        let _ =
                            self.jobs.enqueue(ar_lifecycle::JOB_LIBRARY_CHANGED, json!({"libraryId": library_id}), 5);
                    }
                    return Err(reason);
                }
                Err(error) => tracing::warn!(item, %error, "subtitles could not be looked up"),
            }
        }
        for library_id in changed_libraries {
            let _ = self.jobs.enqueue(ar_lifecycle::JOB_LIBRARY_CHANGED, json!({"libraryId": library_id}), 5);
        }
        Ok(json!({"written": written, "missing": missing}))
    }
}

/// Sends one history entry to the notifications that want it.
struct Notify {
    db: ar_db::Db,
    settings: ar_db::Settings,
}

#[async_trait]
impl JobHandler for Notify {
    async fn run(&self, payload: Value) -> Result<Value, String> {
        let event = payload["event"].as_str().unwrap_or("event");
        let message = payload["message"].as_str().unwrap_or("");
        let instance = self.settings.get_text("general.instance_name");
        // A message for one person goes to the address that person gave.
        if let Some(user_id) = payload["userId"].as_i64() {
            let sent =
                ar_server::notify::deliver_to_user(&self.db, &instance, user_id, event, message).await.unwrap_or(false);
            return Ok(json!({"sent": sent as i64}));
        }
        // A place that could not be reached has its error saved with it; a late message is not
        // worth a second try, so the job itself does not fail.
        let sent = ar_server::notify::deliver(&self.db, &instance, event, message).await.unwrap_or(0);
        Ok(json!({"sent": sent}))
    }
}

/// Stops torrents that have given back enough or seeded long enough.
struct TorrentSeeding(ar_torrent::Torrents);

#[async_trait]
impl JobHandler for TorrentSeeding {
    async fn run(&self, _payload: Value) -> Result<Value, String> {
        let stopped = self.0.finish_seeding().await.map_err(|e| e.to_string())?;
        Ok(json!({"stopped": stopped}))
    }
}

#[async_trait]
impl JobHandler for Download {
    async fn run(&self, payload: Value) -> Result<Value, String> {
        let id = payload["downloadId"].as_i64().ok_or("the job has no downloadId")?;
        if !download_exists(&self.db, id)? {
            return Ok(json!({"outcome": "nothing to do: the download was removed"}));
        }
        if protocol_of(&self.db, id)? == "torrent" {
            self.jobs.enqueue(JOB_TORRENT, json!({"downloadId": id}), 10).map_err(|e| e.to_string())?;
            return Ok(json!({"outcome": "passed to the torrent downloader"}));
        }
        // A failed release is not retried as a job: the next release is tried instead.
        match self.usenet.run(id).await.map_err(|e| e.to_string())? {
            ar_usenet::Outcome::Ready { .. } => {
                self.jobs.enqueue(JOB_IMPORT, json!({"downloadId": id}), 15).map_err(|e| e.to_string())?;
                Ok(json!({"outcome": "ready"}))
            }
            // Its first articles name only other episodes: as with a torrent, the release is good for those.
            ar_usenet::Outcome::Failed { reason, .. } if reason.starts_with(ar_indexers::NO_FILE_FOR_EPISODE) => {
                if !self.rules.pack_held_none(id).map_err(|e| e.to_string())? {
                    self.indexers.refuse_packs_for_download(id).map_err(|e| e.to_string())?;
                    self.indexers
                        .download_failed(id, &reason, ar_indexers::Blame::NotTheRelease)
                        .map_err(|e| e.to_string())?;
                }
                Ok(json!({"outcome": "failed", "reason": reason}))
            }
            ar_usenet::Outcome::Failed { reason, lasting } => {
                let blame = if lasting { ar_indexers::Blame::Release } else { ar_indexers::Blame::Moment };
                self.indexers.download_failed(id, &reason, blame).map_err(|e| e.to_string())?;
                Ok(json!({"outcome": "failed", "reason": reason}))
            }
            ar_usenet::Outcome::IndexerLimit { reason } => {
                self.indexers.gives_no_more_files(id).map_err(|e| e.to_string())?;
                let blame = ar_indexers::Blame::Moment;
                self.indexers.download_failed(id, &reason, blame).map_err(|e| e.to_string())?;
                Ok(json!({"outcome": "failed", "reason": reason}))
            }
            ar_usenet::Outcome::Cancelled => Ok(json!({"outcome": "cancelled"})),
            ar_usenet::Outcome::Waiting { reason } => {
                self.jobs
                    .enqueue_at(ar_indexers::JOB_DOWNLOAD, payload, 10, ar_db::now() + 600)
                    .map_err(|e| e.to_string())?;
                Ok(json!({"outcome": "waiting", "reason": reason}))
            }
        }
    }

    fn concurrency(&self) -> usize {
        // One download at a time fetches, with every connection the servers allow; the engine
        // sees to that. Two more can be at repair and unpacking meanwhile.
        3
    }

    fn ready(&self, running: usize) -> bool {
        // A download that started while another fetches would only wait for its turn, holding a
        // worker. It stays queued, in its place, until the one before it has its articles.
        !self.settings.get_bool("downloads.paused") && self.usenet.can_start(running)
    }
}

/// Moves a finished download into its library, or gives up on the release when it holds no movie.
struct ImportDownload {
    jobs: Jobs,
    importer: ar_import::Importer,
    usenet: ar_usenet::Usenet,
    torrents: ar_torrent::Torrents,
    indexers: ar_indexers::Indexers,
    streaming: ar_stream::Streaming,
    rules: ar_rules::FileRules,
    events: tokio::sync::broadcast::Sender<Value>,
    db: ar_db::Db,
}

#[async_trait]
impl JobHandler for ImportDownload {
    async fn run(&self, payload: Value) -> Result<Value, String> {
        let id = payload["downloadId"].as_i64().ok_or("the job has no downloadId")?;
        if !download_exists(&self.db, id)? {
            return Ok(json!({"outcome": "nothing to do: the download was removed"}));
        }
        let torrent = protocol_of(&self.db, id)? == "torrent";
        let folder = if torrent {
            self.torrents.folder_of(id).map_err(|e| e.to_string())?
        } else {
            self.usenet.folder_of(id).map_err(|e| e.to_string())?
        }
        .ok_or("the download has no folder")?;
        match self.importer.import_download(id, &folder).await {
            Ok(imported) => {
                // Episodes that waited for this download and got no file from it (a pack that
                // turned out to hold less) are searched for on their own now.
                self.indexers.release_waiting(id, None).map_err(|e| e.to_string())?;
                // The episodes a pack of the file rules did not serve.
                self.rules.refused(id, &imported.refused).map_err(|e| e.to_string())?;
                if !torrent && !self.rules.is_held(id).map_err(|e| e.to_string())? {
                    self.usenet.remove_folder(id);
                }
                if torrent {
                    // The library has its link or copy; the download folder goes on seeding.
                    self.torrents.start_seeding(id).map_err(|e| e.to_string())?;
                }
                let subtitle_items =
                    if imported.item_ids.is_empty() { vec![imported.item_id] } else { imported.item_ids.clone() };
                for sub_item_id in &subtitle_items {
                    self.jobs
                        .enqueue(ar_subtitles::JOB_SUBTITLES, json!({"itemId": *sub_item_id}), 0)
                        .map_err(|e| e.to_string())?;
                }
                ar_server::offline_routes::notify_items_imported(
                    &self.db,
                    &self.jobs,
                    &self.streaming,
                    &subtitle_items,
                )
                .await;
                let _ = self.events.send(json!({"type": "offline_downloads", "data": {}}));
                // A library that converts its videos does so once the file is in place.
                self.jobs.enqueue(ar_import::convert::JOB_CONVERT, json!({}), 0).map_err(|e| e.to_string())?;
                self.jobs.enqueue_unique(ar_rules::JOB_RULES, json!({}), 5).map_err(|e| e.to_string())?;
                serde_json::to_value(imported).map_err(|e| e.to_string())
            }
            Err(ar_import::ImportError::Unusable(reason)) => {
                // A season pack that holds no file of its episode is not a bad release: it is good
                // for the season's other episodes. It is not blocked; the episode takes no pack again.
                let misread_pack = reason.starts_with(ar_import::NO_FILE_FOR_EPISODE);
                if misread_pack {
                    self.indexers.refuse_packs_for_download(id).map_err(|e| e.to_string())?;
                }
                // Not proven yet: a Usenet download that went on after a restart can end with no
                // video file through a fault of AlphaReign. Until the folder listing in the log
                // shows whose fault it is, such a release is kept off for a while only.
                let blame = if misread_pack {
                    ar_indexers::Blame::NotTheRelease
                } else if !torrent && self.usenet.was_resumed(id) && reason == ar_import::NO_VIDEO_FILE {
                    ar_indexers::Blame::Moment
                } else {
                    ar_indexers::Blame::Release
                };
                if torrent {
                    self.torrents.remove(id).await;
                    self.torrents.mark(id, "failed", Some(&reason)).map_err(|e| e.to_string())?;
                } else {
                    self.usenet.log_folder(id, &reason);
                    self.usenet.remove_folder(id);
                    self.usenet.mark(id, "failed", Some(&reason)).map_err(|e| e.to_string())?;
                }
                self.indexers.download_failed(id, &reason, blame).map_err(|e| e.to_string())?;
                Ok(json!({"outcome": "unusable", "reason": reason}))
            }
            // The file there stays as long as somebody watches it; the download waits whole.
            Err(ar_import::ImportError::Watched) => {
                self.jobs
                    .enqueue_at(JOB_IMPORT, json!({"downloadId": id}), 15, ar_db::now() + WATCHED_AGAIN_SECS)
                    .map_err(|e| e.to_string())?;
                Ok(json!({"outcome": "somebody watches the file there; it is tried again in ten minutes"}))
            }
            // It is to take the place of a file a rule does not want: first it is read to its end.
            Err(ar_import::ImportError::NotProven(files)) => {
                self.rules.prove_first(id, &files).map_err(|e| e.to_string())?;
                Ok(json!({"outcome": "it is read to its end first"}))
            }
            // The file that is there stays. The release is a whole one, so a torrent goes on seeding.
            Err(ar_import::ImportError::Unwanted(items)) => {
                let reason = items.first().map(|refusal| refusal.why.clone()).unwrap_or_default();
                if torrent {
                    self.torrents.mark(id, "failed", Some(&reason)).map_err(|e| e.to_string())?;
                    self.torrents.start_seeding(id).map_err(|e| e.to_string())?;
                } else {
                    self.usenet.mark(id, "failed", Some(&reason)).map_err(|e| e.to_string())?;
                }
                self.rules.refused(id, &items).map_err(|e| e.to_string())?;
                // What is only a little shorter stays for a person to take.
                if !torrent && !self.rules.is_held(id).map_err(|e| e.to_string())? {
                    self.usenet.remove_folder(id);
                }
                let _ = self.events.send(json!({"type": "file_rules", "data": {}}));
                Ok(json!({"outcome": "not wanted by a file rule", "reason": reason}))
            }
            // Another release filled the item, or its request went: the download is let go, and
            // its release stays allowed.
            Err(ar_import::ImportError::NotWanted) => {
                let reason = "The item is no longer wanted.";
                if torrent {
                    self.torrents.remove(id).await;
                    self.torrents.mark(id, "cancelled", Some(reason)).map_err(|e| e.to_string())?;
                } else {
                    self.usenet.remove_folder(id);
                    self.usenet.mark(id, "cancelled", Some(reason)).map_err(|e| e.to_string())?;
                }
                self.indexers
                    .download_failed(id, reason, ar_indexers::Blame::NotTheRelease)
                    .map_err(|e| e.to_string())?;
                Ok(json!({"outcome": "not wanted"}))
            }
            // Anything else (a full disk, a locked file) may pass, so the job is tried again.
            Err(other) => Err(other.to_string()),
        }
    }

    /// The import failed every attempt: the download is marked failed with the reason, and its
    /// episodes go back to being searched for. Its files stay where they are.
    async fn failed_for_good(&self, payload: Value, error: &str) {
        let Some(id) = payload["downloadId"].as_i64() else { return };
        match self.indexers.import_failed_for_good(id, error) {
            Ok(true) => tracing::warn!(download = id, %error, "the import was given up; the download is marked failed"),
            Ok(false) => {}
            Err(problem) => tracing::error!(download = id, %problem, "a given-up import could not be marked failed"),
        }
    }
}

/// Looks at new files with the file rules, and goes on with those that are to be replaced.
struct FileRules(ar_server::AppState);

#[async_trait]
impl JobHandler for FileRules {
    async fn run(&self, _payload: Value) -> Result<Value, String> {
        let done = self.0.file_rules.work().await.map_err(|e| e.to_string())?;
        let gone = self.0.let_offers_go().await.map_err(|e| e.to_string())?;
        if done["met"] != 0 || done["grabbed"] != 0 || gone > 0 {
            self.0.publish("file_rules", json!({}));
        }
        Ok(done)
    }
}

/// The download and its files, as [`ar_rules::JOB_PROVE`] names them.
fn files_to_prove(payload: &Value) -> Option<(i64, ar_import::FilesForItems)> {
    Some((payload["downloadId"].as_i64()?, serde_json::from_value(payload["files"].clone()).ok()?))
}

/// Reads files that are to take the place of others to their end, then lets the import go on.
struct ProveReplacement(ar_rules::FileRules);

#[async_trait]
impl JobHandler for ProveReplacement {
    async fn run(&self, payload: Value) -> Result<Value, String> {
        let (id, files) = files_to_prove(&payload).ok_or("the job has no download")?;
        let wrong = self.0.prove(id, &files).await.map_err(|e| e.to_string())?;
        Ok(json!({"wrong": wrong}))
    }

    async fn failed_for_good(&self, payload: Value, error: &str) {
        let Some((id, _)) = files_to_prove(&payload) else { return };
        if let Err(problem) = self.0.prove_given_up(id, error) {
            tracing::error!(download = id, %problem, "a download that could not be checked stays where it is");
        }
    }
}

/// Fetches running series again and makes wanted what new episodes are owed.
struct RefreshSeries {
    catalog: ar_catalog::Catalog,
    lifecycle: ar_lifecycle::Lifecycle,
    anidb: ar_anidb::AniDb,
}

#[async_trait]
impl JobHandler for RefreshSeries {
    async fn run(&self, _payload: Value) -> Result<Value, String> {
        let (mut refreshed, mut new_episodes, mut failed) = (0, 0, 0);
        // This job runs hourly and takes the titles that are due: series, movies and artists.
        for title_id in self.catalog.titles_due_for_refresh().map_err(|e| e.to_string())? {
            match self.catalog.refresh_title(title_id).await {
                Ok(added) => {
                    refreshed += 1;
                    new_episodes += added;
                    self.lifecycle.top_up_all(Some(title_id)).map_err(|e| e.to_string())?;
                    // A followed artist's new albums are asked for.
                    self.lifecycle.request_new_albums(title_id).map_err(|e| e.to_string())?;
                }
                Err(ar_catalog::CatalogError::Upstream(error)) => {
                    failed += 1;
                    tracing::warn!(title = title_id, %error, "could not reach metadata service while refreshing; will retry next run");
                    break;
                }
                Err(error) => {
                    failed += 1;
                    tracing::warn!(title = title_id, %error, "could not refresh a title");
                    // It is not asked for again and again: the next try is when it is due anew.
                    let _ = self.catalog.mark_refreshed(title_id);
                }
            }
        }
        // Ratings, genres and people, for the library's sorting and filters: a few hundred at each run
        // until every title has them, then again once a month.
        for title_id in self.catalog.titles_without_details(300).map_err(|e| e.to_string())? {
            match self.catalog.fetch_details(title_id).await {
                Ok(()) => {}
                Err(ar_catalog::CatalogError::Upstream(error)) => {
                    tracing::warn!(title = title_id, %error, "could not fetch ratings and genres; will retry next run");
                    break;
                }
                // No key: nothing to ask with.
                Err(ar_catalog::CatalogError::NotConfigured(_)) => break,
                Err(error) => {
                    tracing::warn!(title = title_id, %error, "a title has no ratings and genres");
                    let _ = self.catalog.save_details(title_id, None);
                }
            }
        }
        // Series that AniDB alone knows are read from AniDB again, a few at each run. That goes
        // with adding titles from AniDB, not with hashing files.
        if self.anidb.why_no_titles().is_none() {
            for (title_id, aid) in self.catalog.anidb_series_due().map_err(|e| e.to_string())? {
                match ar_sources::anidb_series::refresh(&self.catalog, &self.anidb, title_id, aid).await {
                    Ok(added) => {
                        refreshed += 1;
                        new_episodes += added;
                        self.lifecycle.top_up_all(Some(title_id)).map_err(|e| e.to_string())?;
                    }
                    Err(error) => {
                        failed += 1;
                        tracing::warn!(title = title_id, %error, "could not refresh a series from AniDB");
                        // A refusal or a ban holds for the next one too: the next run tries again.
                        break;
                    }
                }
            }
        }
        Ok(json!({"refreshed": refreshed, "newItems": new_episodes, "failed": failed}))
    }
}

/// Looks for better releases of kept files that are below their profile's cutoff.
struct UpgradeSearch(ar_indexers::Indexers, Settings);

#[async_trait]
impl JobHandler for UpgradeSearch {
    async fn run(&self, _payload: Value) -> Result<Value, String> {
        if self.1.get_bool("nightly.enabled") && self.1.get_bool("nightly.files") {
            return Ok(json!({"outcome": "the night search does it"}));
        }
        // A few items each run keeps the load on indexers low; the least recently checked go first.
        let (mut checked, mut grabbed) = (0, 0);
        let mut items = self.0.upgrade_candidates(ar_indexers::UPGRADES_A_RUN).map_err(|e| e.to_string())?;
        // Episodes from another release group than their season started with look for that group's release.
        for item_id in self.0.group_upgrade_candidates(ar_indexers::GROUPS_A_RUN).map_err(|e| e.to_string())? {
            if !items.contains(&item_id) {
                items.push(item_id);
            }
        }
        for item_id in items {
            checked += 1;
            match self.0.search_upgrade(item_id).await {
                Ok(Some(_)) => grabbed += 1,
                Ok(None) => {}
                Err(error) => tracing::warn!(item = item_id, %error, "upgrade search failed"),
            }
        }
        Ok(json!({"checked": checked, "grabbed": grabbed}))
    }
}

/// Goes on with the search of the night, or begins it when it is time.
struct NightSearch(ar_server::AppState);

#[async_trait]
impl JobHandler for NightSearch {
    async fn run(&self, _payload: Value) -> Result<Value, String> {
        let looked = self.0.file_rules.night_work().await.map_err(|e| e.to_string())?;
        if looked.looked > 0 {
            let _ = self.0.events.send(json!({"type": "night_search", "data": {}}));
        }
        serde_json::to_value(looked).map_err(|e| e.to_string())
    }
}

/// Prepares offline `.mp4` files requested by mobile or desktop clients, one at a time.
struct PrepareOffline {
    db: ar_db::Db,
    streaming: ar_stream::Streaming,
    events: tokio::sync::broadcast::Sender<Value>,
}

#[async_trait]
impl JobHandler for PrepareOffline {
    async fn run(&self, payload: Value) -> Result<Value, String> {
        let tell = |id: i64, state: &str| {
            let _ = self.events.send(json!({"type": "offline_downloads", "data": {"id": id, "state": state}}));
        };
        let only = payload["offlineDownloadId"].as_i64();
        let done = ar_server::offline_routes::prepare(&self.db, &self.streaming, only, tell)
            .await
            .map_err(|e| e.to_string())?;
        let failed: Vec<Value> =
            done.failed.iter().map(|(id, why, over)| json!({"id": id, "error": why, "givenUp": over})).collect();
        Ok(json!({"prepared": done.ready.len(), "failed": failed}))
    }

    fn concurrency(&self) -> usize {
        1
    }

    fn ready(&self, _running: usize) -> bool {
        self.streaming.can_prepare()
    }
}

/// Reads what is in media files and where their keyframes are, for streaming. With a file id, that
/// file; otherwise the files not read yet, a few at a time.
struct ReadFacts(ar_stream::Streaming);

#[async_trait]
impl JobHandler for ReadFacts {
    async fn run(&self, payload: Value) -> Result<Value, String> {
        let files = match payload["mediaFileId"].as_i64() {
            Some(id) => vec![id],
            None => {
                let streaming = self.0.clone();
                tokio::task::spawn_blocking(move || streaming.files_to_read(50))
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())?
            }
        };
        let mut read = 0;
        let mut failed = Vec::new();
        for id in files {
            match self.0.read_facts(id, true).await {
                Ok(stored) if stored.error.is_none() => read += 1,
                Ok(stored) => failed.push(json!({"mediaFileId": id, "error": stored.error})),
                // ffprobe is missing: the next file would fail the same way.
                Err(ar_stream::Error::Tool(why)) => return Err(why),
                Err(e) => failed.push(json!({"mediaFileId": id, "error": e.to_string()})),
            }
        }
        Ok(json!({"read": read, "failed": failed}))
    }
}

/// Asks TheIntroDB for openings and credits that are not known here, while an admin has that switched on.
async fn ask_for_marks(streaming: ar_stream::Streaming) {
    use ar_sources::theintrodb::Answer;
    let service = ar_sources::theintrodb::TheIntroDb::default();
    loop {
        let question = streaming.next_question().unwrap_or_else(|error| {
            tracing::warn!(%error, "what to ask TheIntroDB could not be found");
            None
        });
        let mut pause = std::time::Duration::from_secs(if question.is_some() { 3 } else { 60 });
        if let Some(q) = question {
            match service.parts(q.tmdb_id, q.episode, q.duration).await {
                Ok(Answer::Parts(parts)) => {
                    let found: Vec<_> = parts
                        .into_iter()
                        .map(|p| ar_stream::skips::Found { kind: p.kind.into(), start: p.start, end: p.end })
                        .collect();
                    if let Err(error) = streaming.keep_answer(q.media_file_id, &found) {
                        tracing::warn!(%error, "what TheIntroDB said could not be kept");
                        pause = std::time::Duration::from_secs(900);
                    }
                }
                Ok(Answer::Later(wait)) => pause = wait,
                Err(error) => {
                    tracing::info!(%error, "TheIntroDB did not answer; it is asked again in an hour");
                    pause = std::time::Duration::from_secs(3600);
                }
            }
        }
        tokio::time::sleep(pause).await;
    }
}

/// Converts videos in the libraries that ask for it, one file at a time.
struct ConvertFiles(ar_import::Importer);

#[async_trait]
impl JobHandler for ConvertFiles {
    async fn run(&self, payload: Value) -> Result<Value, String> {
        // One that could not be settled before, as its disk was not there.
        self.0.settle_switches().await.map_err(|e| e.to_string())?;
        let items = match payload["itemId"].as_i64() {
            Some(item) => vec![item],
            None => self.0.items_to_convert(20).map_err(|e| e.to_string())?,
        };
        let mut done = Vec::new();
        for item in items {
            match self.0.convert_item(item).await {
                Ok(outcome) => done.push(json!({"itemId": item, "outcome": outcome})),
                // ffmpeg is missing or failed: report the error when nothing converted yet; else
                // stop here and let the next run try the remaining files.
                Err(error) => {
                    if done.is_empty() {
                        return Err(error.to_string());
                    }
                    done.push(json!({"itemId": item, "error": error.to_string()}));
                    break;
                }
            }
        }
        Ok(json!({"files": done}))
    }

    fn concurrency(&self) -> usize {
        // A conversion uses every processor core by itself.
        1
    }
}

/// Reads played marks from Plex and Jellyfin.
struct WatchSync(ar_mediaservers::MediaServers);

#[async_trait]
impl JobHandler for WatchSync {
    async fn run(&self, _payload: Value) -> Result<Value, String> {
        let report = self.0.sync_watched().await.map_err(|e| e.to_string())?;
        serde_json::to_value(report).map_err(|e| e.to_string())
    }
}

/// Tells the media servers to rescan a library after a file was added or removed.
struct LibraryChanged(ar_mediaservers::MediaServers);

#[async_trait]
impl JobHandler for LibraryChanged {
    async fn run(&self, payload: Value) -> Result<Value, String> {
        // A library that is not there any more: the section that showed it finds nothing now.
        if let (Some(server), Some(key)) = (payload["serverId"].as_i64(), payload["serverKey"].as_str()) {
            let told = self.0.section_changed(server, key).await.map_err(|e| e.to_string())?;
            return Ok(json!({"serversTold": usize::from(told)}));
        }
        let library_id = payload["libraryId"].as_i64().ok_or("the job has no libraryId")?;
        let told = self.0.library_changed(library_id).await.map_err(|e| e.to_string())?;
        Ok(json!({"serversTold": told}))
    }

    fn concurrency(&self) -> usize {
        2
    }
}

/// Stops the downloads of an item whose last request was cancelled.
struct CancelDownload {
    usenet: ar_usenet::Usenet,
    torrents: ar_torrent::Torrents,
    indexers: ar_indexers::Indexers,
}

#[async_trait]
impl JobHandler for CancelDownload {
    async fn run(&self, payload: Value) -> Result<Value, String> {
        let item_id = payload["itemId"].as_i64().ok_or("the job has no itemId")?;
        if let Some(download_id) = payload["downloadId"].as_i64() {
            let torrents = self.torrents.open_downloads_of_item(item_id).map_err(|e| e.to_string())?;
            if torrents.contains(&download_id) {
                self.torrents.cancel(download_id).await.map_err(|e| e.to_string())?;
            } else {
                self.usenet.cancel(download_id).map_err(|e| e.to_string())?;
            }
            return Ok(json!({"stopped": 1}));
        }
        // Episodes that waited for one of these downloads look for their own release again.
        self.indexers.release_waiting_for_item(item_id).map_err(|e| e.to_string())?;
        let torrents = self.torrents.open_downloads_of_item(item_id).map_err(|e| e.to_string())?;
        for id in &torrents {
            self.torrents.cancel(*id).await.map_err(|e| e.to_string())?;
        }
        let stopped = torrents.len() + self.usenet.cancel_item(item_id).map_err(|e| e.to_string())?;
        Ok(json!({"stopped": stopped}))
    }
}

/// One plain request to the program that runs: an error when it does not answer that it is well.
fn ask_health(address: SocketAddr) -> Result<()> {
    use std::io::{Read, Write};
    let wait = std::time::Duration::from_secs(4);
    let mut stream = std::net::TcpStream::connect_timeout(&address, wait)
        .with_context(|| format!("nothing answers at {address}"))?;
    stream.set_read_timeout(Some(wait))?;
    stream.set_write_timeout(Some(wait))?;
    write!(stream, "GET /api/v1/health HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n")?;
    let mut start = [0u8; 12];
    stream.read_exact(&mut start).context("no answer in time")?;
    anyhow::ensure!(start.ends_with(b" 200"), "the answer was {}", String::from_utf8_lossy(&start));
    Ok(())
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    if cli.env_help {
        print!("{}", env_help());
        return Ok(());
    }
    let (reset_password, restore, healthcheck) = (cli.reset_password.clone(), cli.restore.clone(), cli.healthcheck);
    let config = Config::load(cli)?;
    if healthcheck {
        return ask_health(config.own_address());
    }
    config.create_layout()?;
    if let Some(file) = restore {
        return restore::restore(&config.data_dir, &config.database_path(), &file);
    }
    if let Some(username) = reset_password {
        return reset_password_of(&config, &username);
    }

    // Keep the guard alive so buffered log lines are written on exit. Logging and the data-folder
    // lock come before opening SQLite so migrations never run against a second live instance and
    // their log lines are never lost.
    let _log_guard = init_logging(&config)?;
    let lock = lock_data_dir(&config.data_dir)?;
    ar_db::closed::close_data_folder(&config.data_dir);
    let db = Db::open(&config.database_path()).context("cannot open the database")?;
    let settings = config.settings(db.clone()).context("cannot load the settings")?;
    use_proxy(&settings);

    let (page, work) = runtimes()?;
    let page_threads = page.handle().clone();
    drive(&work, run(config, db, settings, lock, page_threads))
}

/// Two sets of threads. The page and its API are answered by the first ("ar-page"); jobs,
/// downloads and the feeds run on the second ("ar-work"). A search that keeps the second busy
/// does not make a click wait, and the database lets what the first asks for go before the
/// second (see `ar_db::mark_background_thread`).
fn runtimes() -> Result<(tokio::runtime::Runtime, tokio::runtime::Runtime)> {
    let cores = std::thread::available_parallelism().map_or(4, usize::from);
    let page = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(cores.clamp(2, 8))
        .thread_name("ar-page")
        .enable_all()
        .build()
        .context("cannot start the threads of the page")?;
    let work = tokio::runtime::Builder::new_multi_thread()
        .thread_name("ar-work")
        .on_thread_start(start_background_thread)
        .enable_all()
        .build()
        .context("cannot start the threads of background work")?;
    Ok((page, work))
}

/// How much lower than the page's the priority of background threads is, on Linux (nice).
#[cfg(target_os = "linux")]
const BACKGROUND_NICE: i32 = 10;

/// A thread of background work: its database use waits for the page's, and on Linux the system
/// gives it the processor after the threads that answer the page. On a small machine that is
/// busy with downloads, other containers and more, a click is then answered first.
fn start_background_thread() {
    ar_db::mark_background_thread();
    #[cfg(target_os = "linux")]
    // SAFETY: setpriority with the id of the calling thread changes only that thread. Raising the
    // nice value needs no privilege.
    unsafe {
        let thread = libc::syscall(libc::SYS_gettid) as libc::id_t;
        libc::setpriority(libc::PRIO_PROCESS, thread, BACKGROUND_NICE);
    }
}

/// Run `future` to its end on the threads of background work. `block_on` drives it on the
/// calling thread, not on one of the runtime's own, so that thread is marked as background too:
/// its reads and writes must not go before the page's.
fn drive<T>(work: &tokio::runtime::Runtime, future: impl std::future::Future<Output = T>) -> T {
    start_background_thread();
    work.block_on(future)
}

/// The variables AlphaReign reads from the environment it is started in, as text to print or to keep
/// as a page of the documentation.
fn env_help() -> String {
    let mut text = String::from(
        "# Environment variables\n\n\
         AlphaReign reads these when it starts. A variable that is set goes before what is saved in the app,\n\
         and the app then shows that setting as fixed. Each variable of a setting can also be given\n\
         as a file: add `_FILE` to its name and give the path of a file that holds the value. That is\n\
         how a Docker secret is handed over. A value AlphaReign cannot use stops it from starting, with a\n\
         message that names the variable.\n\n\
         ## Start-up\n\n\
         | Variable | What it is |\n|---|---|\n\
         | `AR_DATA_DIR` | The folder for the database, logs, backups and cache. Default `data` beside the program. |\n\
         | `AR_MEDIA_DIR` | One folder for the libraries and the downloads. Default `media` beside the program. |\n\
         | `AR_HOST` | The address to listen on. Default `0.0.0.0`. |\n\
         | `AR_CONFIG` | The file with start-up values. Default `alphareign.yaml` beside the program. |\n\
         | `AR_LOG_LEVEL` | `error`, `warn`, `info`, `debug` or `trace`. Default `info`. |\n\
         | `AR_ADMIN_USERNAME` | With the next one: the admin account, made at the first start when no account exists. |\n\
         | `AR_ADMIN_PASSWORD` | The admin's password, at least 10 characters. `AR_ADMIN_PASSWORD_FILE` names a file that holds it. |\n",
    );
    let mut group = "";
    for (name, def) in ar_db::settings::env_list() {
        if def.group != group {
            group = def.group;
            text.push_str(&format!("\n## {group}\n\n| Variable | Kind | Default | What it is |\n|---|---|---|---|\n"));
        }
        let (kind, default) = match def.kind {
            ar_db::SettingKind::Bool => ("true or false", (def.default)().to_string()),
            ar_db::SettingKind::Int => ("number", (def.default)().to_string()),
            ar_db::SettingKind::Text => ("text", (def.default)().as_str().unwrap_or_default().to_string()),
            // A secret has no default to show.
            ar_db::SettingKind::Secret => ("secret", String::new()),
        };
        let default = if default.is_empty() { String::new() } else { format!("`{default}`") };
        // A bar inside a text would end the column of the table.
        let help = def.help.replace('|', "\\|");
        text.push_str(&format!(
            "| `{name}` | {kind} | {default} | **{}.** {help} |\n",
            def.label.trim_end_matches('.')
        ));
    }
    text
}

/// Make the admin account from the environment at the first start, so that an install by
/// Docker needs no visit to the set-up page for it. Nothing is done once an account exists.
fn admin_from_env(db: &Db, config: &Config) -> Result<()> {
    let Ok(username) = std::env::var("AR_ADMIN_USERNAME") else {
        // No account in the environment: the one in alphareign.yaml, when there is one.
        let Some((username, password)) = &config.admin else { return Ok(()) };
        if ar_server::auth::user_count(db).map_err(|e| anyhow::anyhow!(e.message))? == 0 {
            ar_server::auth::create_user(db, username, password, "admin").map_err(|e| {
                anyhow::anyhow!("the admin account from alphareign.yaml could not be made: {}", e.message)
            })?;
            tracing::info!(user = %username.trim(), "created the admin account from alphareign.yaml");
        }
        return Ok(());
    };
    let password = match std::env::var("AR_ADMIN_PASSWORD") {
        Ok(password) => password,
        Err(_) => match std::env::var("AR_ADMIN_PASSWORD_FILE") {
            Ok(path) => std::fs::read_to_string(path.trim())
                .with_context(|| format!("cannot read the file of AR_ADMIN_PASSWORD_FILE, {}", path.trim()))?
                .trim()
                .to_string(),
            Err(_) => anyhow::bail!(
                "AR_ADMIN_USERNAME is set, so AR_ADMIN_PASSWORD or AR_ADMIN_PASSWORD_FILE must be set too."
            ),
        },
    };
    if ar_server::auth::user_count(db).map_err(|e| anyhow::anyhow!(e.message))? > 0 {
        return Ok(());
    }
    ar_server::auth::create_user(db, &username, &password, "admin")
        .map_err(|e| anyhow::anyhow!("the admin account from AR_ADMIN_USERNAME could not be made: {}", e.message))?;
    tracing::info!(user = %username.trim(), "created the admin account from the environment");
    Ok(())
}

/// Send web requests through the proxy from the settings, when one is set. The web library
/// reads these variables when it makes a client, so they are set before the worker runtimes start.
fn use_proxy(settings: &Settings) {
    let proxy = settings.get_text("network.proxy_url").trim().to_string();
    if proxy.is_empty() {
        return;
    }
    if !["http://", "https://", "socks5://", "socks5h://"].iter().any(|start| proxy.starts_with(start)) {
        tracing::warn!(
            "the proxy address in the settings is not used: it must start with http://, https:// or socks5://"
        );
        return;
    }
    // Machines of the home network are reached directly: a media server, FlareSolverr, a local indexer.
    let direct = "localhost,127.0.0.1,::1,10.0.0.0/8,172.16.0.0/12,192.168.0.0/16,169.254.0.0/16,.local,.lan,.home";
    // SAFETY: the threads that run by now (the log writer, the database checkpoint) read no
    // environment variables, and no work has started.
    unsafe {
        std::env::set_var("ALL_PROXY", &proxy);
        std::env::set_var("HTTPS_PROXY", &proxy);
        std::env::set_var("HTTP_PROXY", &proxy);
        if std::env::var_os("NO_PROXY").is_none() {
            std::env::set_var("NO_PROXY", direct);
        }
    }
}

/// Give a user a new password and print it. The user's sign-ins on other devices end.
fn reset_password_of(config: &Config, username: &str) -> Result<()> {
    let db = Db::open(&config.database_path()).context("cannot open the database")?;
    let password: String = ar_server::auth::random_token().chars().take(16).collect();
    let hash = ar_server::auth::hash_password(&password).map_err(|e| anyhow::anyhow!(e.message))?;
    let conn = db.write();
    let changed = conn.execute(
        "UPDATE user SET password_hash = ?1 WHERE username = ?2 COLLATE NOCASE",
        ar_db::rusqlite::params![hash, username],
    )?;
    if changed == 0 {
        let names: Vec<String> = conn
            .prepare("SELECT username FROM user WHERE parent_id IS NULL ORDER BY username")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        if names.is_empty() {
            anyhow::bail!("There is no account yet. Open AlphaReign in a browser to make the first one.");
        }
        anyhow::bail!("There is no user named {username}. The users are: {}.", names.join(", "));
    }
    conn.execute(
        "DELETE FROM session WHERE user_id = (SELECT id FROM user WHERE username = ?1 COLLATE NOCASE)",
        [username],
    )?;
    conn.execute(
        "DELETE FROM device WHERE user_id = (SELECT id FROM user WHERE username = ?1 COLLATE NOCASE)",
        [username],
    )?;
    println!("The new password of {username} is: {password}");
    println!("Sign in with it and change it under My settings.");
    Ok(())
}

/// What is written to the log, by the level from the settings.
fn log_filter(level: &str) -> Result<EnvFilter> {
    EnvFilter::try_new(format!("{level},{}", log_lines::QUIET))
        .or_else(|_| EnvFilter::try_new("info"))
        .context("invalid log level")
}

fn init_logging(config: &Config) -> Result<tracing_appender::non_blocking::WorkerGuard> {
    let file = log_file::ClosedLog::open(config.logs_dir()).context("cannot open the log folder")?;
    let (file, guard) = tracing_appender::non_blocking(file);
    tracing_subscriber::registry()
        .with(log_filter(&config.log_level)?)
        // Colours only for a person at a terminal: `docker logs` and a service's journal get plain
        // text. So does Windows, whose console window shows the colour codes as signs.
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(!cfg!(windows) && std::io::IsTerminal::is_terminal(&std::io::stdout()))
                .with_writer(log_lines::Shortened(std::io::stdout)),
        )
        .with(tracing_subscriber::fmt::layer().with_ansi(false).with_writer(log_lines::Shortened(file)))
        .init();
    Ok(guard)
}

/// Only one AlphaReign may use a data folder: two would each run the same jobs and downloads.
/// The lock is held for as long as the returned file lives. A start waits a short time,
/// so that a restart can begin while the old program is still finishing.
fn lock_data_dir(data_dir: &std::path::Path) -> Result<std::fs::File> {
    std::fs::create_dir_all(data_dir).with_context(|| format!("cannot create {}", data_dir.display()))?;
    let path = data_dir.join("alphareign.lock");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .with_context(|| format!("cannot open {}", path.display()))?;
    for waited in 0..60 {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(std::fs::TryLockError::WouldBlock) => {
                if waited == 0 {
                    tracing::info!("another AlphaReign uses this data folder; waiting up to a minute for it to stop");
                }
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
            // A file system with no locks (some network shares) must not stop AlphaReign from starting.
            Err(std::fs::TryLockError::Error(error)) => {
                tracing::warn!(%error, "the data folder cannot be locked; make sure only one AlphaReign uses it");
                return Ok(file);
            }
        }
    }
    anyhow::bail!("another AlphaReign is running with the data folder {}. Stop it first.", data_dir.display())
}

/// The media folder can be mounted one folder higher since the last start. The libraries are looked for before anything
/// makes a folder or looks for a file, and then the folders of the downloads are made where they belong.
fn follow_media_folder(config: &Config, db: &Db, settings: &Settings) -> Result<()> {
    use ar_takeover::mount::{Followed, follow, follow_torrents};
    let set = settings.get_text("storage.media_dir");
    let root = match &config.media_dir {
        Some(fixed) => fixed.clone(),
        None if set.trim().is_empty() => config.default_media_dir.clone(),
        None => std::path::PathBuf::from(set.trim()),
    };
    match follow(db, &root) {
        Ok(Followed::Lost(why)) => tracing::warn!("{why} Nothing was changed. Is the disk connected?"),
        Ok(_) => {}
        Err(error) => tracing::error!(%error, "the media folder could not be looked at"),
    }
    let inside = ar_db::media::inside(db)?;
    let downloads = ar_db::media::downloads(&root, inside.as_deref());
    match follow_torrents(&config.data_dir, &root, &downloads) {
        Ok(0) => {}
        Ok(many) => tracing::info!(many, "torrents go on in the folder where the downloads are now"),
        Err(error) => tracing::warn!(%error, "the folders of the torrents could not be put right"),
    }
    config.create_downloads(inside.as_deref())
}

/// Start everything and run until a stop signal. This runs on the threads of background work;
/// the web server is started on `page`, the threads that answer the page.
async fn run(
    config: Config,
    db: Db,
    settings: Settings,
    _lock: std::fs::File,
    page: tokio::runtime::Handle,
) -> Result<()> {
    tracing::info!(data_dir = %config.data_dir.display(), "starting AlphaReign {}", ar_server::VERSION);

    admin_from_env(&db, &config)?;

    // Each kind of job has its own limit (one Usenet download, a few torrents, two searches), so
    // the limit for all of them together only has to keep the machine from doing everything at once.
    // It must be well above the long-running kinds, or downloads would hold up the short jobs.
    let jobs = Jobs::new(db.clone(), 16);
    // Housekeeping is registered once the libraries are known, below; it is due every hour.
    jobs.schedule_with_delay("housekeeping", 3600, 30)?;

    let (stop, shutdown) = watch::channel(false);
    // Torrents that an earlier version queued in the Usenet line move to their own: there a
    // long line of Usenet downloads cannot keep them from starting.
    let moved = db.write().execute(
        "UPDATE job SET kind = ?1 WHERE kind = ?2 AND state = 'queued'
            AND json_extract(payload, '$.downloadId') IN (SELECT id FROM download WHERE protocol = 'torrent')",
        ar_db::rusqlite::params![JOB_TORRENT, ar_indexers::JOB_DOWNLOAD],
    )?;
    if moved > 0 {
        tracing::info!(count = moved, "torrents waiting in the Usenet line moved to their own");
    }
    // A download whose import was given up on, or lost, is imported again: an older version left
    // such a download "importing" for ever.
    let stranded = ar_import::requeue_stranded_imports(&db, &jobs)?;
    if !stranded.is_empty() {
        tracing::info!(downloads = ?stranded, "downloads left waiting for their import are imported again");
    }

    follow_media_folder(&config, &db, &settings)?;
    let state = AppState::new(
        db,
        settings,
        jobs.clone(),
        config.data_dir.clone(),
        config.media_dir.clone(),
        config.default_media_dir.clone(),
    );
    let seeded = config.seed.apply(&state)?;
    if seeded > 0 {
        tracing::info!(made = seeded, "made what alphareign.yaml asks for and was not there yet");
    }
    jobs.register(
        "housekeeping",
        Housekeeping {
            db: state.db.clone(),
            settings: state.settings.clone(),
            jobs: jobs.clone(),
            data_dir: config.data_dir.clone(),
            catalog: state.catalog.clone(),
        },
    );
    jobs.register(ar_lifecycle::JOB_SWEEP, Sweep(state.lifecycle.clone()));
    jobs.schedule(ar_lifecycle::JOB_SWEEP, 300)?;
    jobs.register(
        ar_indexers::JOB_POLL_FEEDS,
        PollFeeds {
            indexers: state.indexers.clone(),
            rules: state.file_rules.clone(),
            settings: state.settings.clone(),
        },
    );
    jobs.schedule_with_delay(ar_indexers::JOB_POLL_FEEDS, 900, 15)?;
    jobs.register(ar_server::download_routes::JOB_RESUME, ResumeDownloads(state.settings.clone()));
    jobs.register(ar_lifecycle::JOB_CHECK_FILES, CheckFiles(state.lifecycle.clone()));
    jobs.schedule_with_delay(ar_lifecycle::JOB_CHECK_FILES, 3600, 45)?;
    jobs.register(ar_lifecycle::JOB_SEARCH_ITEM, SearchItem(state.indexers.clone(), state.settings.clone()));
    jobs.register(
        ar_indexers::JOB_DOWNLOAD,
        Download {
            usenet: state.usenet.clone(),
            indexers: state.indexers.clone(),
            rules: state.file_rules.clone(),
            jobs: jobs.clone(),
            db: state.db.clone(),
            settings: state.settings.clone(),
        },
    );
    // Each library has its folder, also after the media folder was set or moved.
    for library in state.catalog.libraries()? {
        let folder = state.catalog.library_path(&library);
        std::fs::create_dir_all(&folder).with_context(|| format!("cannot create {}", folder.display()))?;
    }
    // Downloads the last shutdown cut off start again. One whose job is still in the table is picked up by that job.
    for id in state.usenet.recover_interrupted()? {
        let has_job: bool = state.db.read()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM job WHERE kind = ?1 AND state IN ('queued', 'running')
                           AND json_extract(payload, '$.downloadId') = ?2)",
            ar_db::rusqlite::params![ar_indexers::JOB_DOWNLOAD, id],
            |r| r.get(0),
        )?;
        if !has_job {
            jobs.enqueue(ar_indexers::JOB_DOWNLOAD, json!({"downloadId": id}), 10)?;
        }
        tracing::warn!(download = id, "a download interrupted by the last shutdown starts again");
    }
    // The same for torrents. Their files stay, and the downloader fetches only what is not there yet.
    for id in state.torrents.recover_interrupted()? {
        let has_job: bool = state.db.read()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM job WHERE kind = ?1 AND state IN ('queued', 'running')
                           AND json_extract(payload, '$.downloadId') = ?2)",
            ar_db::rusqlite::params![JOB_TORRENT, id],
            |r| r.get(0),
        )?;
        if !has_job {
            jobs.enqueue(JOB_TORRENT, json!({"downloadId": id}), 10)?;
        }
        tracing::warn!(download = id, "a torrent interrupted by the last shutdown goes on");
    }
    // A download that waits with no job to run it would wait for ever. It runs when its item
    // still needs it, and is stopped when the item got its file another way.
    let orphans: Vec<(i64, String, bool)> = {
        let conn = state.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT d.id, d.protocol, (i.state = 'downloading' OR d.is_upgrade = 1)
               FROM download d JOIN item i ON i.id = d.item_id
              WHERE d.state = 'queued'
                AND NOT EXISTS (SELECT 1 FROM job j WHERE j.kind IN (?1, ?2) AND j.state IN ('queued', 'running')
                                AND json_extract(j.payload, '$.downloadId') = d.id)",
        )?;
        stmt.query_map(ar_db::rusqlite::params![ar_indexers::JOB_DOWNLOAD, JOB_TORRENT], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?
        .collect::<ar_db::rusqlite::Result<_>>()?
    };
    for (id, protocol, needed) in orphans {
        if needed {
            let kind = if protocol == "torrent" { JOB_TORRENT } else { ar_indexers::JOB_DOWNLOAD };
            jobs.enqueue(kind, json!({"downloadId": id}), 10)?;
            tracing::warn!(download = id, "a waiting download had no job and starts now");
        } else {
            state.db.write().execute(
                "UPDATE download SET state = 'cancelled', finished_at = unixepoch(),
                        error = 'Not needed: the item already has its file.' WHERE id = ?1",
                [id],
            )?;
            tracing::warn!(download = id, "a waiting download was not needed any more and is stopped");
        }
    }
    jobs.register(
        JOB_TORRENT,
        TorrentDownload {
            torrents: state.torrents.clone(),
            indexers: state.indexers.clone(),
            rules: state.file_rules.clone(),
            jobs: jobs.clone(),
            db: state.db.clone(),
            settings: state.settings.clone(),
        },
    );
    jobs.register(JOB_SEEDING, TorrentSeeding(state.torrents.clone()));
    jobs.register(
        "anidb_identify",
        IdentifyAnime {
            db: state.db.clone(),
            settings: state.settings.clone(),
            catalog: state.catalog.clone(),
            lifecycle: state.lifecycle.clone(),
            anidb: state.anidb.clone(),
            data_dir: config.data_dir.clone(),
        },
    );
    jobs.schedule_with_delay("anidb_identify", 600, 20)?;
    jobs.register("definitions_update", UpdateDefinitions(state.indexers.clone()));
    jobs.schedule_with_delay("definitions_update", 7 * 86_400, 120)?;
    for kind in [ar_subtitles::JOB_SUBTITLES, ar_subtitles::JOB_SUBTITLE_RETRY] {
        jobs.register(
            kind,
            FindSubtitles {
                subtitles: state.subtitles.clone(),
                settings: state.settings.clone(),
                db: state.db.clone(),
                jobs: jobs.clone(),
            },
        );
    }
    jobs.schedule_with_delay(ar_subtitles::JOB_SUBTITLE_RETRY, 6 * 3600, 90)?;
    let make_importer = || {
        let s1 = state.streaming.clone();
        let s2 = state.streaming.clone();
        ar_import::Importer::new(state.db.clone(), jobs.clone(), state.catalog.clone(), state.lifecycle.clone())
            .with_tools(move || s1.ffmpeg(), move || s2.ffprobe())
            .with_judge(state.file_rules.judge())
    };
    state.judge_packs_early(make_importer());
    jobs.register(
        ar_import::JOB_LIBRARY_SCAN,
        LibraryScan {
            importer: make_importer(),
            db: state.db.clone(),
            catalog: state.catalog.clone(),
            anidb: state.anidb.clone(),
            data_dir: config.data_dir.clone(),
        },
    );
    jobs.register(ar_server::notify::JOB_NOTIFY, Notify { db: state.db.clone(), settings: state.settings.clone() });
    jobs.schedule(JOB_SEEDING, 900)?;
    jobs.register(
        ar_lifecycle::JOB_CANCEL_DOWNLOAD,
        CancelDownload {
            usenet: state.usenet.clone(),
            torrents: state.torrents.clone(),
            indexers: state.indexers.clone(),
        },
    );
    jobs.register(ar_import::convert::JOB_CONVERT, ConvertFiles(make_importer()));
    // Also on a schedule: for the other files of a season pack, and after a failure.
    jobs.schedule(ar_import::convert::JOB_CONVERT, 1800)?;
    jobs.register(ar_import::JOB_FILL_QUALITIES, FillQualities(make_importer()));
    // Every hour, before the search for upgrades needs them: 100 files a run.
    jobs.schedule(ar_import::JOB_FILL_QUALITIES, 3600)?;
    jobs.register("upgrade_search", UpgradeSearch(state.indexers.clone(), state.settings.clone()));
    jobs.register(ar_rules::night::JOB_NIGHT, NightSearch(state.clone()));
    jobs.schedule(ar_rules::night::JOB_NIGHT, 300)?;
    jobs.schedule("upgrade_search", ar_indexers::UPGRADES_EVERY_SECS)?;
    jobs.register(
        "refresh_series",
        RefreshSeries {
            catalog: state.catalog.clone(),
            lifecycle: state.lifecycle.clone(),
            anidb: state.anidb.clone(),
        },
    );
    jobs.schedule("refresh_series", 3600)?;
    jobs.register(ar_mediaservers::JOB_WATCH_SYNC, WatchSync(state.media_servers.clone()));
    jobs.schedule(ar_mediaservers::JOB_WATCH_SYNC, 60)?;
    jobs.register(ar_lifecycle::JOB_LIBRARY_CHANGED, LibraryChanged(state.media_servers.clone()));
    let sources =
        ar_sources::Sources::new(state.db.clone(), state.catalog.clone(), state.lifecycle.clone(), make_importer())
            .with_cache_dir(config.data_dir.join("cache"))
            .with_anidb(state.anidb.clone());
    jobs.register(
        ar_sources::JOB_ADD_ANIME,
        AddAnime {
            sources: sources.clone(),
            lifecycle: state.lifecycle.clone(),
            catalog: state.catalog.clone(),
            db: state.db.clone(),
        },
    );
    jobs.register(ar_sources::JOB_IMPORT_APP, ImportFromApp(sources));
    jobs.register(
        ar_takeover::list::JOB_LIST,
        TakeOverList(ar_takeover::list::ListMaker::new(
            state.db.clone(),
            &config.data_dir,
            &state.catalog.libraries_root(),
        )),
    );
    let go = {
        let services = ar_server::takeover_go_routes::services(&state);
        TakeOverGo { go: ar_takeover::go::Go::new(services.clone()), done: ar_takeover::done::Done::new(services) }
    };
    // A kill may have come between the disk and the database: before anything looks for files, both say the same again.
    if let Err(error) = go.go.recover() {
        tracing::error!(%error, "the files of a takeover that was broken off could not be looked at");
    }
    if let Err(error) = make_importer().settle_switches().await {
        tracing::error!(%error, "files that were to be replaced when the server stopped could not be looked at");
    }
    jobs.register(ar_takeover::go::JOB_GO, go);
    jobs.schedule(ar_takeover::go::JOB_GO, 300)?;
    jobs.register(
        ar_takeover::JOB_TAKEOVER,
        TakeOver(ar_takeover::Takeover::new(
            state.db.clone(),
            state.catalog.clone(),
            state.lifecycle.clone(),
            make_importer(),
            state.media_servers.clone(),
        )),
    );
    jobs.register(
        JOB_IMPORT,
        ImportDownload {
            jobs: jobs.clone(),
            importer: make_importer(),
            usenet: state.usenet.clone(),
            torrents: state.torrents.clone(),
            indexers: state.indexers.clone(),
            streaming: state.streaming.clone(),
            rules: state.file_rules.clone(),
            events: state.events.clone(),
            db: state.db.clone(),
        },
    );
    jobs.register(ar_rules::JOB_RULES, FileRules(state.clone()));
    jobs.schedule_with_delay(ar_rules::JOB_RULES, 600, 60)?;
    jobs.register(ar_rules::JOB_PROVE, ProveReplacement(state.file_rules.clone()));
    // Streaming: facts and keyframes of new files in the background, ffmpeg tested at start,
    // pieces of an earlier run removed, and sessions nobody uses ended.
    jobs.register(ar_stream::JOB_READ_FACTS, ReadFacts(state.streaming.clone()));
    jobs.schedule(ar_stream::JOB_READ_FACTS, 600)?;
    jobs.register(
        ar_stream::offline::JOB_PREPARE_OFFLINE,
        PrepareOffline { db: state.db.clone(), streaming: state.streaming.clone(), events: state.events.clone() },
    );
    jobs.schedule_with_delay(ar_stream::offline::JOB_PREPARE_OFFLINE, 300, 30)?;
    // Start the job queue only after every handler is registered and interrupted downloads have
    // been restored to `queued`.
    let queue = tokio::spawn({
        let jobs = jobs.clone();
        let shutdown = shutdown.clone();
        async move { jobs.run(shutdown).await }
    });
    state.streaming.clear_cache();
    if state.torrents.has_seeding() {
        let torrents = state.torrents.clone();
        tokio::spawn(async move {
            let _ = torrents.finish_seeding().await;
        });
    }
    tokio::spawn({
        let streaming = state.streaming.clone();
        let on = state.settings.get_bool("streaming.enabled");
        async move {
            // Off, the test waits for the first stream: no ffmpeg work at start on a server that
            // does not stream.
            if on {
                streaming.detect_capabilities().await;
            }
        }
    });
    tokio::spawn({
        let streaming = state.streaming.clone();
        async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(15)).await;
                let s = streaming.clone();
                let _ = tokio::task::spawn_blocking(move || s.housekeeping()).await;
            }
        }
    });
    match ar_catalog::renew_sort_names(&state.db) {
        Ok(0) => {}
        Ok(count) => tracing::info!(count, "names to sort by are without accents now"),
        Err(error) => tracing::warn!(%error, "the names to sort by could not be renewed"),
    }
    if let Err(error) = state.streaming.recover_versions() {
        tracing::warn!(%error, "the kept versions could not be looked at");
    }
    let versions_task = tokio::spawn({
        let streaming = state.streaming.clone();
        let mut stop = stop.subscribe();
        async move {
            let mut pause = 20;
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(std::time::Duration::from_secs(pause)) => {}
                    _ = stop.changed() => return,
                }
                if *stop.borrow() {
                    return;
                }
                let s = streaming.clone();
                if let Ok(Err(error)) = tokio::task::spawn_blocking(move || s.look_at_versions()).await {
                    tracing::warn!(%error, "the kept versions could not be looked at");
                }
                if *stop.borrow() {
                    return;
                }
                pause = match streaming.make_next_version().await {
                    Ok(true) => 1,
                    Ok(false) => 20,
                    Err(ar_stream::Error::Stopped) if *stop.borrow() => return,
                    Err(error) => {
                        tracing::warn!(%error, "no version could be made");
                        300
                    }
                };
            }
        }
    });
    // Apart from the making, which can take hours: the room of what was deleted is wanted now.
    let gone_versions_task = tokio::spawn({
        let streaming = state.streaming.clone();
        let mut stop = stop.subscribe();
        async move {
            while !*stop.borrow() {
                tokio::select! {
                    _ = tokio::time::sleep(std::time::Duration::from_secs(30)) => {}
                    _ = stop.changed() => return,
                }
                let s = streaming.clone();
                match tokio::task::spawn_blocking(move || s.drop_versions_of_deleted()).await {
                    Ok(Ok(0)) | Err(_) => {}
                    Ok(Ok(count)) => tracing::info!(count, "the versions of deleted files are deleted too"),
                    Ok(Err(error)) => tracing::warn!(%error, "the versions of deleted files could not be deleted"),
                }
            }
        }
    });
    let night_task = tokio::spawn({
        let streaming = state.streaming.clone();
        let mut stop = stop.subscribe();
        async move {
            loop {
                if *stop.borrow() {
                    return;
                }
                // By night, one file after another, listened to and given its pictures in turn; else a look now
                // and then whether it is night.
                let pause = match streaming.night_work().await {
                    Ok(true) => 1,
                    Ok(false) => 60,
                    Err(ar_stream::Error::Stopped) if *stop.borrow() => return,
                    Err(error) => {
                        tracing::warn!(%error, "the work of the night stopped for a while");
                        900
                    }
                };
                tokio::select! {
                    _ = tokio::time::sleep(std::time::Duration::from_secs(pause)) => {}
                    _ = stop.changed() => return,
                }
            }
        }
    });
    let marks_task = tokio::spawn({
        let streaming = state.streaming.clone();
        let mut stop = stop.subscribe();
        async move {
            tokio::select! {
                _ = ask_for_marks(streaming) => {}
                _ = stop.changed() => {}
            }
        }
    });
    let addr = SocketAddr::new(config.host, state.settings.get_int("port").clamp(1, 65535) as u16);
    let announcer = if state.settings.get_bool("network.announce") {
        match ar_server::devices::server_id(&state) {
            Ok(id) => announce::Announcer::start(
                &state.settings.get_text("general.instance_name"),
                &id,
                env!("CARGO_PKG_VERSION"),
                addr,
            ),
            Err(_) => None,
        }
    } else {
        None
    };
    let server = page.spawn(ar_server::serve(state.clone(), addr, shutdown));

    tokio::select! {
        _ = stop_signal() => tracing::info!("stop signal received, shutting down"),
        result = server => {
            // The server only ends by itself when it could not start or it failed.
            state.streaming.stop_background();
            let _ = stop.send(true);
            state.streaming.end_all();
            let _ = tokio::time::timeout(std::time::Duration::from_secs(6), async {
                let _ = tokio::join!(versions_task, gone_versions_task, night_task, marks_task, queue);
            })
            .await;
            let _ = state.db.checkpoint_truncate();
            return result.context("server task failed")?.with_context(|| format!("cannot listen on {addr}"));
        }
    }

    drop(announcer);
    state.streaming.stop_background();
    let _ = stop.send(true);
    state.streaming.end_all();
    let _ = tokio::time::timeout(std::time::Duration::from_secs(3), state.anidb.sign_out()).await;
    let _ = tokio::time::timeout(std::time::Duration::from_secs(6), async {
        let _ = tokio::join!(versions_task, gone_versions_task, night_task, marks_task, queue);
    })
    .await;
    let _ = state.db.checkpoint_truncate();
    tracing::info!("stopped");
    Ok(())
}

/// Resolves on Ctrl-C, and on SIGTERM where that exists.
async fn stop_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
}

#[cfg(test)]
mod thread_tests {
    use super::{drive, runtimes};

    #[test]
    fn background_work_and_the_page_run_on_threads_of_their_own() {
        let (page_runtime, work) = runtimes().unwrap();
        let page = page_runtime.handle().clone();
        let name = || std::thread::current().name().unwrap_or("").to_string();
        // What `run` does on its own thread, what it spawns and what it hands to the blocking
        // pool is background work; the page's threads are not.
        let (own, spawned, blocking, on_page) = std::thread::spawn(move || {
            drive(&work, async move {
                let own = ar_db::on_background_thread();
                let spawned = tokio::spawn(async move { (ar_db::on_background_thread(), name()) }).await.unwrap();
                let blocking = tokio::task::spawn_blocking(ar_db::on_background_thread).await.unwrap();
                let on_page = page.spawn(async move { (ar_db::on_background_thread(), name()) }).await.unwrap();
                (own, spawned, blocking, on_page)
            })
        })
        .join()
        .unwrap();
        drop(page_runtime);
        assert!(own);
        assert_eq!(spawned, (true, "ar-work".to_string()));
        assert!(blocking);
        assert_eq!(on_page, (false, "ar-page".to_string()));
    }

    /// The nice value of the calling thread.
    #[cfg(target_os = "linux")]
    fn nice() -> i32 {
        // SAFETY: getpriority of the calling thread only reads.
        unsafe { libc::getpriority(libc::PRIO_PROCESS, libc::syscall(libc::SYS_gettid) as libc::id_t) }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn background_threads_run_at_a_lower_priority_than_the_page() {
        let (page_runtime, work) = runtimes().unwrap();
        let page = page_runtime.handle().clone();
        let (background, on_page) = std::thread::spawn(move || {
            drive(&work, async move {
                let background = tokio::spawn(async { nice() }).await.unwrap();
                let on_page = page.spawn(async { nice() }).await.unwrap();
                (background, on_page)
            })
        })
        .join()
        .unwrap();
        drop(page_runtime);
        assert!(background >= on_page + super::BACKGROUND_NICE.min(19 - on_page), "{background} {on_page}");
    }
}

#[cfg(test)]
mod anidb_tests {
    use super::IdentifyAnime;
    use serde_json::json;

    /// What came by the import is left alone until its takeover (docs/takeover.md).
    #[tokio::test]
    async fn nothing_of_it_is_told_to_anidb() {
        let db = ar_db::Db::open_temp().unwrap();
        let data_dir = db.path().parent().unwrap().to_path_buf();
        let settings = ar_db::Settings::load(db.clone()).unwrap();
        settings.set("anidb.mylist", json!(true)).unwrap();
        let catalog = ar_catalog::Catalog::new(db.clone(), settings.clone(), &data_dir);
        let jobs = ar_jobs::Jobs::new(db.clone(), 1);
        let lifecycle = ar_lifecycle::Lifecycle::new(db.clone(), settings.clone(), jobs, catalog.clone());
        // Nobody listens there: a question that is asked fails.
        let anidb = ar_anidb::AniDb::with_server(settings.clone(), "127.0.0.1:1");
        catalog.create_library("Anime", "anime", "keep", 1).unwrap();
        db.write()
            .execute_batch(
                "INSERT INTO user (id, username, role, created_at) VALUES (1, 'sam', 'admin', 1);
                 INSERT INTO title (id, kind, library_id, name, sort_name, added_at) VALUES (1, 'series', 1, 'Made Up', 'x', 1);
                 INSERT INTO item (id, title_id, kind, season_number, episode_number, state_changed_at)
                   VALUES (1, 1, 'episode', 1, 1, 1), (2, 1, 'episode', 1, 2, 1), (3, 1, 'episode', 1, 3, 1);
                 INSERT INTO media_file (item_id, library_id, path, size_bytes, added_at, anidb_fid, deleted_at)
                   VALUES (1, 1, 'a.mkv', 1, 1, NULL, NULL), (2, 1, 'b.mkv', 1, 1, 7, NULL), (3, 1, 'c.mkv', 1, 1, 8, 1);
                 UPDATE media_file SET anidb_checked_at = 1 WHERE anidb_fid IS NOT NULL;
                 INSERT INTO watch_state (user_id, item_id, played_at) VALUES (1, 2, 5);
                 INSERT INTO hands_off_title (title_id, at) VALUES (1, 1);",
            )
            .unwrap();
        let asks = IdentifyAnime { db: db.clone(), settings, catalog, lifecycle, anidb, data_dir };
        assert!(asks.files_to_ask().unwrap().is_empty());
        assert_eq!(asks.send_watched_marks().await, Ok(0));
        assert_eq!(asks.send_deleted_marks().await, Ok(0));
        db.write().execute("DELETE FROM hands_off_title", []).unwrap();
        assert_eq!(asks.files_to_ask().unwrap().len(), 1);
        assert!(asks.send_watched_marks().await.is_err() && asks.send_deleted_marks().await.is_err());
        // Nor is a viewing from before the import, also later.
        db.write().execute("UPDATE watch_state SET history_at = 1", []).unwrap();
        assert_eq!(asks.send_watched_marks().await, Ok(0));
    }
}
