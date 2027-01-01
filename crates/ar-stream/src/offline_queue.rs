//! The downloads the server prepares for devices: what each waits for, what happens when
//! preparing one fails, and when it is tried again.

use ar_db::DbError;
use ar_db::rusqlite::{OptionalExtension, params};

use crate::plan::Profile;
use crate::{Error, Result, Streaming, facts};

/// How often preparing a download is tried before it is given up.
pub const TRIES: i64 = 4;

/// Seconds between one try and the next.
const PAUSES: [i64; 3] = [5 * 60, 30 * 60, 2 * 3600];

/// What one look at the downloads to prepare did.
#[derive(Debug, Default)]
pub struct Prepared {
    /// Downloads that are ready now.
    pub ready: Vec<i64>,
    /// Downloads whose try failed, with the error, and whether they are given up.
    pub failed: Vec<(i64, String, bool)>,
}

/// Why preparing failed, in words for the person who asked for the download. The error itself (it
/// may name folders of the server) is only in the log.
pub fn reason(error: &Error) -> String {
    match error {
        Error::TooLong(limit) => format!(
            "The server is too slow to convert this file: after {} it was not done. The original quality or a smaller one may work.",
            hours(*limit)
        ),
        Error::NotFound => "The file is not in the library any more.".into(),
        Error::Unreadable(_) => "The file cannot be read. It may be damaged.".into(),
        Error::Tool(_) => "The server's converter (ffmpeg) does not start.".into(),
        Error::Killed(_) => {
            "The server's converter (ffmpeg) was stopped from outside several times. The server may have too little memory."
                .into()
        }
        Error::DiskFull => "The disk of the server is too full to prepare this file.".into(),
        Error::Io(_) => "The server could not write the prepared file. Its disk may be full.".into(),
        Error::Ffmpeg(_) | Error::Crashed(_) => "The server could not convert this file.".into(),
        _ => "The server could not prepare this file.".into(),
    }
}

fn hours(limit: std::time::Duration) -> String {
    let minutes = limit.as_secs().div_ceil(60).max(1);
    match (minutes / 60, minutes % 60) {
        (0, 1) => "1 minute".into(),
        (0, m) => format!("{m} minutes"),
        (1, 0) => "1 hour".into(),
        (h, 0) => format!("{h} hours"),
        (h, m) => format!("{h} h {m} min"),
    }
}

impl Streaming {
    /// Look at the file of a download and store what comes of it: ready, or to be prepared.
    /// Returns whether it has to be prepared.
    pub async fn place_download(&self, id: i64, item_id: i64, quality: &str, profile: &Profile) -> Result<bool> {
        let (wanted, device): (Option<i64>, Option<String>) = {
            let conn = self.inner.db.read()?;
            let sql = "SELECT wanted_version, device_key FROM offline_download WHERE id = ?1";
            conn.query_row(sql, [id], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()
                .map_err(DbError::from)?
                .unwrap_or_default()
        };
        let asked = match wanted {
            Some(0) => self.pick_file(item_id, None).ok(),
            // One that is gone meanwhile: the server chooses.
            Some(version) => self.pick_file(item_id, Some(-version)).ok(),
            None => None,
        };
        let info = match self.inspect_offline(item_id, asked, quality, profile, device.as_deref()).await {
            Ok(info) => info,
            Err(e) => {
                self.download_failed(id, None, &e)?;
                return Ok(false);
            }
        };
        let ready = info.prepared_key.is_none() || info.size_bytes.is_some();
        self.inner
            .db
            .write()
            .execute(
                "UPDATE offline_download
                    SET state = ?1, media_file_id = ?2, prepared_key = ?3, method = ?4, container = ?5,
                        size_bytes = ?6, version_id = ?9, error = NULL, retry_at = NULL,
                        version_name = (SELECT name FROM media_version WHERE id = ?9),
                        ready_at = CASE WHEN ?1 = 'ready' THEN ?7 END,
                        attempts = CASE WHEN ?1 = 'ready' THEN 0 ELSE attempts END, updated_at = ?7
                  WHERE id = ?8",
                params![
                    if ready { "ready" } else { "preparing" },
                    self.original_of(info.media_file_id),
                    info.prepared_key,
                    info.method,
                    info.container,
                    info.size_bytes,
                    facts::now(),
                    id,
                    (info.media_file_id < 0).then_some(-info.media_file_id)
                ],
            )
            .map_err(DbError::from)?;
        Ok(!ready)
    }

    /// Store that a try failed: tried again after a pause, or given up. Every device that waits for
    /// the same prepared file gets the same answer. `tried`: the quality that was being prepared; when
    /// somebody asked for another one meanwhile, or took the download off the list, the failure says
    /// nothing about it. Returns whether it is given up; None when it concerned nobody any more.
    pub fn download_failed(&self, id: i64, tried: Option<&str>, error: &Error) -> Result<Option<bool>> {
        let conn = self.inner.db.write();
        let tries: Option<i64> = conn
            .query_row(
                "SELECT attempts + 1 FROM offline_download
                  WHERE id = ?1 AND (?2 IS NULL OR (state = 'preparing' AND quality = ?2))",
                params![id, tried],
                |r| r.get(0),
            )
            .optional()
            .map_err(DbError::from)?;
        let Some(tries) = tries else { return Ok(None) };
        // What took too long once takes too long again.
        let over = tries >= TRIES || matches!(error, Error::TooLong(_));
        let now = facts::now();
        let retry_at = (!over).then(|| now + PAUSES[(tries as usize - 1).min(PAUSES.len() - 1)]);
        tracing::warn!(download = id, tries, given_up = over, "preparing a download failed: {error}");
        conn.execute(
            "UPDATE offline_download
                SET state = ?1, attempts = ?2, retry_at = ?3, error = ?4, updated_at = ?5
              WHERE id = ?6 OR (state = 'preparing' AND prepared_key =
                                (SELECT prepared_key FROM offline_download WHERE id = ?6))",
            params![if over { "failed" } else { "preparing" }, tries, retry_at, reason(error), now, id],
        )
        .map_err(DbError::from)?;
        Ok(Some(over))
    }

    /// Forget the failed tries of a download, so that it is looked at anew.
    pub fn reset_download(&self, id: i64) -> Result<()> {
        self.inner
            .db
            .write()
            .execute(
                "UPDATE offline_download
                    SET state = 'waiting_for_server', prepared_key = NULL, version_id = NULL, version_name = NULL,
                        size_bytes = NULL, error = NULL,
                        attempts = 0, retry_at = NULL, updated_at = ?1
                  WHERE id = ?2",
                params![facts::now(), id],
            )
            .map_err(DbError::from)?;
        Ok(())
    }

    /// Prepare the downloads whose turn it is, one after another: this one, or all that wait.
    /// `allowed` says whether a person may have an item now: without that it waits. `changed` is told
    /// each download and its new state at once.
    pub async fn prepare_downloads(
        &self,
        only: Option<i64>,
        allowed: impl Fn(i64, i64) -> bool + Send + Sync,
        changed: impl Fn(i64, &str) + Send + Sync,
    ) -> Result<Prepared> {
        type Row = (i64, Option<i64>, String, String, i64);
        let mut out = Prepared::default();
        let ids: Vec<i64> = {
            let conn = self.inner.db.read()?;
            let mut stmt = conn
                .prepare(
                    "SELECT id FROM offline_download
                      WHERE state = 'preparing' AND coalesce(retry_at, 0) <= ?1 AND (?2 IS NULL OR id = ?2)
                      ORDER BY id",
                )
                .map_err(DbError::from)?;
            let rows = stmt.query_map(params![facts::now(), only], |r| r.get(0)).map_err(DbError::from)?;
            rows.collect::<std::result::Result<_, _>>().map_err(DbError::from)?
        };
        for id in ids {
            // Read anew each time: the one before may have taken hours.
            let row: Option<Row> = self
                .inner
                .db
                .read()?
                .query_row(
                    "SELECT item_id, coalesce(-version_id, media_file_id), quality, profile_json, user_id FROM offline_download
                      WHERE id = ?1 AND state = 'preparing' AND coalesce(retry_at, 0) <= ?2",
                    params![id, facts::now()],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()
                .map_err(DbError::from)?;
            let Some((item_id, media_file_id, quality, profile, user_id)) = row else { continue };
            if !allowed(user_id, item_id) {
                continue;
            }
            let profile: Profile = serde_json::from_str(&profile).unwrap_or_default();
            // If the originally selected media_file was soft-deleted by an upgrade or rule replacement,
            // fall back to picking the item's newest active file instead of failing against the dead ID.
            let active_file = media_file_id.filter(|&f| self.locate(f).is_some_and(|(_, i)| i == item_id));
            match self.prepare_offline(item_id, active_file, &quality, &profile).await {
                Ok(file) => {
                    // Not when somebody asked for another quality meanwhile, or took it off the list.
                    self.inner
                        .db
                        .write()
                        .execute(
                            "UPDATE offline_download
                                SET state = 'ready', media_file_id = ?1, version_id = ?9,
                                    version_name = (SELECT name FROM media_version WHERE id = ?9), prepared_key = ?2, size_bytes = ?3, method = ?4,
                                    container = ?5, error = NULL, attempts = 0, retry_at = NULL, ready_at = ?6, updated_at = ?6
                              WHERE state = 'preparing' AND ((id = ?7 AND quality = ?8) OR prepared_key = ?2)",
                            params![
                                self.original_of(file.media_file_id),
                                file.prepared_key,
                                file.size_bytes,
                                file.method,
                                file.container,
                                facts::now(),
                                id,
                                quality,
                                (file.media_file_id < 0).then_some(-file.media_file_id)
                            ],
                        )
                        .map_err(DbError::from)?;
                    changed(id, "ready");
                    out.ready.push(id);
                }
                // Not a failure: it waits until others are fetched or removed.
                Err(Error::NoRoom) => {}
                // The server stops, which is no failure either: it goes on after the start.
                Err(Error::Stopped) => return Ok(out),
                Err(e) => {
                    let Some(over) = self.download_failed(id, Some(&quality), &e)? else { continue };
                    changed(id, if over { "failed" } else { "preparing" });
                    out.failed.push((id, e.to_string(), over));
                }
            }
        }
        Ok(out)
    }
}
