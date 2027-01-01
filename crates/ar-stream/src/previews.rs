//! Small pictures of a film for the bar while seeking: one every ten seconds, made at night from the film's
//! keyframes, or taken from the files other programs leave beside it. Kept as a small film of nothing but
//! keyframes, which an I-frame playlist can point into; the sheets for apps are made of it when one is asked for.

use std::collections::{HashSet, VecDeque};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Duration;

use ar_db::DbError;
use ar_db::rusqlite::{OptionalExtension, params};
use serde::Serialize;

use crate::facts::{MediaFacts, Stream};
use crate::picked::Picker;
use crate::{Error, Result, Streaming, command, facts, offline};

/// Seconds between two pictures.
const INTERVAL: f64 = 10.0;
const WIDTH: u32 = 320;
/// Pictures on a sheet, beside and below each other.
pub const COLUMNS: u32 = 10;
pub const ROWS: u32 = 10;
/// Pictures of another program that are farther apart than this are not used.
const FARTHEST: f64 = 15.0;
/// A film without an index has to be read whole. Larger ones are left alone.
const READ_WHOLE: i64 = 4_000_000_000;
/// Making the pictures of one film takes no longer, the time it stands still left out.
const LONGEST: Duration = Duration::from_secs(20 * 60);
/// Sheets nobody asked for are removed after this.
const SHEETS: Duration = Duration::from_secs(2 * 86_400);
/// How many films are chosen at once; which come first is worked out over the whole library.
const BATCH: i64 = 20;

/// The films whose turn it is, and those left out until the next night, as they were not there.
#[derive(Debug, Default)]
pub(crate) struct Queue {
    next: VecDeque<i64>,
    away: HashSet<i64>,
    tidied: Option<std::time::Instant>,
}

/// The pictures of a file, for a player.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Previews {
    /// Where the sheets are; `{n}` is the number of one.
    pub url: String,
    pub interval: f64,
    pub count: u32,
    pub width: u32,
    pub height: u32,
    pub columns: u32,
    pub rows: u32,
    /// The I-frame playlist; none for a download.
    pub playlist: Option<String>,
}

/// How far the pictures of a library are.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryPreviews {
    pub library_id: i64,
    pub on: bool,
    pub files: i64,
    pub done: i64,
    pub failed: i64,
    pub bytes: i64,
}

/// The pictures of a file as they are stored.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Stored {
    path: PathBuf,
    interval: f64,
    count: u32,
    pub width: u32,
    pub height: u32,
}

/// Where a picture lies in the stored file.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Piece {
    at: u64,
    bytes: u64,
}

/// The small film as it lies on the disk: its head, its pictures, and what the head says of them.
#[derive(Debug, Default)]
struct Pieces {
    head: u64,
    pictures: Vec<Piece>,
    codec: Option<String>,
    size: (u32, u32),
}

fn pieces(path: &Path) -> io::Result<Pieces> {
    let mut file = std::fs::File::open(path)?;
    let end = file.seek(SeekFrom::End(0))?;
    let (mut at, mut began, mut out) = (0, None, Pieces::default());
    while at + 8 <= end {
        file.seek(SeekFrom::Start(at))?;
        let mut b = [0u8; 8];
        file.read_exact(&mut b)?;
        let long = u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as u64;
        if long < 8 || at + long > end {
            break;
        }
        match &b[4..] {
            b"moov" => {
                let mut moov = vec![0; long as usize - 8];
                file.read_exact(&mut moov)?;
                let find = |name: &[u8], from: usize, long: usize| {
                    let at = moov.windows(4).position(|w| w == name)? + from;
                    moov.get(at..at + long)
                };
                let of = find(b"avcC", 5, 3);
                out.codec = of.map(|p| format!("avc1.{:02x}{:02x}{:02x}", p[0], p[1], p[2]));
                let number = |b: &[u8]| u16::from_be_bytes([b[0], b[1]]) as u32;
                out.size = find(b"avc1", 28, 4).map_or((0, 0), |b| (number(b), number(&b[2..])));
                out.head = at + long;
            }
            b"moof" => began = Some(at),
            b"mdat" => out.pictures.extend(began.take().map(|from| Piece { at: from, bytes: at + long - from })),
            _ => {}
        }
        at += long;
    }
    Ok(out)
}

/// The pictures of another program's index file: when each is shown, and where it lies.
fn bif_index(file: &mut (impl Read + Seek)) -> io::Result<Option<Vec<(f64, Piece)>>> {
    let end = file.seek(SeekFrom::End(0))?;
    file.seek(SeekFrom::Start(0))?;
    let mut head = [0u8; 64];
    if end < 64 || file.read_exact(&mut head).is_err() || head[..8] != [0x89, b'B', b'I', b'F', 13, 10, 26, 10] {
        return Ok(None);
    }
    let number = |at: usize| u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
    let count = number(12) as u64;
    let step = if number(16) == 0 { 1000 } else { number(16) } as f64 / 1000.0;
    if count == 0 || count > 200_000 || 64 + (count + 1) * 8 > end {
        return Ok(None);
    }
    let mut raw = vec![0; (count as usize + 1) * 8];
    file.read_exact(&mut raw)?;
    let words: Vec<u32> = raw.as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)).collect();
    let mut out = Vec::new();
    for pair in words.as_chunks::<2>().0.windows(2) {
        let ([time, from], [_, to]) = (pair[0], pair[1]);
        if to <= from || to as u64 > end || to - from > 10 << 20 {
            return Ok(None);
        }
        out.push((time as f64 * step, Piece { at: from as u64, bytes: (to - from) as u64 }));
    }
    Ok(out.windows(2).all(|w| w[0].0 < w[1].0).then_some(out))
}

/// Whether pictures at these times are those of a film this long.
fn fits(times: &[f64], duration: f64) -> bool {
    let (Some(first), Some(last)) = (times.first(), times.last()) else { return false };
    let apart = if times.len() > 1 { (last - first) / (times.len() - 1) as f64 } else { duration };
    let end = last + apart;
    apart <= FARTHEST && *first <= apart && *last <= duration + 1.0 && end >= duration * 0.97 - apart
}

/// Sheets another program made: the files in their order, and how many pictures are on each.
#[derive(Debug, Clone, PartialEq)]
struct Sheets {
    files: Vec<PathBuf>,
    columns: u32,
    rows: u32,
    interval: f64,
}

/// How far apart the pictures on so many sheets are. The program does not write it down: ten seconds, as it
/// does by itself, or the one other time that comes out right.
fn interval_of(sheets: usize, on_each: u32, duration: f64) -> Option<f64> {
    let fits = |interval: f64| {
        let pictures = duration / interval;
        let (most, least) = (sheets as f64 * on_each as f64, (sheets as f64 - 1.0) * on_each as f64);
        // A picture more or less at the end.
        pictures <= most + 1.0 && pictures > least - 1.0
    };
    if fits(INTERVAL) {
        return Some(INTERVAL);
    }
    let others: Vec<f64> = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 8.0, 12.0, 15.0].into_iter().filter(|i| fits(*i)).collect();
    if others.len() == 1 { Some(others[0]) } else { None }
}

/// Sheets beside the film, in a folder named for it: `320 - 10x10/0.jpg`.
fn sheets_beside(film: &Path, duration: f64) -> Option<Sheets> {
    let folder = film.with_extension("trickplay");
    let mut sizes: Vec<(u32, u32, u32, PathBuf)> = std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let (width, tiles) = name.split_once(" - ")?;
            let (columns, rows) = tiles.split_once('x')?;
            Some((width.trim().parse().ok()?, columns.parse().ok()?, rows.trim().parse().ok()?, e.path()))
        })
        .filter(|(width, columns, rows, _)| *width >= 160 && (1..=30).contains(columns) && (1..=30).contains(rows))
        .collect();
    // As wide as needed or a little more; else the widest.
    sizes.sort_by_key(|s| (s.0 < WIDTH, s.0.abs_diff(WIDTH)));
    let (_, columns, rows, folder) = sizes.into_iter().next()?;
    let files: Vec<PathBuf> = (0..).map(|n| folder.join(format!("{n}.jpg"))).take_while(|p| p.is_file()).collect();
    if files.is_empty() {
        return None;
    }
    let interval = interval_of(files.len(), columns * rows, duration)?;
    Some(Sheets { files, columns, rows, interval })
}

/// How the pictures of a film are come by.
enum Way {
    /// Single keyframes, from the places the film's index names.
    Index,
    /// The whole film, for one that has no index.
    Whole,
    Bif(PathBuf),
    Trickplay(Sheets),
}

impl Way {
    fn name(&self) -> &'static str {
        match self {
            Way::Index => "index",
            Way::Whole => "whole",
            Way::Bif(_) => "bif",
            Way::Trickplay(_) => "trickplay",
        }
    }
}

/// What ffmpeg gets for one way, up to where the pictures are kept.
fn arguments(way: &Way, film: &Path, source: &Stream, tone: Option<&str>, count: u32) -> Vec<String> {
    let text = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let mut a = text(&["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-threads", "2"]);
    let mut filters = Vec::new();
    match way {
        Way::Index => a.extend(text(&["-f", "matroska", "-i", "pipe:0", "-map", "0:v:0"])),
        Way::Whole => {
            // The order of H.264 goes wrong when it sees nothing but keyframes of open groups.
            let skip = if source.codec == "h264" { "noref" } else { "nokey" };
            a.extend(text(&[
                "-skip_frame",
                skip,
                "-i",
                &film.to_string_lossy(),
                "-map",
                &format!("0:{}", source.index),
            ]));
        }
        Way::Bif(_) => {
            let rate = format!("1/{INTERVAL}");
            a.extend(text(&[
                "-f",
                "image2pipe",
                "-c:v",
                "mjpeg",
                "-framerate",
                &rate,
                "-i",
                "pipe:0",
                "-map",
                "0:v:0",
            ]));
        }
        Way::Trickplay(s) => {
            let rate = format!("1000/{}", (s.interval * 1000.0) as u64 * u64::from(s.columns * s.rows));
            a.extend(text(&[
                "-f",
                "image2pipe",
                "-c:v",
                "mjpeg",
                "-framerate",
                &rate,
                "-i",
                "pipe:0",
                "-map",
                "0:v:0",
            ]));
            filters.push(format!("untile={}x{}", s.columns, s.rows));
        }
    }
    filters.push(format!("fps=1/{INTERVAL}:start_time=0:eof_action=pass"));
    // As wide as said, in the shape the film is shown in; one that is higher than wide is as high as that.
    let half = WIDTH / 2;
    filters.push(format!(
        "scale=w='if(gte(dar,1),{WIDTH},2*round({half}*dar))':h='if(gte(dar,1),2*round({half}/dar),{WIDTH})':flags=area"
    ));
    match tone.filter(|_| matches!(way, Way::Index | Way::Whole)) {
        Some(tone) => filters.push(tone.into()),
        None => filters.push("scale=out_range=tv:out_color_matrix=bt709,format=yuv420p".into()),
    }
    // The last picture stands for what follows it.
    filters.push("setsar=1,tpad=stop=-1:stop_mode=clone".into());
    a.extend(["-an".into(), "-sn".into(), "-dn".into(), "-vf".into(), filters.join(",")]);
    a.extend(text(&["-frames:v", &count.to_string(), "-c:v", "libx264", "-preset", "veryfast", "-crf", "28"]));
    a.extend(text(&["-g", "1", "-bf", "0", "-video_track_timescale", "1000", "-map_metadata", "-1"]));
    a.extend(text(&["-movflags", "frag_every_frame+empty_moov+default_base_moof", "-f", "mp4"]));
    a
}

/// What ffmpeg reads: the film's keyframes, or another program's pictures. Says how many of `count` there were.
fn feed(way: &Way, film: &Path, count: u32, out: &mut impl Write) -> io::Result<usize> {
    match way {
        Way::Whole => Ok(count as usize),
        Way::Index => match Picker::open(film) {
            Some(picker) => picker.write(count as usize, INTERVAL, out),
            None => Ok(0),
        },
        Way::Bif(path) => {
            let mut file = io::BufReader::new(std::fs::File::open(path)?);
            let Some(index) = bif_index(&mut file)? else { return Ok(0) };
            let mut at = 0;
            for n in 0..count {
                let wanted = n as f64 * INTERVAL;
                while at + 1 < index.len() && (index[at + 1].0 - wanted).abs() <= (index[at].0 - wanted).abs() {
                    at += 1;
                }
                let piece = index[at].1;
                file.seek(SeekFrom::Start(piece.at))?;
                let mut picture = vec![0; piece.bytes as usize];
                file.read_exact(&mut picture)?;
                out.write_all(&picture)?;
            }
            Ok(count as usize)
        }
        Way::Trickplay(sheets) => {
            for path in &sheets.files {
                out.write_all(&std::fs::read(path)?)?;
            }
            Ok(count as usize)
        }
    }
}

impl Streaming {
    // ----- for players -------------------------------------------------------------------------

    fn previews_dir(&self) -> PathBuf {
        self.inner.data_dir.join("previews")
    }

    fn preview_path(&self, file: i64, stamp: (i64, i64)) -> PathBuf {
        self.previews_dir().join(format!("{file}-{}-{}.mp4", stamp.0, stamp.1))
    }

    /// The pictures of a file, or of the original of a version, when they are there.
    pub(crate) fn stored_previews(&self, file: i64) -> Option<Stored> {
        let original = self.original_of(file)?;
        let conn = self.db().read().ok()?;
        // Only those of the film as it is now: another file may have come in its place.
        let sql = "SELECT p.size_bytes, p.modified_at, p.interval, p.count, p.width, p.height
                     FROM preview p JOIN media_facts x ON x.media_file_id = p.media_file_id
                      AND x.size_bytes = p.size_bytes AND x.modified_at = p.modified_at
                    WHERE p.media_file_id = ?1 AND p.state = 'done'";
        let stored = conn
            .query_row(sql, [original], |r| {
                let path = self.preview_path(original, (r.get(0)?, r.get(1)?));
                Ok(Stored { path, interval: r.get(2)?, count: r.get(3)?, width: r.get(4)?, height: r.get(5)? })
            })
            .optional()
            .ok()??;
        (stored.count > 0 && stored.path.is_file()).then_some(stored)
    }

    /// What a player is told of the pictures of a file. `base`: the address they are under.
    pub fn previews(&self, file: i64, base: &str, playlist: bool) -> Option<Previews> {
        let stored = self.stored_previews(file)?;
        Some(Previews {
            url: format!("{base}/previews/{{n}}.jpg"),
            interval: stored.interval,
            count: stored.count,
            width: stored.width,
            height: stored.height,
            columns: COLUMNS,
            rows: ROWS,
            playlist: playlist.then(|| format!("{base}/previews/index.m3u8")),
        })
    }

    /// The film of nothing but keyframes the playlist points into.
    pub fn preview_film(&self, file: i64) -> Option<PathBuf> {
        self.stored_previews(file).map(|s| s.path)
    }

    /// The I-frame playlist: one picture after another, each a stretch of the small film.
    pub fn preview_playlist(&self, file: i64) -> Result<String> {
        let stored = self.stored_previews(file).ok_or(Error::NotFound)?;
        let film = pieces(&stored.path).map_err(|e| Error::Io(e.to_string()))?;
        let mut out = format!(
            "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:{}\n#EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-I-FRAMES-ONLY\n#EXT-X-MAP:URI=\"pictures.mp4\",BYTERANGE=\"{}@0\"\n",
            stored.interval.ceil() as u64,
            film.head
        );
        for p in film.pictures {
            out.push_str(&format!(
                "#EXTINF:{:.3},\n#EXT-X-BYTERANGE:{}@{}\npictures.mp4\n",
                stored.interval, p.bytes, p.at
            ));
        }
        out.push_str("#EXT-X-ENDLIST\n");
        Ok(out)
    }

    /// The line of a master playlist that names the pictures.
    pub(crate) fn preview_line(&self, file: i64) -> Option<String> {
        let stored = self.stored_previews(file)?;
        let cached = self.inner.preview_heads.lock().unwrap_or_else(|p| p.into_inner()).get(&stored.path).cloned();
        let (codec, largest) = match cached {
            Some(pair) => pair,
            None => {
                let film = pieces(&stored.path).ok()?;
                let largest = film.pictures.iter().map(|p| p.bytes).max()?;
                let codec = film.codec?;
                let mut heads = self.inner.preview_heads.lock().unwrap_or_else(|p| p.into_inner());
                if heads.len() >= 1024 {
                    heads.clear();
                }
                heads.insert(stored.path.clone(), (codec.clone(), largest));
                (codec, largest)
            }
        };
        let bandwidth = (largest as f64 * 8.0 / stored.interval).ceil() as u64;
        Some(format!(
            "#EXT-X-I-FRAME-STREAM-INF:BANDWIDTH={bandwidth},CODECS=\"{codec}\",RESOLUTION={}x{},URI=\"previews/index.m3u8\"\n",
            stored.width, stored.height
        ))
    }

    fn sheets_dir(&self) -> PathBuf {
        self.cache_dir().join("previews")
    }

    /// A sheet with many pictures. All of a film are made when the first is asked for.
    pub async fn preview_sheet(&self, file: i64, number: u32) -> Result<PathBuf> {
        let stored = self.stored_previews(file).ok_or(Error::NotFound)?;
        if number >= stored.count.div_ceil(COLUMNS * ROWS) {
            return Err(Error::NotFound);
        }
        let name = stored.path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let folder = self.sheets_dir().join(&name);
        let sheet = folder.join(format!("{number}.jpg"));
        let used = || {
            if let Ok(f) = std::fs::File::open(&folder) {
                let _ = f.set_modified(std::time::SystemTime::now());
            }
            Ok(sheet.clone())
        };
        if sheet.is_file() {
            return used();
        }
        let _one = self.inner.sheets.lock().await;
        if sheet.is_file() {
            return used();
        }
        let making = self.sheets_dir().join(format!(".{name}"));
        let failed = |e: io::Error| Error::Io(e.to_string());
        let _ = std::fs::remove_dir_all(&making);
        std::fs::create_dir_all(&making).map_err(failed)?;
        let tiles = format!("tile={COLUMNS}x{ROWS}");
        let mut command = tokio::process::Command::new(self.ffmpeg());
        command
            .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-i"])
            .arg(&stored.path)
            .args(["-vf", &tiles, "-fps_mode", "passthrough", "-q:v", "5", "-start_number", "0"])
            .arg(making.join("%d.jpg"))
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        let run = tokio::time::timeout(Duration::from_secs(60), command.output()).await;
        let run = run.map_err(|_| Error::Timeout)?.map_err(|e| Error::Tool(e.to_string()))?;
        if !run.status.success() {
            let _ = std::fs::remove_dir_all(&making);
            return Err(Error::Ffmpeg(String::from_utf8_lossy(&run.stderr).trim().to_string()));
        }
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::rename(&making, &folder).map_err(failed)?;
        if sheet.is_file() { Ok(sheet) } else { Err(Error::NotFound) }
    }

    /// Remove sheets nobody asked for in a while.
    pub(crate) fn drop_old_sheets(&self) {
        for entry in std::fs::read_dir(self.sheets_dir()).into_iter().flatten().flatten() {
            let old = entry.metadata().and_then(|m| m.modified()).ok().and_then(|m| m.elapsed().ok());
            if old.is_some_and(|age| age > SHEETS) {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }

    // ----- by night ----------------------------------------------------------------------------

    /// What making pictures waits for now: `playback`, `download`, `space`, `night`, or nothing.
    pub fn previews_wait_for(&self) -> Option<&'static str> {
        if let Some(why) = self.watched_or_preparing() {
            return Some(why);
        }
        if !self.room_for_previews() {
            return Some("space");
        }
        (!self.is_night_now()).then_some("night")
    }

    fn preview_queue(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.inner.previews.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn room_for_previews(&self) -> bool {
        let dir = self.previews_dir();
        let _ = std::fs::create_dir_all(&dir);
        // A disk that cannot be measured is not seen as full.
        fs4::available_space(&dir).unwrap_or(u64::MAX) > self.reserve()
    }

    /// Make the pictures of the next film, when it is night and nobody watches. True when something was done.
    pub async fn picture_next(&self) -> Result<bool> {
        if !self.enabled() || self.previews_wait_for().is_some() {
            return Ok(false);
        }
        self.picture_now().await
    }

    /// The same at any time of the day.
    #[doc(hidden)]
    pub async fn picture_now(&self) -> Result<bool> {
        let next = loop {
            let known = self.preview_queue().next.pop_front();
            match known {
                Some(file) if self.lacks_previews(file)? => break Some(file),
                Some(_) => continue,
                None => {
                    let away = self.preview_queue().away.clone();
                    let mut files = self.files_to_picture(BATCH + away.len() as i64)?;
                    files.retain(|f| !away.contains(f));
                    if files.is_empty() {
                        break None;
                    }
                    self.preview_queue().next.extend(files);
                }
            }
        };
        let Some(file) = next else { return Ok(false) };
        // A disk may be off for a night: that is not kept.
        let Some((path, _)) = self.locate(file).filter(|(path, _)| path.is_file()) else {
            self.preview_queue().away.insert(file);
            return Ok(true);
        };
        let (facts, _, stamp) = match self.facts_for(file, &path).await {
            Ok(found) => found,
            Err(e) if self.passes("pictures", file, &e) => return Err(e),
            Err(e) => {
                self.keep_previews(file, None, Err(e.to_string()))?;
                return Ok(true);
            }
        };
        let started = std::time::Instant::now();
        match self.make_previews(file, &path, &facts, stamp).await {
            Ok((made, how)) => {
                tracing::debug!(file, how, count = made.count, took = ?started.elapsed(), "made the pictures of a movie for its bar");
                self.keep_previews(file, Some(stamp), Ok((made, how)))?;
            }
            // Not the fault of the film.
            Err(e) if self.passes("pictures", file, &e) => return Err(e),
            Err(e) => {
                tracing::info!(file, "no pictures could be made for the bar of a movie: {e}");
                self.keep_previews(file, Some(stamp), Err(e.to_string()))?;
            }
        }
        Ok(true)
    }

    async fn make_previews(
        &self,
        file: i64,
        path: &Path,
        facts: &MediaFacts,
        stamp: (i64, i64),
    ) -> Result<(Stored, &'static str)> {
        let source = facts.video().ok_or_else(|| Error::Unreadable("it has no picture".into()))?.clone();
        if !facts.duration.is_finite() || facts.duration < 1.0 || facts.duration > 100.0 * 3600.0 {
            return Err(Error::Unreadable("it does not say how long it is".into()));
        }
        // None for a last second alone.
        let count = ((facts.duration - 1.0) / INTERVAL).ceil().max(1.0) as u32;
        let (film, duration) = (path.to_path_buf(), facts.duration);
        let mut ways = tokio::task::spawn_blocking(move || {
            let mut ways = Vec::new();
            let stem = film.with_extension("");
            for end in [".bif", "-320-10.bif"] {
                let beside = PathBuf::from(format!("{}{end}", stem.to_string_lossy()));
                let index =
                    std::fs::File::open(&beside).ok().and_then(|f| bif_index(&mut io::BufReader::new(f)).ok()?);
                if index.is_some_and(|i| fits(&i.iter().map(|p| p.0).collect::<Vec<_>>(), duration)) {
                    ways.push(Way::Bif(beside));
                }
            }
            ways.extend(sheets_beside(&film, duration).map(Way::Trickplay));
            ways
        })
        .await
        .map_err(|e| Error::Io(e.to_string()))?;
        ways.push(Way::Index);
        if stamp.0 <= READ_WHOLE {
            ways.push(Way::Whole);
        }
        let tone = match source.hdr_base() {
            Some(base) if base != "sdr" => {
                self.ensure_capabilities().await;
                let how = self.capabilities().map_or(command::ToneMap::Basic, |c| c.software_tone_map());
                Some(command::tone_map_small(how, base))
            }
            _ => None,
        };
        std::fs::create_dir_all(self.previews_dir()).map_err(|e| Error::Io(e.to_string()))?;
        let working = self.previews_dir().join(format!(".making-{}-{}.mp4", std::process::id(), facts::now()));
        let mut left = LONGEST;
        let mut why = Error::Unreadable("it has no index, and is too large to be read whole".into());
        for way in ways {
            let name = way.name();
            let mut args = arguments(&way, path, &source, tone.as_deref(), count);
            args.push(working.to_string_lossy().into_owned());
            match self.run_way(way, path, &args, count, &mut left).await {
                Ok(true) => {}
                Ok(false) => continue,
                Err(e @ (Error::Tool(_) | Error::Timeout | Error::Stopped | Error::Killed(_))) => return Err(e),
                Err(e) => {
                    why = e;
                    continue;
                }
            }
            let made = pieces(&working).map_err(|e| Error::Io(e.to_string()))?;
            if made.pictures.len() as u32 != count {
                why = Error::Unreadable(format!("{} pictures of {count} came", made.pictures.len()));
                continue;
            }
            let (width, height) = made.size;
            let kept = Stored { path: self.preview_path(file, stamp), interval: INTERVAL, count, width, height };
            std::fs::rename(&working, &kept.path).map_err(|e| Error::Io(e.to_string()))?;
            return Ok((kept, name));
        }
        let _ = std::fs::remove_file(&working);
        Err(why)
    }

    /// One way of coming by the pictures. False when there were too few of them.
    async fn run_way(&self, way: Way, film: &Path, args: &[String], count: u32, left: &mut Duration) -> Result<bool> {
        let aside = || self.watched_or_preparing().is_some();
        if matches!(way, Way::Whole) {
            offline::run_ffmpeg(&self.ffmpeg(), args, left, &aside, &Default::default(), self.stop_flag()).await?;
            return Ok(true);
        }
        let film = film.to_path_buf();
        let (mut pipe, source) = offline::pipe();
        let feeder = tokio::task::spawn_blocking(move || {
            let found = feed(&way, &film, count, &mut pipe)?;
            pipe.flush()?;
            Ok::<_, io::Error>(found)
        });
        let run =
            offline::run_fed(&self.ffmpeg(), args, left, &aside, &Default::default(), Some(source), self.stop_flag())
                .await;
        let found = feeder.await.map_err(|e| Error::Io(e.to_string()))?;
        match (run, found) {
            // Pictures at a few places may be damaged; the one before stands for them.
            (Ok(_), Ok(found)) => Ok(found * 10 >= count as usize * 9),
            // It had all it needs before the end.
            (Ok(_), Err(e)) if e.kind() == io::ErrorKind::BrokenPipe => Ok(true),
            (Err(e @ (Error::Tool(_) | Error::Timeout | Error::Stopped | Error::Killed(_))), _) => Err(e),
            (_, Ok(0)) => Ok(false),
            (Err(e), _) => Err(e),
            (Ok(_), Err(e)) => Err(Error::Unreadable(e.to_string())),
        }
    }

    fn keep_previews(
        &self,
        file: i64,
        stamp: Option<(i64, i64)>,
        made: std::result::Result<(Stored, &'static str), String>,
    ) -> Result<()> {
        // Of a file that is not there the stamp of its facts, so that it is not looked at every night.
        let stamp = match stamp {
            Some(stamp) => stamp,
            None => {
                let sql = "SELECT size_bytes, modified_at FROM media_facts WHERE media_file_id = ?1";
                let conn = self.db().read()?;
                conn.query_row(sql, [file], |r| Ok((r.get(0)?, r.get(1)?)))
                    .optional()
                    .map_err(DbError::from)?
                    .unwrap_or_default()
            }
        };
        let (state, stored, source, error) = match made {
            Ok((stored, source)) => ("done", Some(stored), Some(source), None),
            Err(error) => ("failed", None, None, Some(error)),
        };
        let bytes = stored.as_ref().and_then(|s| std::fs::metadata(&s.path).ok()).map_or(0, |m| m.len() as i64);
        let of = |get: fn(&Stored) -> u32| stored.as_ref().map_or(0, get);
        self.db()
            .write()
            .execute(
                "INSERT OR REPLACE INTO preview (media_file_id, size_bytes, modified_at, state, interval, count, width,
                    height, bytes, source, error, made_at)
                 SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12 WHERE EXISTS (SELECT 1 FROM media_file WHERE id = ?1)",
                params![
                    file,
                    stamp.0,
                    stamp.1,
                    state,
                    stored.as_ref().map_or(0.0, |s| s.interval),
                    of(|s| s.count),
                    of(|s| s.width),
                    of(|s| s.height),
                    bytes,
                    source,
                    error,
                    facts::now()
                ],
            )
            .map_err(DbError::from)?;
        Ok(())
    }

    fn lacks_previews(&self, file: i64) -> Result<bool> {
        let conn = self.db().read()?;
        let sql = format!("SELECT EXISTS (SELECT 1 FROM {LACKING_FROM} WHERE {LACKING_WHERE} AND f.id = ?1)");
        Ok(conn.query_row(&sql, [file], |r| r.get(0)).map_err(DbError::from)?)
    }

    /// The films without pictures that come first: what somebody is in the middle of and what came in the last
    /// two weeks, then what follows in the titles that are watched most, then the rest, the newest first.
    #[doc(hidden)]
    pub fn files_to_picture(&self, limit: i64) -> Result<Vec<i64>> {
        let conn = self.db().read()?;
        let sql = format!(
            "WITH begun AS (SELECT DISTINCT item_id FROM play_position
                             WHERE position >= 1 AND updated_at > ?1 - 90 * 86400),
                  watched AS (SELECT title_id, count(*) AS plays FROM play
                               WHERE title_id IS NOT NULL AND started_at > ?1 - 90 * 86400 GROUP BY title_id),
                  seen AS (SELECT DISTINCT item_id FROM watch_state)
             SELECT f.id FROM {LACKING_FROM}
               LEFT JOIN begun b ON b.item_id = i.id LEFT JOIN watched w ON w.title_id = i.title_id
               LEFT JOIN seen s ON s.item_id = i.id
              WHERE {LACKING_WHERE}
              ORDER BY CASE WHEN b.item_id IS NOT NULL OR f.added_at > ?1 - 14 * 86400 THEN 0
                            WHEN w.plays > 0 AND s.item_id IS NULL THEN 1 ELSE 2 END,
                       CASE WHEN b.item_id IS NULL AND f.added_at <= ?1 - 14 * 86400 AND s.item_id IS NULL
                            THEN w.plays END DESC,
                       f.added_at DESC, f.id DESC
              LIMIT ?2"
        );
        let mut stmt = conn.prepare(&sql).map_err(DbError::from)?;
        let rows = stmt.query_map([facts::now(), limit], |r| r.get(0)).map_err(DbError::from)?;
        Ok(rows.collect::<ar_db::rusqlite::Result<_>>().map_err(DbError::from)?)
    }

    // ----- for the admin -----------------------------------------------------------------------

    /// How far the pictures are, library by library.
    pub fn preview_counts(&self) -> Result<Vec<LibraryPreviews>> {
        let conn = self.db().read()?;
        let mut stmt = conn
            .prepare(
                "SELECT l.id, l.previews, count(i.id), count(CASE WHEN i.id IS NOT NULL AND p.state = 'done' THEN 1 END),
                        count(CASE WHEN i.id IS NOT NULL AND p.state = 'failed' THEN 1 END), coalesce(sum(p.bytes), 0)
                   FROM library l
                   LEFT JOIN media_file f ON f.library_id = l.id AND f.deleted_at IS NULL
                   LEFT JOIN item i ON i.id = f.item_id AND i.kind IN ('movie', 'episode')
                   LEFT JOIN preview p ON p.media_file_id = f.id
                  WHERE l.kind <> 'music' GROUP BY l.id ORDER BY l.id",
            )
            .map_err(DbError::from)?;
        let rows = stmt
            .query_map([], |r| {
                let on = r.get(1)?;
                Ok(LibraryPreviews {
                    library_id: r.get(0)?,
                    on,
                    files: r.get(2)?,
                    done: r.get(3)?,
                    failed: r.get(4)?,
                    bytes: r.get(5)?,
                })
            })
            .map_err(DbError::from)?;
        Ok(rows.collect::<ar_db::rusqlite::Result<_>>().map_err(DbError::from)?)
    }

    /// Make pictures for a library, or not any more: then those it has are removed.
    pub fn set_library_previews(&self, library: i64, on: bool) -> Result<()> {
        {
            let conn = self.db().write();
            let sql = "UPDATE library SET previews = ?2 WHERE id = ?1 AND kind <> 'music'";
            if conn.execute(sql, params![library, on]).map_err(DbError::from)? == 0 {
                return Err(Error::NotFound);
            }
            if !on {
                let sql =
                    "DELETE FROM preview WHERE media_file_id IN (SELECT id FROM media_file WHERE library_id = ?1)";
                conn.execute(sql, [library]).map_err(DbError::from)?;
            }
        }
        self.preview_queue().next.clear();
        self.tidy_previews()
    }

    /// Remove the pictures of films that are gone, replaced, or in a library that has none any more.
    pub fn tidy_previews(&self) -> Result<()> {
        let mut known = HashSet::new();
        {
            let conn = self.db().read()?;
            let sql = "SELECT p.media_file_id, p.size_bytes, p.modified_at FROM preview p
                         JOIN media_file f ON f.id = p.media_file_id AND f.deleted_at IS NULL
                         JOIN library l ON l.id = f.library_id AND l.previews = 1 WHERE p.state = 'done'";
            let mut stmt = conn.prepare(sql).map_err(DbError::from)?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?)))).map_err(DbError::from)?;
            for row in rows {
                let (file, stamp) = row.map_err(DbError::from)?;
                known.insert(self.preview_path(file, stamp));
            }
        }
        // What was made in the last minutes may not be written down yet.
        let young = |path: &Path| {
            let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();
            modified.and_then(|m| m.elapsed().ok()).is_none_or(|age| age < Duration::from_secs(300))
        };
        for entry in std::fs::read_dir(self.previews_dir()).into_iter().flatten().flatten() {
            let path = entry.path();
            let ours = path.extension().is_some_and(|e| e == "mp4");
            let off = || {
                // Of a library that was switched off a moment ago they go at once.
                let name = entry.file_name().to_string_lossy().into_owned();
                let file: Option<i64> = name.split('-').next().and_then(|n| n.parse().ok());
                file.is_some_and(|f| self.previews_off(f))
            };
            if ours && !known.contains(&path) && (!young(&path) || off()) {
                let _ = std::fs::remove_file(&path);
                if let Some(stem) = path.file_stem() {
                    let _ = std::fs::remove_dir_all(self.sheets_dir().join(stem));
                }
            }
        }
        Ok(())
    }

    fn previews_off(&self, file: i64) -> bool {
        let sql = "SELECT l.previews = 0 FROM media_file f JOIN library l ON l.id = f.library_id WHERE f.id = ?1";
        self.db().read().ok().and_then(|c| c.query_row(sql, [file], |r| r.get(0)).ok()).unwrap_or(false)
    }

    // ----- the night ---------------------------------------------------------------------------

    /// The quiet work of the night, one file at a time: an episode is listened to for its opening, then a film
    /// gets its pictures, in turn. Kept versions, which take hours each, are made at all other times, and at
    /// night when neither of the two has anything left to do. True when something was done.
    pub async fn night_work(&self) -> Result<bool> {
        if !self.is_night_now() || self.watched_or_preparing().is_some() {
            self.inner.night_work.store(false, Ordering::Relaxed);
            return Ok(false);
        }
        // Before the look: a version that is being made stands still meanwhile.
        self.inner.night_work.store(true, Ordering::Relaxed);
        let first = {
            let mut queue = self.preview_queue();
            let first = queue.tidied.is_none_or(|at| at.elapsed() > Duration::from_secs(12 * 3600));
            if first {
                *queue = Queue { tidied: Some(std::time::Instant::now()), ..Default::default() };
            }
            first
        };
        if first {
            self.tidy_previews()?;
        }
        let listened = self.listen_to_next().await;
        let pictured = self.picture_next().await;
        let done = matches!(listened, Ok(true)) || matches!(pictured, Ok(true));
        self.inner.night_work.store(done, Ordering::Relaxed);
        listened?;
        pictured?;
        Ok(done)
    }
}

/// A film that has facts and no pictures of it as it is now, in a library that has them.
const LACKING_FROM: &str = "media_file f JOIN item i ON i.id = f.item_id AND i.kind IN ('movie', 'episode')
    JOIN library l ON l.id = f.library_id AND l.previews = 1
    JOIN media_facts x ON x.media_file_id = f.id AND x.facts IS NOT NULL
    LEFT JOIN preview p ON p.media_file_id = f.id";
const LACKING_WHERE: &str = "f.deleted_at IS NULL
    AND (p.media_file_id IS NULL OR p.size_bytes <> x.size_bytes OR p.modified_at <> x.modified_at)";
