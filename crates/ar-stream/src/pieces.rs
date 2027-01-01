//! A version's picture is made in pieces, each cut just before a keyframe of the original, and joined at the
//! end with the sound and the texts. A stop of the server costs the piece that was being made and not
//! the hours before it. What is done, and with what, is written beside the pieces.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::command::{self, Container, Job, Map, Output, VideoEncode, VideoOp};
use crate::facts::{self, MediaFacts, Stream};
use crate::reading::ReadTo;
use crate::versions::Sampled;
use crate::{Error, Result, Streaming, tools};

/// Seconds of film in a piece, or a little more: up to the next keyframe.
const PIECE: f64 = 300.0;
/// How much of the step is left for joining them.
const JOINING: f64 = 0.03;
const PLAN: &str = ".plan.json";
/// Of a half-made version everything that is not to stay begins with a dot.
const LIST: &str = ".pieces.txt";

/// What a half-made version was begun with, and how far it is. It counts only while all of that is the same.
#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct Plan {
    /// Size and time of the original.
    stamp: (i64, i64),
    /// The profile's settings, and what makes the picture.
    settings: String,
    tools: String,
    pub sample: Option<Sampled>,
    /// How the pieces are made and where they are cut.
    made_by: String,
    /// Seconds of work in what is there.
    pub worked: f64,
    /// The film is whole; what follows is its check.
    pub made: bool,
    pub read: ReadTo,
}

impl Plan {
    /// The one in this folder, when it fits. Else the folder is emptied and a new one begins.
    pub fn open(working: &Path, stamp: (i64, i64), settings: &str, tools: &str) -> std::io::Result<Plan> {
        let kept = std::fs::read(working.join(PLAN)).ok().and_then(|text| serde_json::from_slice::<Plan>(&text).ok());
        if let Some(plan) = kept.filter(|p| p.stamp == stamp && p.settings == settings && p.tools == tools) {
            return Ok(plan);
        }
        if working.exists() {
            std::fs::remove_dir_all(working)?;
        }
        std::fs::create_dir_all(working)?;
        let plan = Plan { stamp, settings: settings.into(), tools: tools.into(), ..Default::default() };
        plan.save(working)?;
        Ok(plan)
    }

    pub fn save(&self, working: &Path) -> std::io::Result<()> {
        let new = working.join(".plan.new");
        std::fs::write(&new, serde_json::to_vec(self).unwrap_or_default())?;
        std::fs::rename(new, working.join(PLAN))
    }
}

/// Where the film is cut: the first pictures of the second piece and of all after it, in seconds from the
/// beginning of the film.
fn cuts(keys: &[f64], start: f64, duration: f64, piece: f64) -> Vec<f64> {
    let mut out: Vec<f64> = Vec::new();
    for at in keys.iter().map(|k| k - start) {
        if at >= out.last().unwrap_or(&0.0) + piece && at < duration - piece / 5.0 {
            out.push(at);
        }
    }
    out
}

fn io(e: std::io::Error) -> Error {
    Error::Io(e.to_string())
}

fn piece_name(n: usize) -> String {
    format!(".piece-{n:03}.mp4")
}

/// What the pieces in this folder take of the disk.
pub(crate) fn size_of_pieces(working: &Path) -> u64 {
    let entries = std::fs::read_dir(working).into_iter().flatten().flatten();
    let pieces = entries.filter(|e| e.file_name().to_string_lossy().starts_with(".piece-"));
    pieces.filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum()
}

/// Take away the pieces and the film, which are large, and keep what the samples said.
pub(crate) fn drop_pieces(working: &Path) {
    for entry in std::fs::read_dir(working).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy() != PLAN {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    let kept = std::fs::read(working.join(PLAN)).ok().and_then(|text| serde_json::from_slice::<Plan>(&text).ok());
    if let Some(plan) = kept {
        let plan = Plan { made_by: String::new(), worked: 0.0, made: false, read: ReadTo::default(), ..plan };
        if plan.save(working).is_ok() {
            return;
        }
    }
    let _ = std::fs::remove_dir_all(working);
}

/// Take away everything that was only needed while it was made.
pub(crate) fn tidy(working: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(working)?.flatten() {
        if entry.file_name().to_string_lossy().starts_with('.') {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    Ok(())
}

/// The original a version is made of.
pub(crate) struct Original<'a> {
    pub path: &'a Path,
    pub facts: &'a MediaFacts,
    /// Its picture, as it comes out of this way of making it.
    pub picture: Stream,
    pub keys: &'a [f64],
}

impl Streaming {
    /// Make the picture in pieces, or go on with those that are there, and join them with `others`, the sound and
    /// the texts, into `film`. False when it cannot be done so: then it is made in one go.
    pub(crate) async fn make_in_pieces(
        &self,
        original: &Original<'_>,
        encode: &VideoEncode,
        others: &[Map],
        working: &Path,
        film: &Path,
        plan: &mut Plan,
    ) -> Result<bool> {
        let facts = original.facts;
        let Some(rate) = original.picture.frame_rate.filter(|r| (5.0..=130.0).contains(r)) else { return Ok(false) };
        let firsts = cuts(original.keys, facts.start_time, facts.duration, self.piece_length(PIECE));
        if firsts.is_empty() {
            return Ok(false);
        }
        // Between two pictures, so that rounding never moves one into the other piece.
        let edges: Vec<f64> = firsts.iter().map(|t| t - 0.25 / rate).collect();
        // ffmpeg counts the length of a piece from its first picture on, and the film may begin with sound alone.
        let begins = original.keys.first().map_or(0.0, |k| (k - facts.start_time).max(0.0));
        let job = |start: Option<f64>, length: Option<f64>, path: &Path| Job {
            input: original.path.to_path_buf(),
            start,
            length,
            maps: vec![Map::Video {
                index: original.picture.index,
                op: VideoOp::Encode(Box::new(encode.clone())),
                source: Box::new(original.picture.clone()),
            }],
            output: Output::File { path: path.to_path_buf(), container: Container::Mp4 },
        };
        let working_on = working.join(format!(".working.{}.{}.mp4", std::process::id(), facts::now()));
        let canonical_working = working.join(".working.mp4");
        let made_by = format!("{:?} {edges:?}", command::args(&job(None, None, &canonical_working)));
        // Unlink any stale temp files from an earlier crashed run so an orphaned ffmpeg cannot share our inode.
        for entry in std::fs::read_dir(working).map_err(io)?.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name == ".working.mp4" || (name.starts_with(".working.") && name.ends_with(".mp4")) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        if plan.made_by != made_by {
            for entry in std::fs::read_dir(working).map_err(io)?.flatten() {
                if entry.file_name().to_string_lossy().starts_with(".piece-") {
                    std::fs::remove_file(entry.path()).map_err(io)?;
                }
            }
            (plan.made_by, plan.worked) = (made_by, 0.0);
            plan.save(working).map_err(io)?;
        }
        let share = (1.0 - JOINING) / facts.duration;
        for n in 0..=edges.len() {
            let out = working.join(piece_name(n));
            if out.exists() {
                continue;
            }
            let from = n.checked_sub(1).map(|before| edges[before]);
            let begin = from.unwrap_or(0.0);
            let end = edges.get(n).copied().unwrap_or(facts.duration);
            let first = n.checked_sub(1).map_or(begins, |before| firsts[before]);
            let length = edges.get(n).map(|end| end - first);
            self.still_to_make((facts.duration - end).max(0.0));
            let args = command::args(&job(from, length, &working_on));
            let (worked, _) = self.run_step(true, &args, end - begin, (begin * share, (end - begin) * share)).await?;
            let made = facts::probe(&self.ffprobe(), &working_on).await?;
            // The last one may be shorter: a sound track may go on after the picture. A picture that is there twice or
            // missing would show in the others.
            if length.is_some_and(|l| (made.duration - l).abs() > 1.6 / rate) {
                tracing::warn!(
                    piece = n,
                    made = made.duration,
                    wanted = length,
                    "a piece of a version has another length"
                );
                return Ok(false);
            }
            std::fs::rename(&working_on, &out).map_err(io)?;
            plan.worked += worked.as_secs_f64();
            plan.save(working).map_err(io)?;
        }
        self.still_to_make(0.0);
        let Some(first) = self.first_picture(working, edges.len()).await? else { return Ok(false) };
        let mut list = String::from("ffconcat version 1.0\n");
        let mut begun = first;
        for n in 0..=edges.len() {
            list.push_str(&format!("file '{}'\n", piece_name(n)));
            if let Some(next) = firsts.get(n) {
                list.push_str(&format!("duration {:.6}\n", next - begun));
                begun = *next;
            }
        }
        let list_at = working.join(LIST);
        std::fs::write(&list_at, list).map_err(io)?;
        let joined = Map::Joined { list: list_at, offset: first, codec: encode.codec };
        let job = Job {
            input: original.path.to_path_buf(),
            start: None,
            length: None,
            maps: std::iter::once(joined).chain(others.iter().cloned()).collect(),
            output: Output::File { path: film.to_path_buf(), container: Container::Mp4 },
        };
        match self.run_step(true, &command::args(&job), facts.duration, (1.0 - JOINING, JOINING)).await {
            Ok((worked, _)) => plan.worked += worked.as_secs_f64(),
            Err(e @ (Error::Tool(_) | Error::Stopped | Error::Killed(_) | Error::Io(_))) => return Err(e),
            Err(e) => {
                tracing::warn!("the pieces of a version could not be joined, it is made in one go: {e}");
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// When the first piece shows its first picture. None when the pieces do not fit together: a player reads how
    /// to decode the film only once.
    async fn first_picture(&self, working: &Path, last: usize) -> Result<Option<f64>> {
        let mut first = None;
        let mut header = None;
        for n in 0..=last {
            let probe = tokio::process::Command::new(tools::ffprobe(&self.inner.settings))
                .args(["-v", "error", "-select_streams", "v:0", "-show_data_hash", "md5"])
                .args(["-show_entries", "stream=start_time,extradata_hash", "-of", "json"])
                .arg(working.join(piece_name(n)))
                .stdin(std::process::Stdio::null())
                .kill_on_drop(true)
                .output();
            let run = tokio::time::timeout(std::time::Duration::from_secs(90), probe)
                .await
                .map_err(|_| Error::Timeout)?
                .map_err(|e| Error::Tool(format!("ffprobe could not be started: {e}")))?;
            if let Some(how) = ar_db::ended::not_by_itself(&run.status) {
                return Err(Error::ended("ffprobe", &how));
            }
            let said: serde_json::Value = serde_json::from_slice(&run.stdout).unwrap_or_default();
            let stream = &said["streams"][0];
            let hash = stream["extradata_hash"].as_str().map(str::to_string);
            if hash.is_none() || *header.get_or_insert_with(|| hash.clone()) != hash {
                tracing::warn!(piece = n, "the pieces of a version do not fit together, it is made in one go");
                return Ok(None);
            }
            if n == 0 {
                first = stream["start_time"].as_str().and_then(|t| t.parse().ok());
            }
        }
        Ok(first)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_film_is_cut_at_keyframes_and_its_last_piece_is_not_tiny() {
        let keys: Vec<f64> = (0..300).map(|n| 1.0 + f64::from(n) * 4.0).collect();
        assert_eq!(cuts(&keys, 1.0, 1200.0, 300.0), [300.0, 600.0, 900.0]);
        assert_eq!(cuts(&keys, 0.0, 1200.0, 300.0), [301.0, 601.0, 901.0]);
        assert_eq!(cuts(&keys, 1.0, 640.0, 300.0), [300.0]);
        assert!(cuts(&keys, 1.0, 320.0, 300.0).is_empty() && cuts(&[], 0.0, 9000.0, 300.0).is_empty());
    }
}
