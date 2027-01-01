//! What a person did with an item at a media server, and what of it is new here. The preview and the import ask the
//! same function, so that the preview shows what will happen.

use ar_db::rusqlite::{Connection, OptionalExtension, params};
use ar_db::{Db, DbResult};
use ar_lifecycle::{Lifecycle, LifecycleResult};
use serde::{Deserialize, Serialize};

use crate::titles::Episode;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Resume {
    /// Seconds from the start.
    pub position: f64,
    pub duration: Option<f64>,
    pub at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Mark {
    pub episode: Episode,
    /// When it was watched to the end, if it was.
    pub played_at: Option<i64>,
    /// Whether the server gave that day. Without one it is the day the item was added there.
    pub dated: bool,
    pub plays: i64,
    pub resume: Option<Resume>,
}

impl Mark {
    /// The same item at a second server, or twice at one: the newest viewing and the newest point, and the higher
    /// number, since many people copied their marks from one server to the other.
    pub fn join(&mut self, other: Mark) {
        match (self.played_at, other.played_at) {
            (Some(_), Some(theirs)) if other.dated == self.dated => self.played_at = self.played_at.max(Some(theirs)),
            (_, Some(theirs)) if other.dated || self.played_at.is_none() => {
                self.played_at = Some(theirs);
                self.dated = other.dated;
            }
            _ => {}
        }
        self.plays = self.plays.max(other.plays);
        if other.resume.is_some_and(|theirs| self.resume.is_none_or(|mine| theirs.at > mine.at)) {
            self.resume = other.resume;
        }
        self.settle();
    }

    /// A point to go on from that is older than the last viewing says nothing any more.
    pub fn settle(&mut self) {
        if self.dated && self.resume.is_some_and(|resume| self.played_at.is_some_and(|played| resume.at < played)) {
            self.resume = None;
        }
    }
}

/// What of a mark is new here.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Change {
    pub watched: Option<i64>,
    pub resume: Option<Resume>,
    /// What the server said last, as it is to be kept: plays, last viewing, last point to go on from.
    pub said: Option<(i64, i64, i64)>,
}

impl Change {
    pub fn is_something(&self) -> bool {
        self.watched.is_some() || self.resume.is_some() || self.said.is_some()
    }
}

pub fn change(conn: &Connection, user_id: i64, item_id: i64, mark: &Mark) -> DbResult<Change> {
    let key = params![user_id, item_id];
    let here: Option<(i64, bool)> = conn
        .query_row(
            "SELECT played_at, history_at IS NOT NULL FROM watch_state WHERE user_id = ?1 AND item_id = ?2",
            key,
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let position: Option<i64> = conn
        .query_row("SELECT updated_at FROM play_position WHERE user_id = ?1 AND item_id = ?2", key, |r| r.get(0))
        .optional()?;
    let said: Option<(i64, i64, i64)> = conn
        .query_row(
            "SELECT plays, played_at, resume_at FROM play_elsewhere WHERE user_id = ?1 AND item_id = ?2",
            key,
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let (plays, said_played, said_resume) = said.unwrap_or_default();

    let mut change = Change::default();
    // Only what the server did not say before: a mark that was taken off here stays off.
    let fresh = mark.played_at.filter(|at| if mark.dated { *at > said_played } else { said_played == 0 });
    change.watched = fresh.filter(|at| match here {
        None => true,
        Some((mine, history)) => history && mark.dated && *at > mine,
    });
    change.resume = mark.resume.filter(|resume| {
        resume.at > said_resume
            && position.is_none_or(|mine| resume.at > mine)
            && here.is_none_or(|(mine, _)| resume.at > mine)
    });
    let now_said = (
        plays.max(mark.plays),
        said_played.max(fresh.unwrap_or(0)),
        said_resume.max(mark.resume.map_or(0, |resume| resume.at)),
    );
    change.said = (now_said != (plays, said_played, said_resume)).then_some(now_said);
    Ok(change)
}

/// Write a mark as history: it starts nothing.
pub fn write(db: &Db, lifecycle: &Lifecycle, user_id: i64, item_id: i64, mark: &Mark) -> LifecycleResult<Change> {
    let change = change(&*db.read()?, user_id, item_id, mark)?;
    if let Some(at) = change.watched {
        lifecycle.record_history(user_id, item_id, at)?;
    }
    if let Some(resume) = change.resume {
        db.write().execute(
            "INSERT INTO play_position (user_id, item_id, position, duration, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(user_id, item_id) DO UPDATE SET position = excluded.position, duration = excluded.duration,
               updated_at = excluded.updated_at WHERE excluded.updated_at > play_position.updated_at",
            params![user_id, item_id, resume.position, resume.duration, resume.at],
        )?;
    }
    if let Some((plays, played_at, resume_at)) = change.said {
        db.write().execute(
            "INSERT INTO play_elsewhere (user_id, item_id, plays, played_at, resume_at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(user_id, item_id) DO UPDATE SET plays = excluded.plays, played_at = excluded.played_at,
               resume_at = excluded.resume_at",
            params![user_id, item_id, plays, played_at, resume_at],
        )?;
    }
    Ok(change)
}
