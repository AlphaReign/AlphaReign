//! Parts a player can offer to skip: from the names of the chapters, from the same sound in several
//! episodes of a season, and from a service outside when an admin switched that on. The sound is looked
//! at by night, at the lowest priority, one episode at a time, and not while somebody watches.

use std::path::{Path, PathBuf};
use std::time::Duration;

use ar_db::DbError;
use ar_db::rusqlite::{self, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::alike::{self, PER_SECOND, Print, RATE};
use crate::facts::{Chapter, MediaFacts};
use crate::{Error, Result, Streaming, facts, labels, offline};

/// A part of the item a player can offer to skip.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Mark {
    /// intro, recap, credits or preview.
    pub kind: &'static str,
    pub start: f64,
    pub end: f64,
    /// Where skipping goes; null when nothing follows.
    pub to: Option<f64>,
    /// chapters, sound or service.
    pub source: &'static str,
}

/// What was found in one way, as it is stored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Found {
    pub kind: String,
    pub start: f64,
    pub end: f64,
}

pub const KINDS: [&str; 4] = ["recap", "intro", "credits", "preview"];

/// An opening, or music under credits, shorter than this is a jingle.
const LEAST: f64 = 15.0;
/// Longer than this it is no opening: the same scene is in both, or the same episode.
const LONGEST_INTRO: f64 = 200.0;
/// So much of the beginning and of the end of an episode is listened to, and never more than this part of it.
const HEAD: f64 = 600.0;
const TAIL: f64 = 360.0;
const PART: f64 = 0.4;
/// An episode is compared with so many others of its season, those next to it.
const OTHERS: usize = 4;
/// So many episodes' sounds of a season stay in the cache, for the next one that comes.
const KEPT: usize = 3;
/// After credits found by their music, less than this is the rest of them and no scene.
const REST: f64 = 20.0;
/// A service is asked again for what it did not know.
const ASK_AGAIN: i64 = 30 * 86_400;

/// All marks of a file, in order and not overlapping. For each kind the surest source that has it:
/// the chapters, then the sound, then the service.
pub(crate) fn marks(chapters: &[Chapter], duration: f64, sound: &[Found], service: &[Found]) -> Vec<Mark> {
    let named = labels::marks(chapters, duration);
    let mut out: Vec<Mark> =
        named.into_iter().map(|(kind, start, end)| Mark { kind, start, end, to: None, source: "chapters" }).collect();
    for (source, found) in [("sound", sound), ("service", service)] {
        let known: Vec<&str> = out.iter().map(|m| m.kind).collect();
        for f in found {
            let Some(kind) = KINDS.into_iter().find(|k| *k == f.kind) else { continue };
            let (mut start, mut end) = (f.start.max(0.0), f.end.min(duration));
            if known.contains(&kind) || !(start.is_finite() && end.is_finite()) {
                continue;
            }
            // Beside what a surer source says, never over it.
            for m in &out {
                if start < m.end && end > m.start {
                    if start < m.start { end = m.start } else { start = m.end }
                }
            }
            if end - start >= 5.0 {
                out.push(Mark { kind, start, end, to: None, source });
            }
        }
    }
    out.sort_by(|a, b| a.start.total_cmp(&b.start));
    for n in 1..out.len() {
        out[n].start = out[n].start.max(out[n - 1].end);
    }
    out.retain(|m| m.end - m.start > 1.0);
    let last = out.len();
    for n in 0..last {
        let touches = out.get(n + 1).is_some_and(|next| next.start - out[n].end < 1.0);
        let m = &mut out[n];
        let rest = if m.source == "chapters" { 3.0 } else { REST };
        let ends = matches!(m.kind, "credits" | "preview") && !touches && duration - m.end < rest;
        m.to = (!ends).then_some(m.end);
    }
    out
}

/// Whether a viewer who left here saw it to the end: in the credits or after them.
pub(crate) fn in_the_credits(marks: &[Mark], position: f64) -> bool {
    marks.iter().any(|m| m.kind == "credits" && position >= m.start - 1.0)
}

/// An episode to listen to.
#[derive(Debug, Clone)]
struct Episode {
    file: i64,
    number: i64,
    looked: bool,
}

/// What an episode sounds like at its beginning and at its end.
#[derive(Debug, Clone, Default, PartialEq)]
struct Ends {
    head: Print,
    tail: Print,
    /// Where the tail begins, in seconds.
    tail_from: f64,
}

impl Ends {
    fn write(&self, path: &Path) -> std::io::Result<()> {
        let mut bytes = Vec::with_capacity(16 + 4 * (self.head.len() + self.tail.len()));
        bytes.extend(self.tail_from.to_le_bytes());
        bytes.extend((self.head.len() as u32).to_le_bytes());
        self.head.iter().chain(&self.tail).for_each(|n| bytes.extend(n.to_le_bytes()));
        std::fs::write(path, bytes)
    }

    fn read(path: &Path) -> Option<Ends> {
        let bytes = std::fs::read(path).ok()?;
        let (from, rest) = bytes.split_first_chunk::<8>()?;
        let (head, rest) = rest.split_first_chunk::<4>()?;
        let numbers: Vec<u32> = rest.as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)).collect();
        let (head, tail) = numbers.split_at_checked(u32::from_le_bytes(*head) as usize)?;
        Some(Ends { head: head.to_vec(), tail: tail.to_vec(), tail_from: f64::from_le_bytes(*from) })
    }
}

/// The opening and the credits of an episode, from what others of its season have the same.
fn found_in(own: &Ends, others: &[Ends], duration: f64) -> Vec<Found> {
    let least = (LEAST * PER_SECOND) as usize;
    // One other is all there is at the beginning of a season.
    let needed = if others.len() > 2 { 2 } else { 1 };
    let stretch = |of: fn(&Ends) -> &Print, longest: f64| {
        let same = others.iter().filter_map(|other| alike::longest_same(of(own), of(other), least));
        let found: Vec<_> = same.filter(|s| s.len as f64 / PER_SECOND <= longest).map(|s| (s.a, s.len)).collect();
        alike::agreed(&found, needed).map(|(at, len)| (at as f64 / PER_SECOND, (at + len) as f64 / PER_SECOND))
    };
    let mut out = Vec::new();
    if let Some((start, end)) = stretch(|e| &e.head, LONGEST_INTRO) {
        // One that nearly begins the episode begins it.
        let start = if start < 2.0 { 0.0 } else { start };
        out.push(Found { kind: "intro".into(), start, end });
    }
    if let Some((start, end)) = stretch(|e| &e.tail, TAIL) {
        let (start, end) = (start + own.tail_from, (end + own.tail_from).min(duration));
        let is_intro = out.first().is_some_and(|i| start < i.end);
        if start > duration * 0.5 && !is_intro {
            out.push(Found { kind: "credits".into(), start, end });
        }
    }
    out
}

/// Whether this hour is one of the night, from the first one to the last one with it.
fn is_night(hour: i64, from: i64, to: i64) -> bool {
    if from <= to { (from..=to).contains(&hour) } else { hour >= from || hour <= to }
}

/// Something a service can be asked about.
#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    pub media_file_id: i64,
    /// TMDB's number of the film or the series.
    pub tmdb_id: i64,
    /// Season and episode.
    pub episode: Option<(i64, i64)>,
    pub duration: f64,
}

/// A file nobody asked about: its id, TMDB's number, season and episode, its facts, what its sound said.
type NotAsked = (i64, i64, Option<(i64, i64)>, String, Option<String>);

/// What a person wants for each kind of mark: `never`, `ask` or `always`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Skip {
    pub recap: String,
    pub intro: String,
    pub credits: String,
    pub preview: String,
}

/// What may be chosen for a kind.
pub const CHOICES: [&str; 3] = ["never", "ask", "always"];

impl Streaming {
    /// What this person chose for each kind of mark; `ask` where nothing was.
    pub fn skip_of(&self, user_id: i64) -> Skip {
        let read = || -> Option<serde_json::Value> {
            let conn = self.db().read().ok()?;
            let sql = "SELECT preferences FROM user WHERE id = ?1";
            let text: String = conn.query_row(sql, [user_id], |r| r.get(0)).ok()?;
            serde_json::from_str(&text).ok()
        };
        let saved = read().unwrap_or_default();
        let of = |kind: &str| {
            let chosen = saved["skip"][kind].as_str().filter(|c| CHOICES.contains(c));
            chosen.unwrap_or("ask").to_string()
        };
        Skip { recap: of("recap"), intro: of("intro"), credits: of("credits"), preview: of("preview") }
    }

    /// What was found beside the chapters of a file, or of the original of a version.
    fn found(&self, file: i64) -> (Vec<Found>, Vec<Found>) {
        let read = || -> Option<(Option<String>, Option<String>)> {
            let original = self.original_of(file)?;
            let conn = self.db().read().ok()?;
            let sql = "SELECT sound_marks, service_marks FROM media_facts WHERE media_file_id = ?1";
            conn.query_row(sql, [original], |r| Ok((r.get(0)?, r.get(1)?))).optional().ok()?
        };
        let list = |text: Option<String>| text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let (sound, service) = read().unwrap_or_default();
        // What came from outside is used only while that is switched on.
        let outside = self.inner.settings.get_bool("streaming.skip_service");
        (list(sound), list(service.filter(|_| outside)))
    }

    /// The chapters and the marks of a file, on the player's timeline.
    pub(crate) fn chapters_and_marks(&self, file: i64, facts: &MediaFacts) -> (Vec<Chapter>, Vec<Mark>) {
        let at = |t: f64| (t - facts.start_time).clamp(0.0, facts.duration.max(0.0));
        let chapters: Vec<Chapter> = facts
            .chapters
            .iter()
            .map(|c| Chapter { start: at(c.start), end: at(c.end), title: c.title.clone() })
            .filter(|c| c.end > c.start)
            .collect();
        let (sound, service) = self.found(file);
        let marks = marks(&chapters, facts.duration, &sound, &service);
        (chapters, marks)
    }

    // ----- by night --------------------------------------------------------------------------

    /// Whether listening may go on now.
    fn may_listen(&self) -> bool {
        let settings = &self.inner.settings;
        settings.get_bool("streaming.enabled")
            && settings.get_bool("streaming.skip_by_sound")
            && self.is_night_now()
            && self.watched_or_preparing().is_none()
    }

    /// Whether it is one of the hours for quiet work.
    pub(crate) fn is_night_now(&self) -> bool {
        let settings = &self.inner.settings;
        let (from, to) = (settings.get_int("streaming.night_from_hour"), settings.get_int("streaming.night_to_hour"));
        is_night(i64::from(chrono::Timelike::hour(&chrono::Local::now())), from, to)
    }

    /// Listen to one episode of a season that was not looked at, when it is night and nobody watches. True
    /// when something was done, so that the next can follow.
    pub async fn listen_to_next(&self) -> Result<bool> {
        if !self.is_night_now() {
            self.inner.skips_away.lock().unwrap_or_else(|p| p.into_inner()).clear();
            return Ok(false);
        }
        if self.is_stopping() || !self.may_listen() {
            return Ok(false);
        }
        self.listen_now().await
    }

    /// The same at any time of the day.
    #[doc(hidden)]
    pub async fn listen_now(&self) -> Result<bool> {
        let Some(season) = self.next_season()? else { return Ok(false) };
        let away = self.inner.skips_away.lock().unwrap_or_else(|p| p.into_inner()).clone();
        // Of a season the one with the lowest number first, so that the sounds of the last ones are used again.
        let Some(own) = season.iter().position(|e| !e.looked && !away.contains(&e.file)) else { return Ok(false) };
        let file = season[own].file;
        let Some((own_path, _)) = self.locate(file) else {
            self.inner.skips_away.lock().unwrap_or_else(|p| p.into_inner()).insert(file);
            return Ok(true);
        };
        if !own_path.is_file() {
            self.inner.skips_away.lock().unwrap_or_else(|p| p.into_inner()).insert(file);
            return Ok(true);
        }
        // Never compare two files of the exact same episode against each other.
        let mut others: Vec<usize> =
            (0..season.len()).filter(|n| *n != own && season[*n].number != season[own].number).collect();
        others.sort_by_key(|n| (season[*n].number.abs_diff(season[own].number), *n));
        others.truncate(OTHERS);
        let Some((ends, duration)) = self.ends_of(file).await? else {
            self.keep_sound_marks(file, &[])?;
            return Ok(true);
        };
        let mut compared = Vec::new();
        let mut offline_other = false;
        for n in others {
            let other_file = season[n].file;
            if !self.locate(other_file).is_some_and(|(p, _)| p.is_file()) {
                offline_other = true;
                continue;
            }
            compared.extend(self.ends_of(other_file).await?.map(|e| e.0));
        }
        if compared.is_empty() && offline_other {
            self.inner.skips_away.lock().unwrap_or_else(|p| p.into_inner()).insert(file);
            return Ok(true);
        }
        let found = tokio::task::spawn_blocking(move || found_in(&ends, &compared, duration))
            .await
            .map_err(|e| Error::Io(e.to_string()))?;
        tracing::debug!(file, ?found, "listened to an episode for its opening and its credits");
        self.keep_sound_marks(file, &found)?;
        if season.iter().filter(|e| !e.looked).count() <= 1 {
            let kept: Vec<i64> = season.iter().rev().take(KEPT).map(|e| e.file).collect();
            for e in season.iter().filter(|e| !kept.contains(&e.file)) {
                self.drop_sound(e.file);
            }
        }
        Ok(true)
    }

    /// The episodes of a season with a file nobody listened to, that of the newest file first; one alone has
    /// nothing to be compared with. By their number.
    fn next_season(&self) -> Result<Option<Vec<Episode>>> {
        let away = self.inner.skips_away.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let conn = self.db().read()?;
        let there = "media_file f JOIN item i ON i.id = f.item_id JOIN media_facts x ON x.media_file_id = f.id
                      WHERE f.deleted_at IS NULL AND i.kind = 'episode' AND i.season_number > 0 AND x.facts IS NOT NULL";
        let mut seasons = conn
            .prepare(&format!(
                "SELECT i.title_id, i.season_number FROM {there} GROUP BY i.title_id, i.season_number
                 HAVING count(DISTINCT i.id) > 1 AND sum(x.sound_marks IS NULL) > 0 ORDER BY max(f.added_at) DESC"
            ))
            .map_err(DbError::from)?;
        let candidates: Vec<(i64, i64)> = seasons
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(DbError::from)?
            .collect::<rusqlite::Result<_>>()
            .map_err(DbError::from)?;
        let mut list = conn
            .prepare(&format!(
                "SELECT f.id, coalesce(i.episode_number, 0), x.sound_marks IS NOT NULL FROM {there}
                    AND i.title_id = ?1 AND i.season_number = ?2 ORDER BY coalesce(i.episode_number, 0), f.id"
            ))
            .map_err(DbError::from)?;
        for (title, season) in candidates {
            let rows: Vec<Episode> = list
                .query_map([title, season], |r| Ok(Episode { file: r.get(0)?, number: r.get(1)?, looked: r.get(2)? }))
                .map_err(DbError::from)?
                .collect::<rusqlite::Result<_>>()
                .map_err(DbError::from)?;
            if rows.iter().any(|e| !e.looked && !away.contains(&e.file)) {
                return Ok(Some(rows));
            }
        }
        Ok(None)
    }

    fn keep_sound_marks(&self, file: i64, found: &[Found]) -> Result<()> {
        let sql = "UPDATE media_facts SET sound_marks = ?1 WHERE media_file_id = ?2";
        let text = serde_json::to_string(found).unwrap_or_else(|_| "[]".into());
        self.db().write().execute(sql, params![text, file]).map_err(DbError::from)?;
        Ok(())
    }

    fn sounds_dir(&self) -> PathBuf {
        self.cache_dir().join("sound")
    }

    fn drop_sound(&self, file: i64) {
        let Ok(entries) = std::fs::read_dir(self.sounds_dir()) else { return };
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().starts_with(&format!("{file}-")) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    /// The beginning and the end of a file as numbers, from the cache or listened to now, and how long the
    /// file is. None when it cannot be read or has no sound.
    async fn ends_of(&self, file: i64) -> Result<Option<(Ends, f64)>> {
        let Some((path, _)) = self.locate(file) else { return Ok(None) };
        let (facts, _, stamp) = match self.facts_for(file, &path).await {
            Ok(found) => found,
            Err(e) if self.passes("sound", file, &e) => return Err(e),
            Err(_) => return Ok(None),
        };
        let Some(sound) = facts.audio().find(|a| a.default).or_else(|| facts.audio().next()) else {
            return Ok(None);
        };
        let dir = self.sounds_dir();
        std::fs::create_dir_all(&dir).map_err(|e| Error::Io(e.to_string()))?;
        let kept = dir.join(format!("{file}-{}-{}", stamp.0, stamp.1));
        if let Some(ends) = Ends::read(&kept) {
            return Ok(Some((ends, facts.duration)));
        }
        self.drop_sound(file);
        let head = HEAD.min(facts.duration * PART);
        let tail = TAIL.min(facts.duration * PART);
        let tail_from = (facts.duration - tail).max(0.0);
        let mut prints = Vec::new();
        for (from, length) in [(0.0, head), (tail_from, tail)] {
            match self.print_from(&path, sound.index, from, length, &dir).await {
                Ok(print) => prints.push(print),
                Err(e) if self.passes("sound", file, &e) => return Err(e),
                Err(e) => {
                    tracing::info!(file, "the sound of an episode could not be read: {e}");
                    return Ok(None);
                }
            }
        }
        let (tail, head) = (prints.pop().unwrap_or_default(), prints.pop().unwrap_or_default());
        let ends = Ends { head, tail, tail_from };
        ends.write(&kept).map_err(|e| Error::Io(e.to_string()))?;
        Ok(Some((ends, facts.duration)))
    }

    /// A stretch of a file's sound as numbers. ffmpeg runs on one thread at the lowest priority, and stands
    /// still while somebody watches.
    async fn print_from(&self, path: &Path, track: u32, from: f64, length: f64, dir: &Path) -> Result<Print> {
        let raw = dir.join(format!("listening-{}-{}.pcm", std::process::id(), facts::now()));
        let mut args: Vec<String> =
            ["-hide_banner", "-loglevel", "error", "-nostdin", "-threads", "1"].map(String::from).to_vec();
        if from > 0.0 {
            args.extend(["-ss".into(), format!("{from:.3}")]);
        }
        args.extend(["-t".into(), format!("{length:.3}"), "-i".into(), path.to_string_lossy().into_owned()]);
        args.extend(["-map".into(), format!("0:{track}"), "-ac".into(), "1".into(), "-ar".into(), RATE.to_string()]);
        // A sound that begins after the picture keeps its place.
        args.extend(["-af", "aresample=async=1:first_pts=0", "-f", "s16le", "-y"].map(String::from));
        args.push(raw.to_string_lossy().into_owned());
        let mut left = Duration::from_secs(1800);
        let aside = || self.watched_or_preparing().is_some();
        let run =
            offline::run_ffmpeg(&self.ffmpeg(), &args, &mut left, &aside, &Default::default(), self.stop_flag()).await;
        let bytes = run.map(|_| std::fs::read(&raw));
        let _ = std::fs::remove_file(&raw);
        let bytes = bytes?.map_err(|e| Error::Io(e.to_string()))?;
        tokio::task::spawn_blocking(move || {
            let samples: Vec<i16> = bytes.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
            alike::print_of(&samples)
        })
        .await
        .map_err(|e| Error::Io(e.to_string()))
    }

    // ----- a service outside -------------------------------------------------------------------

    /// What a service is asked next: a film or an episode it was not asked about, or did not know a month
    /// ago, and whose opening and credits are not known here. None while it is switched off.
    pub fn next_question(&self) -> Result<Option<Question>> {
        if !self.inner.settings.get_bool("streaming.skip_service") {
            return Ok(None);
        }
        loop {
            let Some((media_file_id, tmdb_id, episode, facts, sound)) = self.not_asked()? else { return Ok(None) };
            let facts: MediaFacts = serde_json::from_str(&facts).unwrap_or_default();
            let sound: Vec<Found> = sound.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
            let known = marks(&facts.chapters, facts.duration, &sound, &[]);
            let has = |kind: &str| known.iter().any(|m| m.kind == kind);
            if !(has("credits") && (episode.is_none() || has("intro"))) {
                return Ok(Some(Question { media_file_id, tmdb_id, episode, duration: facts.duration }));
            }
            // Nobody has to learn of it.
            self.keep_answer(media_file_id, &[])?;
        }
    }

    fn not_asked(&self) -> Result<Option<NotAsked>> {
        self.db()
            .read()?
            .query_row(
                "SELECT f.id, CAST(e.value AS INTEGER), i.kind, i.season_number, i.episode_number, x.facts, x.sound_marks
                   FROM media_file f JOIN item i ON i.id = f.item_id JOIN media_facts x ON x.media_file_id = f.id
                   JOIN external_id e ON e.title_id = i.title_id
                        AND e.source = iif(i.kind = 'movie', 'tmdb_movie', 'tmdb_tv')
                  WHERE f.deleted_at IS NULL AND i.kind IN ('movie', 'episode') AND x.facts IS NOT NULL
                    AND coalesce(i.season_number, 1) > 0
                    AND (x.service_at IS NULL OR (x.service_marks = '[]' AND x.service_at < ?1))
                  ORDER BY x.service_at IS NOT NULL, f.added_at DESC LIMIT 1",
                [facts::now() - ASK_AGAIN],
                |r| {
                    let episode = (r.get::<_, String>(2)? == "episode").then_some((r.get(3)?, r.get(4)?));
                    Ok((r.get(0)?, r.get(1)?, episode, r.get(5)?, r.get(6)?))
                },
            )
            .optional()
            .map_err(|e| DbError::from(e).into())
    }

    /// What the service said.
    pub fn keep_answer(&self, media_file_id: i64, found: &[Found]) -> Result<()> {
        let text = serde_json::to_string(found).unwrap_or_else(|_| "[]".into());
        let sql = "UPDATE media_facts SET service_marks = ?1, service_at = ?2 WHERE media_file_id = ?3";
        self.db().write().execute(sql, params![text, facts::now(), media_file_id]).map_err(DbError::from)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chapter(start: f64, end: f64, title: &str) -> Chapter {
        Chapter { start, end, title: Some(title.into()) }
    }

    fn found(kind: &str, start: f64, end: f64) -> Found {
        Found { kind: kind.into(), start, end }
    }

    fn short(marks: &[Mark]) -> Vec<(&'static str, f64, f64, Option<f64>, &'static str)> {
        marks.iter().map(|m| (m.kind, m.start, m.end, m.to, m.source)).collect()
    }

    #[test]
    fn the_names_of_chapters_come_first_and_marks_never_overlap() {
        let chapters =
            [chapter(0.0, 60.0, "Recap"), chapter(60.0, 150.0, "Part A"), chapter(1300.0, 1400.0, "Credits")];
        let sound = [found("intro", 55.0, 145.0), found("credits", 1280.0, 1390.0)];
        let service = [found("intro", 1.0, 2.0), found("preview", 1380.0, 1400.0), found("dance", 200.0, 300.0)];
        assert_eq!(
            short(&marks(&chapters, 1400.0, &sound, &service)),
            [
                ("recap", 0.0, 60.0, Some(60.0), "chapters"),
                ("intro", 60.0, 145.0, Some(145.0), "sound"),
                ("credits", 1300.0, 1400.0, None, "chapters")
            ]
        );
        assert_eq!(marks(&[], 1400.0, &[], &[]), []);
    }

    #[test]
    fn credits_lead_to_what_comes_after_them_or_to_the_next_episode() {
        let to = |credits: Found, service: &[Found]| {
            marks(&[], 1400.0, &[credits], service).into_iter().map(|m| m.to).collect::<Vec<_>>()
        };
        assert_eq!(to(found("credits", 1300.0, 1385.0), &[]), [None], "their last seconds have no music");
        assert_eq!(to(found("credits", 1200.0, 1290.0), &[]), [Some(1290.0)], "a scene comes after them");
        // A preview after the credits: to the preview, and from there to the next episode.
        assert_eq!(to(found("credits", 1200.0, 1380.0), &[found("preview", 1380.0, 1400.0)]), [Some(1380.0), None]);
        let list = marks(&[], 1400.0, &[found("credits", 1200.0, 1290.0)], &[]);
        assert_eq!([1100.0, 1199.5, 1250.0, 1350.0].map(|p| in_the_credits(&list, p)), [false, true, true, true]);
    }

    #[test]
    fn the_night_can_run_through_midnight() {
        assert_eq!([0, 1, 5, 6].map(|h| is_night(h, 1, 5)), [false, true, true, false]);
        assert_eq!([22, 23, 0, 4, 5].map(|h| is_night(h, 23, 4)), [false, true, true, true, false]);
    }

    #[test]
    fn a_sound_is_kept_and_read_again() {
        let dir = std::env::temp_dir().join(format!("ar-sound-{}", rand::random::<u32>()));
        std::fs::create_dir_all(&dir).unwrap();
        let ends = Ends { head: vec![1, 2, 3], tail: vec![4, u32::MAX], tail_from: 1040.5 };
        ends.write(&dir.join("1")).unwrap();
        assert_eq!(Ends::read(&dir.join("1")), Some(ends));
        std::fs::write(dir.join("2"), [0; 9]).unwrap();
        assert_eq!((Ends::read(&dir.join("2")), Ends::read(&dir.join("3"))), (None, None));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
