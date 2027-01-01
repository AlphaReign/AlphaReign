//! The record of what was watched: who, what, when, for how long, on which device, and how it was
//! played. One row for one sitting (table `play`). And the same in the log, one line each for the start,
//! the stop and a failure, always with the same names, so that a search finds them.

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
    /// The app's own version, or the browser's.
    pub app_version: String,
    /// From outside the home.
    pub remote: bool,
}

/// "1:02:05" or "4:10".
fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    let (h, m, s) = (s / 3600, s % 3600 / 60, s % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

/// How far the record of one session is.
#[derive(Debug)]
pub struct Record {
    row: Option<i64>,
    last: Instant,
    paused: bool,
    /// How long it has played.
    played: Duration,
    /// How often the player said it stood still, and how long it had played when it said so last.
    stalls: u32,
    stalled_at: Duration,
}

impl Record {
    pub fn played(&self) -> Duration {
        self.played
    }

    /// How long it has played since it last stood still.
    pub fn well(&self) -> Duration {
        self.played.saturating_sub(self.stalled_at)
    }

    /// The player's count of its stalls in this session.
    pub fn note_stalls(&mut self, stalls: u32) {
        if stalls > self.stalls {
            (self.stalls, self.stalled_at) = (stalls, self.played);
        }
    }

    /// For tests: as if it had played so long.
    #[doc(hidden)]
    pub fn add_played(&mut self, more: Duration) {
        self.played += more;
    }
}

impl Default for Record {
    fn default() -> Self {
        Self {
            row: None,
            last: Instant::now(),
            paused: false,
            played: Duration::ZERO,
            stalls: 0,
            stalled_at: Duration::ZERO,
        }
    }
}

/// A new stream of the same item on the same device within this time goes on in the same row.
const SAME_SITTING: i64 = 30 * 60;
/// The most one report counts for: reports come every ten seconds, and a computer that slept did
/// not play.
const LONGEST_STEP: Duration = Duration::from_secs(60);

/// Why a stream stopped, for the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// The player said so.
    Ended,
    /// Nothing was heard from the player for a while.
    Silent,
    /// It did not play, and the server tries another way.
    Failed,
    /// It goes on with a larger picture.
    Larger,
    Shutdown,
}

impl Stop {
    fn word(self) -> &'static str {
        match self {
            Stop::Ended => "ended",
            Stop::Silent => "nothing heard from the player",
            Stop::Failed => "failed",
            Stop::Larger => "goes on with a larger picture",
            Stop::Shutdown => "server stops",
        }
    }
}

impl Streaming {
    /// The names of a person and of what they watch, for the log.
    pub fn names(&self, user_id: i64, item_id: i64) -> (String, String) {
        let Ok(conn) = self.db().read() else { return (format!("user {user_id}"), format!("item {item_id}")) };
        let user = conn
            .query_row("SELECT coalesce(display_name, username) FROM user WHERE id = ?1", [user_id], |r| r.get(0))
            .unwrap_or_else(|_| format!("user {user_id}"));
        let title = conn
            .query_row(
                "SELECT t.name || CASE WHEN i.kind = 'episode'
                          THEN printf(' S%02dE%02d', i.season_number, i.episode_number) ELSE '' END
                   FROM item i JOIN title t ON t.id = i.title_id WHERE i.id = ?1",
                [item_id],
                |r| r.get(0),
            )
            .unwrap_or_else(|_| format!("item {item_id}"));
        (user, title)
    }

    pub(crate) fn log_start(&self, s: &Session) {
        let (user, title) = self.names(s.user_id, s.item_id);
        let video = s.decision.video.as_ref();
        tracing::info!(
            user,
            title,
            device = s.viewer.device,
            away = s.viewer.remote,
            played = s.decision.method.words(),
            reasons = s.decision.reasons.join(","),
            video = video.map_or("", |v| v.codec.as_str()),
            height = video.and_then(|v| v.height),
            hardware = s.hardware(),
            from = clock(s.start),
            session = s.id,
            "play started"
        );
    }

    pub(crate) fn log_stop(&self, s: &Session, why: Stop) {
        let (user, title) = self.names(s.user_id, s.item_id);
        let at = *s.position.lock().unwrap_or_else(|p| p.into_inner());
        tracing::info!(
            user,
            title,
            device = s.viewer.device,
            at = clock(at),
            of = clock(s.duration),
            open_for = clock(s.created.elapsed().as_secs_f64()),
            why = why.word(),
            session = s.id,
            "play stopped"
        );
    }

    /// One line when something did not play. `error` can come from a device: it is made short and
    /// loses its control characters.
    pub fn log_failure(&self, user: i64, item: i64, device: &str, app: &str, session: Option<&str>, error: &str) {
        let (user, title) = self.names(user, item);
        let error: String = error.chars().map(|c| if c.is_control() { ' ' } else { c }).take(700).collect();
        tracing::warn!(user, title, device, app, error, session, "play failed");
    }

    /// Note a report in the record. The seconds since the last one count when it was playing. Returns how
    /// long this session has played.
    pub(crate) fn record_play(
        &self,
        session: &Session,
        position: f64,
        paused: bool,
        finished: bool,
    ) -> Result<Duration> {
        let mut record = session.record.lock().unwrap_or_else(|p| p.into_inner());
        let mut step = if record.paused { Duration::ZERO } else { record.last.elapsed().min(LONGEST_STEP) };
        if record.row.is_none() {
            // The time to the first picture is not watching.
            let moved = (position - session.start).max(0.0);
            step = step.min(Duration::from_secs_f64(moved.min(60.0)));
            if paused && step.is_zero() {
                return Ok(record.played);
            }
        }
        record.played += step;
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
        Ok(record.played)
    }
}
