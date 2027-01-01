//! Reading a film to its end, to know that nothing in it is broken: before it takes the place of another,
//! and when a version was made.
//!
//! It is read in pieces, each a little into the next one, so that a stop of the server costs one piece and
//! not the film. The graphics chip decodes where it can. A complaint of the chip may be about the chip:
//! the processor has the last word, and reads only that piece again.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::command::{self, Hardware};
use crate::facts::{self, MediaFacts};
use crate::{Error, Result, Streaming, offline};

/// Seconds of film in a piece.
pub(crate) const PIECE: f64 = 300.0;
/// A piece goes on so far into the next. A decoder that begins in the middle of a film may complain about
/// pictures from before it: those complaints are in the first seconds, which the piece before has read too.
const OVER: f64 = 10.0;
/// After so many pieces that only the chip complained about, it is not asked any more.
const DOUBTS: u32 = 2;

/// How far a file was read without an error, to go on from there after a stop.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ReadTo {
    size: i64,
    modified: i64,
    /// Seconds of film.
    pub to: f64,
    #[serde(default)]
    doubts: u32,
}

impl ReadTo {
    /// It is about a file of this size and time: of another it begins anew.
    pub(crate) fn of(&mut self, size: i64, modified: i64) {
        if (self.size, self.modified) != (size, modified) {
            *self = ReadTo { size, modified, ..Default::default() };
        }
    }
}

/// The new file that is read to its end now.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reading {
    #[serde(skip)]
    pub path: PathBuf,
    /// 0 to 1.
    pub progress: f64,
    /// Times the speed of watching, when it is known.
    pub speed: Option<f64>,
    pub seconds_left: Option<i64>,
    /// The graphics chip decodes it.
    pub on_chip: bool,
    /// `playback` or `download` while it stands still for that.
    pub waits_for: Option<&'static str>,
}

/// How quickly something goes on, without the time it stood still.
pub(crate) struct Pace {
    seen: Instant,
    worked: Duration,
    from: f64,
}

impl Pace {
    pub fn new(from: f64) -> Self {
        Self { seen: Instant::now(), worked: Duration::ZERO, from }
    }

    /// The time since the last look when it worked, and times the speed of watching up to `at`.
    pub fn look(&mut self, still: bool, at: f64) -> (Duration, Option<f64>) {
        let since = std::mem::replace(&mut self.seen, Instant::now()).elapsed();
        let since = if still { Duration::ZERO } else { since };
        self.worked += since;
        let speed = (at - self.from) / self.worked.as_secs_f64().max(0.1);
        (since, (at > self.from && self.worked.as_secs() >= 2).then_some(speed))
    }
}

/// What ffmpeg said while it read a piece.
struct Heard {
    complaints: usize,
    first: String,
    /// Seconds of film it read.
    read: f64,
}

struct ReadingGuard<'a>(&'a Streaming);

impl Drop for ReadingGuard<'_> {
    fn drop(&mut self) {
        *self.0.reading_now() = None;
    }
}

/// Told where in the film the reading is; says whether it has to stand still.
type Look<'a> = &'a (dyn Fn(f64, bool) -> bool + Send + Sync);

impl Streaming {
    fn reading_now(&self) -> MutexGuard<'_, Option<Reading>> {
        self.inner.reading.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The file that is read to its end now, before it takes the place of another.
    pub fn reading(&self) -> Option<Reading> {
        self.reading_now().clone()
    }

    /// The chip, where it can be trusted with this picture.
    fn chip_for(&self, facts: &MediaFacts) -> Hardware {
        let Some(caps) = self.capabilities() else { return Hardware::None };
        let hardware = caps.hardware.as_deref().map_or(Hardware::None, Hardware::from_name);
        let works = [command::VideoCodec::H264, command::VideoCodec::Hevc];
        if !works.iter().any(|codec| caps.encoder_works(codec.encoder(hardware))) {
            return Hardware::None;
        }
        match facts.video() {
            Some(v) if v.codec == "h264" => {
                // Of H.264 the processor notices broken pictures that the chip of a PC may pass over, and reads it
                // about as quickly up to 1080p. The chip of a Mac tells all. See docs/streaming/measurements.md.
                let small = v.height.unwrap_or(0) <= 1080 && hardware != Hardware::VideoToolbox;
                if small || v.bit_depth.unwrap_or(8) > 8 { Hardware::None } else { hardware }
            }
            _ => hardware,
        }
    }

    /// Read the picture and the sound of a file to its end: None when that gave no error and it is as
    /// long as it says, else what is wrong. It stands still while somebody watches. `before`: how far an earlier
    /// try came, if the file is still the same; `keep` is told after each piece.
    pub async fn read_to_end(
        &self,
        path: &Path,
        before: Option<ReadTo>,
        keep: &(dyn Fn(&ReadTo) + Send + Sync),
    ) -> Result<Option<String>> {
        let facts = match facts::probe(&self.ffprobe(), path).await {
            Ok(facts) => facts,
            Err(e) if e.is_not_about_the_file() => return Err(e),
            Err(e) => return Ok(Some(e.to_string())),
        };
        if facts.video().is_none() {
            return Ok(Some("it has no picture".into()));
        }
        self.ensure_capabilities().await;
        let (size, modified) = facts::file_stamp(path).map_err(|e| Error::Io(e.to_string()))?;
        let mut state = before.unwrap_or_default();
        state.of(size, modified);
        let first = Reading {
            path: path.to_path_buf(),
            progress: 0.0,
            speed: None,
            seconds_left: None,
            on_chip: false,
            waits_for: None,
        };
        *self.reading_now() = Some(first);
        let _guard = ReadingGuard(self);
        let pace = Mutex::new(Pace::new(state.to));
        let look = |at: f64, on_chip: bool| {
            let waits_for = self.watched_or_preparing();
            let (_, speed) = pace.lock().unwrap_or_else(|p| p.into_inner()).look(waits_for.is_some(), at);
            if let Some(r) = self.reading_now().as_mut() {
                r.progress = (at / facts.duration.max(0.1)).clamp(0.0, 1.0);
                r.speed = speed;
                r.seconds_left = speed.map(|s| ((facts.duration - at).max(0.0) / s.max(0.001)) as i64);
                (r.on_chip, r.waits_for) = (on_chip, waits_for);
            }
            waits_for.is_some()
        };
        self.read_pieces(path, &facts, &mut state, &look, keep).await
    }

    /// The same for a file whose facts are known, from where `state` says.
    pub(crate) async fn read_pieces(
        &self,
        path: &Path,
        facts: &MediaFacts,
        state: &mut ReadTo,
        look: Look<'_>,
        keep: &(dyn Fn(&ReadTo) + Send + Sync),
    ) -> Result<Option<String>> {
        let chip = self.chip_for(facts);
        let length = self.piece_length(PIECE);
        while state.to == 0.0 || state.to < facts.duration {
            let from = state.to;
            let until = (from + length * 1.5 < facts.duration).then_some(from + length);
            let mut right = false;
            if chip != Hardware::None && state.doubts < DOUBTS {
                let heard = self.read_piece(path, chip, from, until, look).await?;
                right = heard.complaints == 0 && self.wrong(&heard, facts, from, until).is_none();
                if !right {
                    state.doubts += 1;
                    let why = self.wrong(&heard, facts, from, until).unwrap_or_default();
                    tracing::info!(from, "the graphics chip complained about a piece, the processor reads it: {why}");
                }
            }
            if !right && let Some(why) = self.judge(path, facts, from, until, look).await? {
                return Ok(Some(why));
            }
            state.to = until.unwrap_or(facts.duration.max(0.001));
            keep(state);
        }
        Ok(None)
    }

    /// What the processor says about a piece.
    async fn judge(
        &self,
        path: &Path,
        facts: &MediaFacts,
        from: f64,
        until: Option<f64>,
        look: Look<'_>,
    ) -> Result<Option<String>> {
        let mut why = None;
        // Read once more from another place, before it is called wrong: see OVER.
        for begin in [from, (from - 3.0 * OVER).max(0.0)] {
            let heard = self.read_piece(path, Hardware::None, begin, until, look).await?;
            let Some(wrong) = self.wrong(&heard, facts, begin, until) else { return Ok(None) };
            why.get_or_insert(wrong);
            if begin == 0.0 {
                break;
            }
            let whole = heard.complaints != usize::MAX && self.is_whole(&heard, facts, begin, until);
            if whole {
                let head = self.read_piece(path, Hardware::None, begin, Some(begin), look).await?;
                if heard.complaints <= head.complaints && head.complaints != usize::MAX {
                    return Ok(None);
                }
            }
        }
        Ok(why)
    }

    fn is_whole(&self, heard: &Heard, facts: &MediaFacts, from: f64, until: Option<f64>) -> bool {
        let end = until.map_or(facts.duration, |u| (u + OVER).min(facts.duration));
        heard.read >= end - from - (facts.duration * 0.002).max(2.0)
    }

    fn wrong(&self, heard: &Heard, facts: &MediaFacts, from: f64, until: Option<f64>) -> Option<String> {
        if heard.complaints > 0 {
            return Some(format!("reading it to its end gave an error ({})", heard.first));
        }
        let short = !self.is_whole(heard, facts, from, until);
        short.then(|| format!("it ends after {:.0} of {:.0} seconds", from + heard.read, facts.duration))
    }

    /// Decode a piece, and a little of the next. `until`: none is to the end of the film.
    async fn read_piece(
        &self,
        path: &Path,
        hardware: Hardware,
        from: f64,
        until: Option<f64>,
        look: Look<'_>,
    ) -> Result<Heard> {
        let length = until.map(|u| u + OVER - from);
        let mut left = Duration::from_secs_f64((length.unwrap_or(PIECE * 2.0) * 30.0).clamp(3600.0, 36.0 * 3600.0));
        let done = Arc::new(AtomicU64::new(0));
        let read = || done.load(Ordering::Relaxed) as f64 / 1e6;
        let args = command::read_through_args(path, hardware, from, length);
        let still = || look(from + read(), hardware != Hardware::None);
        let broken = |first: String| Heard { complaints: usize::MAX, first, read: read() };
        match offline::run_ffmpeg(&self.ffmpeg(), &args, &mut left, &still, &done, self.stop_flag()).await {
            Ok(errors) => {
                // About the times nothing is written with here, not about the film.
                let mut lines =
                    errors.lines().filter(|l| !l.trim().is_empty() && !l.contains("monotonically increasing dts"));
                let first = lines.next().map(|l| l.trim().to_string());
                let complaints = first.is_some() as usize + lines.count();
                Ok(Heard { complaints, first: first.unwrap_or_default(), read: read() })
            }
            Err(e @ (Error::Tool(_) | Error::Stopped | Error::Killed(_) | Error::Io(_))) => Err(e),
            // A crash of the chip's driver: the processor reads the piece then.
            Err(e @ Error::Crashed(_)) if hardware == Hardware::None => Err(e),
            Err(Error::Ffmpeg(why)) => Ok(broken(why)),
            Err(e) => Ok(broken(e.to_string())),
        }
    }

    /// Shorter in tests.
    pub(crate) fn piece_length(&self, usual: f64) -> f64 {
        *self.inner.piece_length.get().unwrap_or(&usual)
    }

    #[doc(hidden)]
    pub fn work_in_pieces_of(&self, seconds: f64) {
        let _ = self.inner.piece_length.set(seconds);
    }
}
