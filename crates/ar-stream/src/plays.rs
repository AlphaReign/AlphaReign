//! The record of what was watched: who, what, when, for how long, on which device, and how it was
//! played. One row for one sitting (table `play`). Nothing shows it yet.

use std::time::{Duration, Instant};

use ar_db::rusqlite::{OptionalExtension, params};

use crate::plan::Method;
use crate::session::Session;
use crate::{Result, Streaming, facts};

/// Who watches, as the server knows it; never taken from what a client sends.
#[derive(Debug, Clone, Default)]
pub struct Viewer {
    pub device_id: Option<i64>,
    /// The device's name, or the browser and the system.
    pub device: String,
    /// From outside the home.
    pub remote: bool,
}

/// How far the record of one session is.
#[derive(Debug)]
pub struct Record {
    row: Option<i64>,
    last: Instant,
    paused: bool,
}

impl Default for Record {
    fn default() -> Self {
        Self { row: None, last: Instant::now(), paused: false }
    }
}

/// A new stream of the same item on the same device within this time goes on in the same row.
const SAME_SITTING: i64 = 30 * 60;
/// The most one report counts for: reports come every ten seconds, and a computer that slept did
/// not play.
const LONGEST_STEP: Duration = Duration::from_secs(60);

impl Streaming {
    /// Note a report in the record. The seconds since the last one count when it was playing.
    pub(crate) fn record_play(&self, session: &Session, position: f64, paused: bool, finished: bool) -> Result<()> {
        let mut record = session.record.lock().unwrap_or_else(|p| p.into_inner());
        let mut step = if record.paused { Duration::ZERO } else { record.last.elapsed().min(LONGEST_STEP) };
        if record.row.is_none() {
            // The time to the first picture is not watching.
            let moved = (position - session.start).max(0.0);
            step = step.min(Duration::from_secs_f64(moved.min(60.0)));
            if paused && step.is_zero() {
                return Ok(());
            }
        }
        (record.last, record.paused) = (Instant::now(), paused);
        let now = facts::now();
        let conn = self.db().write();
        let row = match record.row {
            Some(id) => id,
            None => {
                let v = &session.viewer;
                let before: Option<i64> = conn
                    .query_row(
                        "SELECT id FROM play WHERE user_id = ?1 AND item_id = ?2 AND device = ?3
                            AND device_id IS ?4 AND ended_at > ?5 ORDER BY id DESC LIMIT 1",
                        params![session.user_id, session.item_id, v.device, v.device_id, now - SAME_SITTING],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(ar_db::DbError::from)?;
                let id = match before {
                    Some(id) => id,
                    None => {
                        conn.execute(
                            "INSERT INTO play (user_id, item_id, title_id, title_name, item_name, started_at, ended_at,
                                               from_position, to_position, duration, device_id, device, remote, method)
                             SELECT ?1, i.id, t.id, t.name,
                                    CASE WHEN i.kind = 'episode' THEN
                                      printf('S%02dE%02d', i.season_number, i.episode_number) || coalesce(' ' || i.name, '') END,
                                    ?3 - ?4, ?3, ?5, ?5, ?6, ?7, ?8, ?9, ''
                               FROM item i JOIN title t ON t.id = i.title_id WHERE i.id = ?2",
                            params![
                                session.user_id,
                                session.item_id,
                                now,
                                step.as_secs() as i64,
                                session.start,
                                session.duration,
                                v.device_id,
                                v.device,
                                v.remote
                            ],
                        )
                        .map_err(ar_db::DbError::from)?;
                        conn.last_insert_rowid()
                    }
                };
                record.row = Some(id);
                id
            }
        };
        let video = session.decision.video.as_ref();
        let method = match session.decision.method {
            Method::Direct => "direct",
            Method::Remux => "remux",
            Method::Transcode => "transcode",
        };
        conn.execute(
            "UPDATE play SET ended_at = ?2, seconds = seconds + ?3, to_position = ?4, finished = max(finished, ?5),
                    method = ?6, reasons = ?7, video_codec = ?8, height = ?9, hardware = ?10 WHERE id = ?1",
            params![
                row,
                now,
                step.as_secs_f64().round() as i64,
                position,
                finished,
                method,
                serde_json::to_string(&session.decision.reasons).unwrap_or_else(|_| "[]".into()),
                video.map(|v| v.codec.clone()),
                video.and_then(|v| v.height),
                session.hardware(),
            ],
        )
        .map_err(ar_db::DbError::from)?;
        Ok(())
    }
}
