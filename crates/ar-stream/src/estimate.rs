//! What converting existing files would take: hours and space, as a range. The numbers come from what
//! encoding took here: short tests of a few of the files, and versions that were made. Without any the
//! range is wide.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};

use ar_db::DbError;
use ar_db::rusqlite::{self, params};
use serde::Serialize;

use crate::command::Hardware;
use crate::conversion::{self, Picture, Work};
use crate::facts::{self, MediaFacts};
use crate::versions::{SMALLER, Sampled, most_bits};
use crate::{Result, Streaming};

/// So many files are tested before the numbers are shown as tested.
const TESTS: usize = 5;
/// And so many pieces of each.
const PIECES: usize = 3;
/// A test nobody looks at any more ends after this.
const NOBODY: Duration = Duration::from_secs(60);
/// Without a test: how far the usual numbers may be off, as a factor.
const UNKNOWN_SIZE: f64 = 2.5;
const UNKNOWN_SPEED: f64 = 2.0;
/// How different films are from each other (a standard deviation, as a logarithm), until enough are known.
const USUAL_SPREAD: f64 = 0.4;
/// Eight of ten totals lie within so many standard deviations; a little more, as few are known.
const WITHIN: f64 = 1.6;

/// Which files: those of a library or title that have no version of a profile, the ones whose version
/// was made before the profile was changed, or those that wait to be made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Files {
    Library(i64),
    Title(i64),
    Older,
    Waiting,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Estimate {
    pub files: i64,
    /// Of these: probably made, probably left alone after a sample, and fine as they are.
    pub make: i64,
    pub sample_only: i64,
    pub native: i64,
    /// Not read yet: nothing can be said about them.
    pub unread: i64,
    /// Work and space, most probably, and from what to what.
    pub seconds: i64,
    pub seconds_low: i64,
    pub seconds_high: i64,
    pub bytes: i64,
    pub bytes_low: i64,
    pub bytes_high: i64,
    /// The versions that go when these are made anew.
    pub replaces_bytes: i64,
    /// How many films the numbers come from: tested, and made whole.
    pub tested: i64,
    pub made: i64,
    /// A test runs: so many of so many are done.
    pub testing: Option<Testing>,
    /// What the test waits for: playback or download.
    pub waits_for: Option<&'static str>,
    pub free_bytes: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Testing {
    pub done: usize,
    pub of: usize,
}

/// The test that runs now, one for the whole server.
#[derive(Debug, Clone)]
pub(crate) struct Tests {
    number: u64,
    files: Files,
    profile_id: i64,
    done: usize,
    of: usize,
    asked: Instant,
}

/// What encoding one film took, against what was expected.
#[derive(Debug, Clone)]
struct Known {
    file: i64,
    height: i64,
    source_bytes: i64,
    library: i64,
    large: bool,
    bits: f64,
    speed: f64,
    usual_bits: f64,
    usual_speed: f64,
    rest: Option<f64>,
}

/// A film that is to be encoded.
struct Film {
    file: i64,
    library: i64,
    bytes: i64,
    height: Option<u32>,
    large: bool,
    duration: f64,
    sound: f64,
    usual_bits: f64,
    usual_speed: f64,
}

/// By how much the usual numbers are off, from films like these, and the range of a total over `more`
/// films as a factor.
fn correction(ratios: &[f64], unknown: f64, more: usize) -> (f64, f64) {
    if ratios.is_empty() {
        return (1.0, unknown);
    }
    let n = ratios.len() as f64;
    let logs: Vec<f64> = ratios.iter().map(|r| r.max(1e-6).ln()).collect();
    let middle = logs.iter().sum::<f64>() / n;
    let apart: f64 = logs.iter().map(|l| (l - middle).powi(2)).sum();
    let spread = ((2.0 * USUAL_SPREAD.powi(2) + apart) / (n + 1.0)).sqrt();
    let off = WITHIN * spread * (1.0 / n + 1.0 / more.max(1) as f64).sqrt();
    (ratios.iter().sum::<f64>() / n, off.exp().min(4.0))
}

/// A sum with its range.
#[derive(Default)]
struct Sum {
    low: f64,
    likely: f64,
    high: f64,
}

impl Sum {
    /// `off`: how far it may be off, as a factor.
    fn add(&mut self, value: f64, off: f64) {
        self.low += value / off;
        self.likely += value;
        self.high += value * off;
    }
}

type FileFactsRow = (i64, i64, i64, Option<MediaFacts>);

impl Streaming {
    /// The files, each with its library, size, and stored JSON facts (in one query, without keyframes).
    fn files_with_facts_of(&self, files: Files, profile_id: i64) -> Result<Vec<FileFactsRow>> {
        let (library, title) = match files {
            Files::Library(id) => (Some(id), None),
            Files::Title(id) => (None, Some(id)),
            _ => (None, None),
        };
        let which = match files {
            Files::Library(_) | Files::Title(_) => {
                "NOT EXISTS (SELECT 1 FROM media_version v WHERE v.media_file_id = f.id AND v.profile_id = p.id
                              AND v.state != 'failed' AND NOT (v.state = 'left' AND v.settings != p.settings))"
            }
            Files::Older => {
                "EXISTS (SELECT 1 FROM media_version v WHERE v.media_file_id = f.id AND v.profile_id = p.id
                          AND v.state = 'ready' AND v.again = 0 AND v.settings != p.settings)"
            }
            Files::Waiting => {
                "EXISTS (SELECT 1 FROM media_version v WHERE v.media_file_id = f.id AND v.profile_id = p.id
                          AND ((v.state = 'waiting' AND v.existing = 1) OR v.again = 1))"
            }
        };
        let conn = self.db().read()?;
        let mut stmt = conn
            .prepare(&format!(
                "SELECT f.id, f.library_id, coalesce(x.size_bytes, f.size_bytes), x.facts
                   FROM media_file f JOIN item i ON i.id = f.item_id
                   JOIN title t ON t.id = i.title_id
                   JOIN title_profile e ON e.title_id = t.id JOIN conversion_profile p ON p.id = e.profile_id
                   LEFT JOIN media_facts x ON x.media_file_id = f.id
                  WHERE p.id = ?3 AND f.deleted_at IS NULL AND i.kind IN ('movie', 'episode')
                    AND (?1 IS NULL OR t.library_id = ?1) AND (?2 IS NULL OR t.id = ?2) AND {which}
                  ORDER BY t.sort_name, i.season_number, i.episode_number, f.id"
            ))
            .map_err(DbError::from)?;
        let rows = stmt
            .query_map(params![library, title, profile_id], |r| {
                let raw: Option<String> = r.get(3)?;
                let parsed = raw.and_then(|s| serde_json::from_str::<MediaFacts>(&s).ok());
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, parsed))
            })
            .map_err(DbError::from)?;
        Ok(rows.collect::<rusqlite::Result<_>>().map_err(DbError::from)?)
    }

    /// The files, each with its library.
    fn files_of(&self, files: Files, profile_id: i64) -> Result<Vec<(i64, i64)>> {
        let (library, title) = match files {
            Files::Library(id) => (Some(id), None),
            Files::Title(id) => (None, Some(id)),
            _ => (None, None),
        };
        // What was left alone under other settings may be made with these.
        let which = match files {
            Files::Library(_) | Files::Title(_) => {
                "NOT EXISTS (SELECT 1 FROM media_version v WHERE v.media_file_id = f.id AND v.profile_id = p.id
                              AND v.state != 'failed' AND NOT (v.state = 'left' AND v.settings != p.settings))"
            }
            Files::Older => {
                "EXISTS (SELECT 1 FROM media_version v WHERE v.media_file_id = f.id AND v.profile_id = p.id
                          AND v.state = 'ready' AND v.again = 0 AND v.settings != p.settings)"
            }
            Files::Waiting => {
                "EXISTS (SELECT 1 FROM media_version v WHERE v.media_file_id = f.id AND v.profile_id = p.id
                          AND ((v.state = 'waiting' AND v.existing = 1) OR v.again = 1))"
            }
        };
        let conn = self.db().read()?;
        let mut stmt = conn
            .prepare(&format!(
                "SELECT f.id, f.library_id FROM media_file f JOIN item i ON i.id = f.item_id
                   JOIN title t ON t.id = i.title_id
                   JOIN title_profile e ON e.title_id = t.id JOIN conversion_profile p ON p.id = e.profile_id
                  WHERE p.id = ?3 AND f.deleted_at IS NULL AND i.kind IN ('movie', 'episode')
                    AND (?1 IS NULL OR t.library_id = ?1) AND (?2 IS NULL OR t.id = ?2) AND {which}
                  ORDER BY t.sort_name, i.season_number, i.episode_number, f.id"
            ))
            .map_err(DbError::from)?;
        let rows = stmt
            .query_map(params![library, title, profile_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(DbError::from)?;
        Ok(rows.collect::<rusqlite::Result<_>>().map_err(DbError::from)?)
    }

    /// Put existing files in the list. A version that is made anew stays in use until then. Returns how
    /// many files.
    pub fn make_existing(&self, files: Files, profile_id: i64) -> Result<usize> {
        let name = self.conversion_profile(profile_id)?.name;
        let list = self.files_of(files, profile_id)?;
        let mut conn = self.db().write();
        let tx = conn.transaction().map_err(DbError::from)?;
        for (file, _) in &list {
            let sql = if files == Files::Older {
                "UPDATE media_version SET again = 1, existing = 1, reason = NULL, updated_at = ?4
                  WHERE media_file_id = ?1 AND profile_id = ?2 AND state = 'ready' AND ?3 = ?3"
            } else {
                "INSERT INTO media_version
                        (media_file_id, item_id, library_id, profile_id, name, state, existing, created_at, updated_at)
                 SELECT id, item_id, library_id, ?2, ?3, 'waiting', 1, ?4, ?4 FROM media_file WHERE id = ?1
                 ON CONFLICT(media_file_id, profile_id)
                 DO UPDATE SET state = 'waiting', existing = 1, reason = NULL, updated_at = ?4"
            };
            tx.execute(sql, params![file, profile_id, name, facts::now()]).map_err(DbError::from)?;
        }
        tx.commit().map_err(DbError::from)?;
        Ok(list.len())
    }

    /// Take what still waits of the existing files off the list.
    pub fn cancel_existing(&self, profile_id: i64) -> Result<usize> {
        let conn = self.db().write();
        let sql =
            "DELETE FROM media_version WHERE state = 'waiting' AND existing = 1 AND folder IS NULL AND profile_id = ?1";
        let new = conn.execute(sql, [profile_id]).map_err(DbError::from)?;
        let again = "UPDATE media_version SET again = 0 WHERE again = 1 AND profile_id = ?1";
        Ok(new + conn.execute(again, [profile_id]).map_err(DbError::from)?)
    }

    /// What making the versions of these files would take. Changes nothing.
    pub async fn estimate_existing(&self, files: Files, profile_id: i64) -> Result<Estimate> {
        let settings = self.conversion_profile(profile_id)?.settings;
        self.ensure_capabilities().await;
        let mut out = Estimate::default();
        {
            let mut tests = self.tests();
            if let Some(t) = tests.as_mut().filter(|t| (t.files, t.profile_id) == (files, profile_id)) {
                t.asked = Instant::now();
                out.testing = Some(Testing { done: t.done, of: t.of });
                out.waits_for = self.watched_or_preparing();
            }
        }
        let known = self.known(settings.quality)?;
        let (mut work, mut space) = (Sum::default(), Sum::default());
        let mut films: HashMap<(i64, bool), Vec<Film>> = HashMap::new();
        let mut from = HashSet::new();
        let mut root = None;
        for (file, library, bytes, facts) in self.files_with_facts_of(files, profile_id)? {
            out.files += 1;
            let Some(facts) = facts else {
                out.unread += 1;
                continue;
            };
            if root.is_none() {
                root = self.locate(file).and_then(|(path, _)| path.parent().map(Path::to_path_buf));
            }
            match conversion::work_on(&facts, &settings, bytes) {
                Work::Nothing(_) => out.native += 1,
                Work::Make { picture: Picture::Copy, .. } => {
                    // Read and written once, and looked at.
                    out.make += 1;
                    work.add(40.0 + bytes as f64 / 60e6, 2.0);
                    space.add(bytes as f64, 1.05);
                }
                Work::Make { picture: Picture::Encode { height }, audio } => {
                    let film = self.film(file, library, bytes, &facts, height, settings.quality);
                    let sound = conversion::sound_bits(&facts, &audio) as f64;
                    films.entry((library, film.large)).or_default().push(Film { sound, ..film });
                }
            }
        }
        for ((library, large), films) in films {
            // Films of the same library first, else of any: the usual numbers are off for a kind of film.
            let like = |here: bool| {
                known.iter().filter(move |k| k.large == large && (!here || k.library == library)).collect::<Vec<_>>()
            };
            let near = Some(like(true)).filter(|l| !l.is_empty()).unwrap_or_else(|| like(false));
            let own = |f: &Film| {
                known
                    .iter()
                    .find(|k| (k.file, k.source_bytes, k.height) == (f.file, f.bytes, i64::from(f.height.unwrap_or(0))))
            };
            let untested = films.iter().filter(|f| own(f).is_none()).count();
            let sizes: Vec<f64> = near.iter().map(|k| k.bits / k.usual_bits).collect();
            let times: Vec<f64> = near.iter().map(|k| k.usual_speed / k.speed).collect();
            let (size, size_off) = correction(&sizes, UNKNOWN_SIZE, untested);
            let (time, time_off) = correction(&times, UNKNOWN_SPEED, untested);
            let rests: Vec<f64> = near.iter().filter_map(|k| k.rest).collect();
            from.extend(near.iter().map(|k| (k.file, k.rest.is_some())));
            for f in &films {
                let (bits, bits_off, speed, speed_off) = match own(f) {
                    Some(k) => (k.bits, 1.2, k.speed, 1.2),
                    None => {
                        // The quality goes down before one becomes larger than its original.
                        let most = most_bits(&settings, f.bytes, f.duration, f.sound).unwrap_or(f64::MAX);
                        ((f.usual_bits * size).min(most), size_off, f.usual_speed / time, time_off)
                    }
                };
                let bytes = (bits + f.sound) / 8.0 * f.duration;
                if settings.only_smaller && bytes > f.bytes as f64 * SMALLER {
                    out.sample_only += 1;
                    work.add(60.0, 1.5);
                    continue;
                }
                out.make += 1;
                space.add(bytes, bits_off);
                work.add(f.duration / speed, speed_off);
                // The sample before, and reading it once afterwards.
                match rests.is_empty() {
                    true => work.add(60.0 + f.duration / 12.0, 1.6),
                    false => work.add(f.duration * rests.iter().sum::<f64>() / rests.len() as f64, 1.2),
                }
            }
        }
        out.made = from.iter().filter(|(_, whole)| *whole).count() as i64;
        out.tested = from.len() as i64 - out.made;
        (out.seconds_low, out.seconds, out.seconds_high) = (work.low as i64, work.likely as i64, work.high as i64);
        (out.bytes_low, out.bytes, out.bytes_high) = (space.low as i64, space.likely as i64, space.high as i64);
        if files == Files::Older {
            let sql = "SELECT coalesce(sum(v.size_bytes), 0) FROM media_version v
                         JOIN conversion_profile p ON p.id = v.profile_id
                        WHERE p.id = ?1 AND v.state = 'ready' AND v.again = 0 AND v.settings != p.settings";
            out.replaces_bytes = self.db().read()?.query_row(sql, [profile_id], |r| r.get(0)).map_err(DbError::from)?;
        }
        out.free_bytes = root.and_then(|r| fs4::available_space(r).ok()).map(|b| b as i64);
        Ok(out)
    }

    fn film(&self, file: i64, library: i64, bytes: i64, facts: &MediaFacts, height: Option<u32>, quality: u32) -> Film {
        let large = facts.video().and_then(|v| v.height).unwrap_or(0) > 1200;
        Film {
            file,
            library,
            bytes,
            height,
            large,
            duration: facts.duration,
            sound: 0.0,
            usual_bits: usual_bits(facts, height, quality),
            usual_speed: self.usual_speed(facts, large),
        }
    }

    /// Times the speed of watching that encoding a film usually takes, when nothing is known.
    fn usual_speed(&self, facts: &MediaFacts, large: bool) -> f64 {
        if self.hevc_hardware() == Hardware::None {
            // The slower way of the processor, against the quick one of the start-up test.
            let quick = self.capabilities().and_then(|c| c.fps_1080).unwrap_or(48.0) / 24.0;
            return (quick * if large { 0.12 } else { 0.2 }).max(0.01);
        }
        // As measured on a Celeron J4125 (docs/streaming/file-rules.md).
        let by_processor =
            facts.video().is_some_and(|v| v.codec == "av1" || (v.codec == "h264" && v.bit_depth.unwrap_or(8) > 8));
        match (by_processor, large) {
            (true, true) => 0.6,
            (true, false) => 1.6,
            (false, true) => 2.4,
            (false, false) => 3.5,
        }
    }

    fn known(&self, quality: u32) -> Result<Vec<Known>> {
        let conn = self.db().read()?;
        let mut stmt = conn
            .prepare(
                "SELECT media_file_id, height, source_bytes, library_id, large, bits, speed, usual_bits, usual_speed, rest
                   FROM version_sample WHERE quality = ?1 AND bits > 0 AND speed > 0",
            )
            .map_err(DbError::from)?;
        let rows = stmt
            .query_map([quality], |r| {
                Ok(Known {
                    file: r.get(0)?,
                    height: r.get(1)?,
                    source_bytes: r.get(2)?,
                    library: r.get(3)?,
                    large: r.get(4)?,
                    bits: r.get(5)?,
                    speed: r.get(6)?,
                    usual_bits: r.get(7)?,
                    usual_speed: r.get(8)?,
                    rest: r.get(9)?,
                })
            })
            .map_err(DbError::from)?;
        Ok(rows.collect::<rusqlite::Result<_>>().map_err(DbError::from)?)
    }

    /// Remember what encoding a film took. `rest`: of a whole film, the seconds of testing and checking
    /// for a second of it.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn keep_sample(
        &self,
        (file, library, bytes): (i64, i64, i64),
        facts: &MediaFacts,
        height: Option<u32>,
        quality: u32,
        (bits, speed): (f64, f64),
        rest: Option<f64>,
    ) -> Result<()> {
        let f = self.film(file, library, bytes, facts, height, quality);
        self.db()
            .write()
            .execute(
                "INSERT OR REPLACE INTO version_sample (media_file_id, quality, height, source_bytes, library_id, large,
                                                        bits, speed, usual_bits, usual_speed, rest, at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    file,
                    quality,
                    height.unwrap_or(0),
                    bytes,
                    library,
                    f.large,
                    bits,
                    speed,
                    f.usual_bits,
                    f.usual_speed,
                    rest,
                    facts::now()
                ],
            )
            .map_err(DbError::from)?;
        Ok(())
    }

    // ----- the tests ---------------------------------------------------------------------------

    fn tests(&self) -> std::sync::MutexGuard<'_, Option<Tests>> {
        self.inner.tests.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Whether films are tested for an estimate now. Making a version waits that minute.
    pub(crate) fn is_testing(&self) -> bool {
        self.tests().is_some()
    }

    /// Encode short pieces of a few of these files, so that the numbers come from them. It works in the
    /// background, stands still while somebody watches, and ends when nobody asks for the numbers.
    pub fn test_existing(&self, files: Files, profile_id: i64) -> Result<()> {
        self.conversion_profile(profile_id)?;
        let mut tests = self.tests();
        if tests.as_ref().is_some_and(|t| (t.files, t.profile_id) == (files, profile_id)) {
            return Ok(());
        }
        let number = tests.as_ref().map_or(1, |t| t.number + 1);
        *tests = Some(Tests { number, files, profile_id, done: 0, of: 0, asked: Instant::now() });
        drop(tests);
        let streaming = self.clone();
        tokio::spawn(async move {
            let nobody = async {
                loop {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    if streaming.tests().as_ref().is_none_or(|t| t.number != number || t.asked.elapsed() > NOBODY) {
                        break;
                    }
                }
            };
            tokio::select! {
                done = streaming.test_files(number, files, profile_id) => if let Err(e) = done {
                    tracing::warn!("the test before converting existing files ended: {e}");
                },
                () = nobody => {}
            }
            let mut tests = streaming.tests();
            if tests.as_ref().is_some_and(|t| t.number == number) {
                *tests = None;
            }
        });
        Ok(())
    }

    async fn test_files(&self, number: u64, files: Files, profile_id: i64) -> Result<()> {
        self.ensure_capabilities().await;
        let settings = self.conversion_profile(profile_id)?.settings;
        let known = self.known(settings.quality)?;
        let (mut films, mut tested) = (Vec::new(), 0);
        for (file, library, bytes, facts) in self.files_with_facts_of(files, profile_id)? {
            let Some(facts) = facts else { continue };
            let Work::Make { picture: Picture::Encode { height }, audio } =
                conversion::work_on(&facts, &settings, bytes)
            else {
                continue;
            };
            let film = self.film(file, library, bytes, &facts, height, settings.quality);
            let film = Film { sound: conversion::sound_bits(&facts, &audio) as f64, ..film };
            match known.iter().any(|k| (k.file, k.source_bytes) == (file, bytes)) {
                true => tested += 1,
                false => films.push(film),
            }
        }
        // Some small ones, some large ones.
        films.sort_by(|a, b| (a.usual_bits * a.duration).total_cmp(&(b.usual_bits * b.duration)));
        let wanted = TESTS.saturating_sub(tested).min(films.len());
        let set = |done: usize| {
            if let Some(t) = self.tests().as_mut().filter(|t| t.number == number) {
                (t.done, t.of) = (done, wanted);
            }
        };
        set(0);
        let folder = self.cache_dir().join("version-test");
        for n in 0..wanted {
            let film = &films[(2 * n + 1) * films.len() / (2 * wanted)];
            let _ = std::fs::create_dir_all(&folder);
            if let Err(e) = self.test_one(film, &settings, &folder).await {
                tracing::info!(file = film.file, "a movie could not be tested before converting: {e}");
            }
            let _ = std::fs::remove_dir_all(&folder);
            set(n + 1);
        }
        Ok(())
    }

    async fn test_one(&self, film: &Film, settings: &conversion::Settings, folder: &Path) -> Result<()> {
        let quality = settings.quality;
        let Some((path, _)) = self.locate(film.file) else { return Ok(()) };
        let (facts, _, stamp) = self.facts_for(film.file, &path).await?;
        let Some(source) = facts.video() else { return Ok(()) };
        let ways = self.ways(source, Picture::Encode { height: film.height }, quality, settings.sdr);
        let most = most_bits(settings, stamp.0, facts.duration, film.sound);
        let Sampled { bits, speed, .. } = self.sample(None, &path, &facts, source, &ways, folder, PIECES, most).await?;
        self.keep_sample((film.file, film.library, stamp.0), &facts, film.height, quality, (bits, speed), None)
    }
}

/// Bits a second HEVC usually needs, as measured on films and series in 1080p, by the size of the
/// picture made.
fn usual_bits(facts: &MediaFacts, height: Option<u32>, quality: u32) -> f64 {
    let at_1080 = match quality {
        0..=18 => 4.5e6,
        19..=21 => 2.7e6,
        _ => 1.6e6,
    };
    let video = facts.video();
    let (w, h) = (video.and_then(|v| v.width).unwrap_or(1920), video.and_then(|v| v.height).unwrap_or(1080));
    let scale = height.map_or(1.0, |to| f64::from(to) / f64::from(h.max(1)));
    let pixels = f64::from(w) * f64::from(h) * scale * scale / (1920.0 * 1080.0);
    at_1080 * pixels.powf(0.75)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_range_is_wide_without_a_test_and_narrow_when_films_are_known_and_alike() {
        assert_eq!(correction(&[], UNKNOWN_SIZE, 100), (1.0, UNKNOWN_SIZE));
        let (by, one) = correction(&[3.0], UNKNOWN_SIZE, 100);
        assert_eq!(by, 3.0, "a grainy library is not pulled back to the usual");
        let (_, alike) = correction(&[1.0, 1.1, 0.9, 1.0, 1.05], UNKNOWN_SIZE, 100);
        let (_, apart) = correction(&[0.4, 2.5, 1.0, 0.6, 3.0], UNKNOWN_SIZE, 100);
        assert!(alike < 1.35 && alike < one && one < 2.2, "{alike} {one}");
        assert!(apart > 1.6 && apart < 2.5, "{apart}");
        let (_, few_left) = correction(&[1.0, 1.1, 0.9, 1.0, 1.05], UNKNOWN_SIZE, 1);
        assert!(few_left > alike, "one film alone is less certain than the sum of a hundred");
    }
}
