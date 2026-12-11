//! Watching in AlphaReign: what is in each file, how a device plays it, and the streams.
//! See docs/streaming/ for the design and the contract the clients follow.

pub mod caps;
pub mod facts;
pub mod fmp4;
pub mod keyframes;
pub mod plan;
pub mod session;
pub mod tools;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use ar_db::rusqlite::{OptionalExtension, params};
use ar_db::{Db, Settings};
use serde::Serialize;

use crate::caps::Capabilities;
use crate::facts::MediaFacts;
use crate::plan::{AudioEntry, Decision, Grid, Method, Profile};
use crate::session::{Rendition, RenditionKind, Session};

/// The job that reads the facts and keyframes of files.
pub const JOB_READ_FACTS: &str = "read_media_facts";

/// The version of the contract in docs/streaming/api.md.
pub const CONTRACT: u32 = 1;

/// Segments are at least this long, except the last.
const MIN_SEGMENT: f64 = 3.0;

/// A session with no request and no report for this long is ended.
const IDLE: Duration = Duration::from_secs(90);

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Db(#[from] ar_db::DbError),
    #[error("{0}")]
    Tool(String),
    #[error("the file cannot be read: {0}")]
    Unreadable(String),
    #[error("ffmpeg: {0}")]
    Ffmpeg(String),
    #[error("{0}")]
    Io(String),
    #[error("not found")]
    NotFound,
    #[error("the stream was not ready in time")]
    Timeout,
    #[error("{0}")]
    NotPlayable(&'static str),
    #[error("watching in AlphaReign is switched off")]
    Disabled,
}

pub type Result<T> = std::result::Result<T, Error>;

/// Finds where a media file is on disk: (path, item id). Given by the server, which knows the
/// library folders.
pub type Resolver = Arc<dyn Fn(i64) -> Option<(PathBuf, i64)> + Send + Sync>;

#[derive(Clone)]
pub struct Streaming {
    inner: Arc<Inner>,
}

struct Inner {
    db: Db,
    settings: Settings,
    data_dir: PathBuf,
    resolve: Resolver,
    sessions: Mutex<HashMap<String, Arc<Session>>>,
    caps: RwLock<Option<Capabilities>>,
}

/// What a client asks for to start watching.
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StartRequest {
    pub item_id: i64,
    pub media_file_id: Option<i64>,
    pub audio_track: Option<u32>,
    pub subtitle_track: Option<u32>,
    pub start: Option<f64>,
    pub profile: Profile,
}

/// The answer to a start: contract draft 1.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Started {
    pub contract: u32,
    pub session_id: String,
    #[serde(flatten)]
    pub decision: Decision,
    pub duration: f64,
    pub start: f64,
    pub urls: Urls,
    pub tracks: Tracks,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Urls {
    pub hls: Option<String>,
    pub file: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tracks {
    pub audio: Vec<Track>,
    pub subtitles: Vec<Track>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    pub index: u32,
    pub language: Option<String>,
    pub title: Option<String>,
    pub codec: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channels: Option<u32>,
    pub default: bool,
    pub forced: bool,
}

/// One session as listed in Now playing.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    pub session_id: String,
    pub user_id: i64,
    pub item_id: i64,
    pub media_file_id: i64,
    pub method: Method,
    pub reasons: Vec<&'static str>,
    pub position: f64,
    pub duration: f64,
    pub seconds: u64,
    pub counters: session::Counters,
}

/// A resume point.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Position {
    pub item_id: i64,
    pub position: f64,
    pub duration: Option<f64>,
    pub updated_at: i64,
}

impl Streaming {
    pub fn new(db: Db, settings: Settings, data_dir: PathBuf, resolve: Resolver) -> Self {
        Self {
            inner: Arc::new(Inner {
                db,
                settings,
                data_dir,
                resolve,
                sessions: Mutex::new(HashMap::new()),
                caps: RwLock::new(None),
            }),
        }
    }

    pub fn ffmpeg(&self) -> PathBuf {
        tools::ffmpeg(&self.inner.settings)
    }

    pub fn ffprobe(&self) -> PathBuf {
        tools::ffprobe(&self.inner.settings)
    }

    /// Test ffmpeg and the hardware; kept until the next test.
    pub async fn detect_capabilities(&self) -> Capabilities {
        let wanted = self.inner.settings.get_text("streaming.hardware");
        let caps = caps::detect(&self.ffmpeg(), &self.ffprobe(), wanted.trim()).await;
        if let Some(version) = &caps.ffmpeg {
            let working: Vec<&str> = caps.encoders.iter().filter(|e| e.works).map(|e| e.encoder.as_str()).collect();
            tracing::info!(ffmpeg = %version, hardware = caps.hardware.as_deref().unwrap_or("none"), encoders = %working.join(", "), "streaming: ffmpeg tested");
        } else {
            tracing::warn!(path = %self.ffmpeg().display(), "streaming: ffmpeg cannot be run");
        }
        *self.inner.caps.write().unwrap_or_else(|p| p.into_inner()) = Some(caps.clone());
        caps
    }

    pub fn capabilities(&self) -> Option<Capabilities> {
        self.inner.caps.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// The folder for stream pieces.
    pub fn cache_dir(&self) -> PathBuf {
        let set = self.inner.settings.get_text("streaming.cache_dir");
        if set.trim().is_empty() { self.inner.data_dir.join("cache").join("stream") } else { PathBuf::from(set.trim()) }
    }

    /// Remove pieces left by an earlier run of the program.
    pub fn clear_cache(&self) {
        let dir = self.cache_dir();
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }

    /// Media files with no facts, or facts about an older version of the file: up to `limit`.
    pub fn files_to_read(&self, limit: i64) -> Result<Vec<i64>> {
        let conn = self.inner.db.read()?;
        let mut stmt = conn
            .prepare(
                "SELECT mf.id FROM media_file mf JOIN item i ON i.id = mf.item_id
                  LEFT JOIN media_facts f ON f.media_file_id = mf.id
                 WHERE mf.deleted_at IS NULL AND i.kind IN ('movie', 'episode')
                   AND (f.media_file_id IS NULL OR f.size_bytes != mf.size_bytes)
                 ORDER BY mf.id DESC LIMIT ?1",
            )
            .map_err(ar_db::DbError::from)?;
        let ids = stmt
            .query_map([limit], |r| r.get(0))
            .map_err(ar_db::DbError::from)?
            .collect::<std::result::Result<Vec<i64>, _>>()
            .map_err(ar_db::DbError::from)?;
        Ok(ids)
    }

    /// Read and store one file's facts and keyframes. `scan_packets` allows reading the whole
    /// file when it has no index of its own.
    pub async fn read_facts(&self, media_file_id: i64, scan_packets: bool) -> Result<facts::Stored> {
        let (path, _) = (self.inner.resolve)(media_file_id).ok_or(Error::NotFound)?;
        facts::read_and_store(&self.inner.db, &self.ffprobe(), media_file_id, &path, scan_packets).await
    }

    /// Stored facts, read now when missing or out of date.
    async fn facts_for(&self, media_file_id: i64, path: &std::path::Path) -> Result<(MediaFacts, Vec<f64>)> {
        let stamp = facts::file_stamp(path).map_err(|e| Error::Unreadable(e.to_string()))?;
        let stored = match facts::load(&self.inner.db, media_file_id)? {
            Some(s) if (s.size_bytes, s.modified_at) == stamp && s.facts.is_some() => s,
            _ => self.read_facts(media_file_id, false).await?,
        };
        let facts = stored.facts.ok_or_else(|| Error::Unreadable(stored.error.unwrap_or_else(|| "unknown".into())))?;
        Ok((facts, stored.keyframes))
    }

    /// The media file to play for an item: the one asked for, else the newest.
    fn pick_file(&self, item_id: i64, asked: Option<i64>) -> Result<i64> {
        let conn = self.inner.db.read()?;
        let id: Option<i64> = conn
            .query_row(
                "SELECT id FROM media_file WHERE item_id = ?1 AND deleted_at IS NULL AND (?2 IS NULL OR id = ?2)
                 ORDER BY added_at DESC LIMIT 1",
                params![item_id, asked],
                |r| r.get(0),
            )
            .optional()
            .map_err(ar_db::DbError::from)?;
        id.ok_or(Error::NotFound)
    }

    /// Start watching. The decision, the playlists' addresses and the tracks.
    pub async fn start(&self, user_id: i64, request: StartRequest) -> Result<Started> {
        if !self.inner.settings.get_bool("streaming.enabled") {
            return Err(Error::Disabled);
        }
        let media_file_id = self.pick_file(request.item_id, request.media_file_id)?;
        let (path, item_id) = (self.inner.resolve)(media_file_id).ok_or(Error::NotFound)?;
        if item_id != request.item_id {
            return Err(Error::NotFound);
        }
        let (facts, keyframes) = self.facts_for(media_file_id, &path).await?;
        let decision = plan::decide(&facts, &request.profile, request.audio_track);
        let start = match request.start {
            Some(s) => s,
            None => self.position(user_id, item_id)?.map(|p| p.position).unwrap_or(0.0),
        }
        .clamp(0.0, facts.duration.max(0.0));
        if decision.method == Method::Transcode {
            return Err(Error::NotPlayable("this device needs the video converted, which comes in a later version"));
        }
        if decision.method == Method::Remux && keyframes.is_empty() {
            return Err(Error::NotPlayable("the file's keyframes are not read yet; try again in a minute"));
        }
        let id = hex::encode(rand::random::<[u8; 12]>());
        let token = hex::encode(rand::random::<[u8; 16]>());
        let dir = self.cache_dir().join(&id);
        let end = facts.duration.max(keyframes.last().copied().unwrap_or(0.0));
        let grid = Grid::from_keyframes(&keyframes, end, MIN_SEGMENT);
        let ahead = ((self.inner.settings.get_int("streaming.read_ahead_seconds").max(20) as f64) / grid.average())
            .ceil() as usize;
        let video = decision
            .video
            .as_ref()
            .filter(|_| decision.method == Method::Remux)
            .map(|v| Arc::new(Rendition::new(RenditionKind::Video { index: v.index }, dir.join("v"))));
        // Every audio track can be switched to; the chosen one first.
        let mut audio = Vec::new();
        if decision.method == Method::Remux {
            let profile = &request.profile;
            for a in facts.audio() {
                let one = plan::decide(&facts, profile, Some(a.index));
                let convert = one.audio.as_ref().filter(|p| p.action == "convert").and_then(|p| p.channels);
                audio.push(Arc::new(Rendition::new(
                    RenditionKind::Audio { index: a.index, convert },
                    dir.join("a").join(a.index.to_string()),
                )));
            }
        }
        let tracks = Tracks {
            audio: facts
                .audio()
                .map(|a| Track {
                    index: a.index,
                    language: a.language.clone(),
                    title: a.title.clone(),
                    codec: a.codec.clone(),
                    channels: a.channels,
                    default: a.default,
                    forced: a.forced,
                })
                .collect(),
            subtitles: facts
                .subtitles()
                .map(|s| Track {
                    index: s.index,
                    language: s.language.clone(),
                    title: s.title.clone(),
                    codec: s.codec.clone(),
                    channels: None,
                    default: s.default,
                    forced: s.forced,
                })
                .collect(),
        };
        let urls = match decision.method {
            Method::Direct => Urls { hls: None, file: Some(format!("/stream/{token}/file")) },
            _ => Urls { hls: Some(format!("/stream/{token}/master.m3u8")), file: None },
        };
        let session = Arc::new(Session {
            id: id.clone(),
            token: token.clone(),
            user_id,
            item_id,
            media_file_id,
            path,
            ffmpeg: self.ffmpeg(),
            decision: decision.clone(),
            grid,
            start,
            duration: facts.duration,
            dir,
            video,
            audio,
            ahead: ahead.max(3),
            created: Instant::now(),
            last_seen: Mutex::new(Instant::now()),
            position: Mutex::new(start),
            watched_marked: Mutex::new(false),
            ended: Default::default(),
        });
        self.store_master(&session, &facts, &request.audio_track);
        self.inner.sessions.lock().unwrap_or_else(|p| p.into_inner()).insert(token, session);
        Ok(Started { contract: CONTRACT, session_id: id, decision, duration: facts.duration, start, urls, tracks })
    }

    fn store_master(&self, session: &Session, facts: &MediaFacts, chosen: &Option<u32>) {
        let Some(video) = facts.video() else { return };
        let chosen = chosen.or_else(|| session.decision.audio.as_ref().map(|a| a.index));
        let entries: Vec<AudioEntry> = session
            .audio
            .iter()
            .filter_map(|r| {
                let RenditionKind::Audio { index, convert } = r.kind else { return None };
                let stream = facts.audio().find(|a| a.index == index)?;
                let codec = if convert.is_some() { "aac".to_string() } else { stream.codec.clone() };
                let codecs = plan::codecs_name(&facts::Stream { codec, ..Default::default() })
                    .unwrap_or_else(|| "mp4a.40.2".into());
                let name = stream
                    .title
                    .clone()
                    .or_else(|| stream.language.clone())
                    .unwrap_or_else(|| format!("Track {index}"));
                Some(AudioEntry {
                    index,
                    name,
                    language: stream.language.as_deref(),
                    default: Some(index) == chosen,
                    codecs,
                    channels: convert.or(stream.channels).unwrap_or(2),
                })
            })
            .collect();
        let bandwidth = facts.bit_rate.unwrap_or(8_000_000).max(500_000);
        let master = plan::master_playlist(video, bandwidth, &entries);
        let _ = std::fs::create_dir_all(&session.dir);
        let _ = std::fs::write(session.dir.join("master.m3u8"), master);
    }

    /// The session a media token belongs to; marks it as in use.
    pub fn by_token(&self, token: &str) -> Option<Arc<Session>> {
        let session = self.inner.sessions.lock().unwrap_or_else(|p| p.into_inner()).get(token).cloned()?;
        session.touch();
        Some(session)
    }

    pub fn by_id(&self, id: &str) -> Option<Arc<Session>> {
        self.inner.sessions.lock().unwrap_or_else(|p| p.into_inner()).values().find(|s| s.id == id).cloned()
    }

    pub fn end(&self, id: &str) -> bool {
        let mut sessions = self.inner.sessions.lock().unwrap_or_else(|p| p.into_inner());
        let Some(token) = sessions.values().find(|s| s.id == id).map(|s| s.token.clone()) else { return false };
        if let Some(session) = sessions.remove(&token) {
            session.end();
        }
        true
    }

    /// End sessions nobody has used for a while. Called every few seconds.
    pub fn end_idle(&self) -> usize {
        let idle: Vec<String> = self
            .inner
            .sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .values()
            .filter(|s| s.idle_for() > IDLE)
            .map(|s| s.id.clone())
            .collect();
        idle.iter().filter(|id| self.end(id)).count()
    }

    pub fn sessions(&self) -> Vec<SessionInfo> {
        let sessions = self.inner.sessions.lock().unwrap_or_else(|p| p.into_inner());
        sessions
            .values()
            .map(|s| SessionInfo {
                session_id: s.id.clone(),
                user_id: s.user_id,
                item_id: s.item_id,
                media_file_id: s.media_file_id,
                method: s.decision.method,
                reasons: s.decision.reasons.clone(),
                position: *s.position.lock().unwrap_or_else(|p| p.into_inner()),
                duration: s.duration,
                seconds: s.created.elapsed().as_secs(),
                counters: s.counters(),
            })
            .collect()
    }

    /// A progress report: keeps the session alive and stores the resume point. Returns true the
    /// first time the position passes the "watched" mark.
    pub fn progress(&self, session: &Session, position: f64) -> Result<bool> {
        session.touch();
        *session.position.lock().unwrap_or_else(|p| p.into_inner()) = position;
        self.save_position(session.user_id, session.item_id, position, Some(session.duration))?;
        let percent = self.inner.settings.get_int("streaming.watched_percent").clamp(50, 100) as f64 / 100.0;
        if session.duration > 0.0 && position >= session.duration * percent {
            let mut marked = session.watched_marked.lock().unwrap_or_else(|p| p.into_inner());
            if !*marked {
                *marked = true;
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn save_position(&self, user_id: i64, item_id: i64, position: f64, duration: Option<f64>) -> Result<()> {
        self.inner
            .db
            .write()
            .execute(
                "INSERT INTO play_position (user_id, item_id, position, duration, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(user_id, item_id) DO UPDATE SET position = excluded.position, duration = excluded.duration,
                   updated_at = excluded.updated_at",
                params![user_id, item_id, position.max(0.0), duration, facts::now()],
            )
            .map_err(ar_db::DbError::from)?;
        Ok(())
    }

    /// Where a person stopped in an item. None when not started or finished.
    pub fn position(&self, user_id: i64, item_id: i64) -> Result<Option<Position>> {
        let conn = self.inner.db.read()?;
        let row = conn
            .query_row(
                "SELECT item_id, position, duration, updated_at FROM play_position WHERE user_id = ?1 AND item_id = ?2",
                [user_id, item_id],
                |r| {
                    Ok(Position { item_id: r.get(0)?, position: r.get(1)?, duration: r.get(2)?, updated_at: r.get(3)? })
                },
            )
            .optional()
            .map_err(ar_db::DbError::from)?;
        let percent = self.inner.settings.get_int("streaming.watched_percent").clamp(50, 100) as f64 / 100.0;
        Ok(row.filter(|p| p.position >= 1.0 && p.duration.is_none_or(|d| d <= 0.0 || p.position < d * percent)))
    }

    /// Items a person is in the middle of, most recent first.
    pub fn in_progress(&self, user_id: i64, limit: i64) -> Result<Vec<Position>> {
        let percent = self.inner.settings.get_int("streaming.watched_percent").clamp(50, 100) as f64 / 100.0;
        let conn = self.inner.db.read()?;
        let mut stmt = conn
            .prepare(
                "SELECT item_id, position, duration, updated_at FROM play_position
                  WHERE user_id = ?1 AND position >= 1 AND (duration IS NULL OR duration <= 0 OR position < duration * ?2)
                  ORDER BY updated_at DESC LIMIT ?3",
            )
            .map_err(ar_db::DbError::from)?;
        let rows = stmt
            .query_map(params![user_id, percent, limit], |r| {
                Ok(Position { item_id: r.get(0)?, position: r.get(1)?, duration: r.get(2)?, updated_at: r.get(3)? })
            })
            .map_err(ar_db::DbError::from)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(ar_db::DbError::from)?;
        Ok(rows)
    }
}
