//! What the files of a post are, told by how they begin. Many posts give their files no ending, or a wrong one: then
//! the first article says whether the post can be used at all, and the whole file gets a name that goes with it.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::fetch::is_extra_file;
use crate::nzb::safe_file_name;
use crate::rarpeek;

/// What a file is, by its first bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A video, with the ending it should have.
    Video(&'static str),
    Audio,
    Rar,
    SevenZip,
    Zip,
    Par2,
    /// The image of a disc.
    Disc,
    Unknown,
}

const VIDEO: &[&str] =
    &["mkv", "mp4", "m4v", "avi", "mov", "wmv", "ts", "m2ts", "webm", "mpg", "mpeg", "vob", "flv", "ogm"];
const AUDIO: &[&str] = &["flac", "mp3", "m4a", "ogg", "opus", "wav", "ape", "wv", "alac", "aac", "wma", "aiff", "dsf"];
const OTHER: &[&str] = &["rar", "7z", "zip", "par2", "iso", "img", "srt", "ass", "ssa", "sub", "idx", "sup", "cue"];
/// A video that is smaller is a sample or an extra.
const SMALL_VIDEO: u64 = 15 * 1024 * 1024;

/// What the first bytes of a file say. The start of a disc image says so only after 32 KB.
pub fn kind_of(bytes: &[u8]) -> Kind {
    let at = |place: usize, mark: &[u8]| bytes.get(place..place + mark.len()) == Some(mark);
    let stream = |first: usize, step: usize| (0..4).all(|n| bytes.get(first + n * step) == Some(&0x47));
    if at(0, &[0x1a, 0x45, 0xdf, 0xa3]) {
        let head = &bytes[..bytes.len().min(64)];
        return Kind::Video(if head.windows(4).any(|w| w == b"webm") { "webm" } else { "mkv" });
    }
    if at(0, b"Rar!\x1a\x07") {
        Kind::Rar
    } else if at(0, &[0x37, 0x7a, 0xbc, 0xaf, 0x27, 0x1c]) {
        Kind::SevenZip
    } else if at(0, b"PK\x03\x04") {
        Kind::Zip
    } else if at(0, b"PAR2\0PKT") {
        Kind::Par2
    } else if at(4, b"ftypM4A") || at(4, b"ftypM4B") {
        Kind::Audio
    } else if at(4, b"ftypqt") {
        Kind::Video("mov")
    } else if at(4, b"ftyp") {
        Kind::Video("mp4")
    } else if at(0, b"RIFF") && at(8, b"AVI ") {
        Kind::Video("avi")
    } else if at(0, &[0x30, 0x26, 0xb2, 0x75, 0x8e, 0x66, 0xcf, 0x11]) {
        Kind::Video("wmv")
    } else if at(0, &[0, 0, 1, 0xba]) || at(0, &[0, 0, 1, 0xb3]) {
        Kind::Video("mpg")
    } else if stream(0, 188) {
        Kind::Video("ts")
    } else if stream(4, 192) {
        Kind::Video("m2ts")
    } else if at(0x8001, b"CD001") {
        Kind::Disc
    } else if [&b"fLaC"[..], b"ID3", b"OggS", b"RIFF", b"MAC ", b"wvpk", b"FORM", b"DSD "].iter().any(|m| at(0, m))
        || matches!(bytes, [0xff, second, ..] if second & 0xe0 == 0xe0)
    {
        Kind::Audio
    } else {
        Kind::Unknown
    }
}

fn beginning(path: &Path, bytes: u64) -> Vec<u8> {
    let mut begins = Vec::new();
    if let Ok(file) = File::open(path) {
        let _ = file.take(bytes).read_to_end(&mut begins);
    }
    begins
}

/// The same for a file on disk.
pub fn kind_of_file(path: &Path) -> Kind {
    kind_of(&beginning(path, 40_000))
}

fn ending(name: &str) -> Option<String> {
    name.rsplit_once('.').map(|(_, end)| end.to_ascii_lowercase())
}

fn is_video(name: &str) -> bool {
    !ar_db::names::is_of_a_mac(name) && ending(name).is_some_and(|end| VIDEO.contains(&end.as_str()))
}

/// Whether the ending of a name says what the file is. "x.part01" and "x.001" do not.
fn says_what_it_is(name: &str) -> bool {
    let Some(end) = ending(name) else { return false };
    let numbered = |first: &[char]| end.len() == 3 && end.starts_with(first) && end[1..].parse::<u32>().is_ok();
    let lower = name.to_ascii_lowercase();
    let part_of = |kind: &str| end.parse::<u32>().is_ok() && lower.trim_end_matches(&end).ends_with(kind);
    [VIDEO, AUDIO, OTHER].iter().any(|list| list.contains(&end.as_str()))
        || is_extra_file(name)
        || numbered(&['r', 's'])
        || part_of(".7z.")
        || part_of(".zip.")
}

fn is_archive(name: &str) -> bool {
    says_what_it_is(name)
        && !is_extra_file(name)
        && ending(name).is_some_and(|end| {
            !VIDEO.contains(&end.as_str()) && !AUDIO.contains(&end.as_str()) && !OTHER[3..].contains(&end.as_str())
        })
}

/// The name without an ending that says what it is.
fn stem(name: &str) -> &str {
    if says_what_it_is(name) { name.rsplit_once('.').map_or(name, |(stem, _)| stem) } else { name }
}

/// "Made Up.part07" is part 7 of "Made Up": a name that ends in a number, and what comes before it.
fn numbered(name: &str) -> Option<(&str, u64)> {
    let before = name.trim_end_matches(|c: char| c.is_ascii_digit());
    let number = name[before.len()..].parse().ok()?;
    let separator = ['.', '-', '_', ' '];
    let word = ["part", "vol"].iter().find_map(|word| {
        let at = before.len().checked_sub(word.len())?;
        before.get(at..)?.eq_ignore_ascii_case(word).then(|| &before[..at])
    });
    let stem = word.unwrap_or(before);
    (stem.ends_with(separator) || word.is_some()).then(|| (stem.trim_end_matches(separator), number))
}

/// Whether a name says which episode it is.
pub fn tells_episode(name: &str) -> bool {
    let name = stem(name);
    match ar_parser::parse_episode(name) {
        Some(parsed) => !parsed.full_season && !parsed.episodes.is_empty(),
        None => ar_parser::parse_anime(name).is_some_and(|parsed| !parsed.episodes.is_empty()),
    }
}

/// The title a Matroska file gives itself, from its beginning.
pub fn matroska_title(bytes: &[u8]) -> Option<String> {
    const SEGMENT: u32 = 0x1853_8067;
    const INFO: u32 = 0x1549_a966;
    const TITLE: u32 = 0x7ba9;
    // An element: what it is, where its data is, and how long that is (none: to the end).
    fn element(bytes: &[u8], at: usize) -> Option<(u32, usize, Option<u64>)> {
        let first = *bytes.get(at)?;
        let width = first.leading_zeros() as usize + 1;
        let id = bytes.get(at..at + width).filter(|_| width <= 4)?;
        let id = id.iter().fold(0u32, |all, b| all << 8 | u32::from(*b));
        let at = at + width;
        let first = *bytes.get(at)?;
        let width = first.leading_zeros() as usize + 1;
        let size = bytes.get(at..at + width).filter(|_| width <= 8)?;
        let mask = if width == 8 { 0 } else { 0xffu8 >> width };
        let size = size[1..].iter().fold(u64::from(first & mask), |all, b| all << 8 | u64::from(*b));
        let unknown = size == (1u64 << (7 * width)) - 1;
        Some((id, at + width, (!unknown).then_some(size)))
    }
    let (mut at, mut end) = (0usize, bytes.len());
    while at < end {
        let (id, data, size) = element(bytes, at)?;
        let after = size.and_then(|s| usize::try_from(s).ok()).and_then(|s| data.checked_add(s));
        match id {
            SEGMENT => at = data,
            INFO => (at, end) = (data, after.unwrap_or(end).min(bytes.len())),
            TITLE => {
                let text = String::from_utf8_lossy(bytes.get(data..after?)?);
                let text = text.trim_matches(|c: char| c == '\0' || c.is_whitespace()).to_string();
                return (!text.is_empty()).then_some(text);
            }
            _ => at = after?,
        }
    }
    None
}

/// How much of a file is read for the title in it.
const TITLE_WITHIN: u64 = 512 * 1024;

/// What is known of a file once its first article is here.
#[derive(Debug, Clone)]
pub struct Beginning {
    /// Its name in the NZB, or the one in its first article where the NZB gives none.
    pub name: String,
    /// The name in its first article.
    pub inner: Option<String>,
    /// Where it is, once something of it came. None too when its first article is not to be had.
    pub path: Option<PathBuf>,
    /// The size of its articles.
    pub bytes: u64,
}

/// What the beginnings of the files of a post say.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Look {
    /// Why it cannot be used.
    pub useless: Option<String>,
    /// The names of its videos, as they will be called. Empty when they are in archives, or not every file was seen.
    pub videos: Vec<String>,
    /// Whether that is every video the post holds.
    pub all_known: bool,
}

/// Look at the beginning of every file of a post. `release`: its name. Nothing is changed.
pub fn look(files: &[Beginning], release: &str, has_password: bool) -> Look {
    let has_par2 = files.iter().any(is_par2);
    let needed: Vec<(&Beginning, Option<Kind>)> = files
        .iter()
        .filter(|f| !is_extra_file(&f.name) && !is_par2(f))
        .map(|f| (f, f.path.as_deref().map(kind_of_file)))
        .collect();
    let locked = needed.iter().any(|(file, kind)| {
        *kind == Some(Kind::Rar)
            && file.path.as_deref().and_then(rarpeek::peek).is_some_and(|peek| peek.encrypted && !has_password)
    });
    if locked {
        return Look { useless: Some(rarpeek::NEEDS_PASSWORD.into()), ..Look::default() };
    }
    let nothing_known = |(file, kind): &(&Beginning, Option<Kind>)| {
        !says_what_it_is(&file.name)
            && !file.inner.as_deref().is_some_and(says_what_it_is)
            && *kind == Some(Kind::Unknown)
    };
    // With recovery files a damaged beginning can be mended, and they may know better names.
    if !needed.is_empty() && !has_par2 && needed.iter().all(nothing_known) {
        let begins = needed[0].0.path.as_deref().map(|path| beginning(path, 16)).unwrap_or_default();
        tracing::warn!(release, files = needed.len(), first = ?begins, "no file of the post begins like a video or an archive");
        let why = format!("none of its {} files begins like a video or an archive", needed.len());
        return Look { useless: Some(why), ..Look::default() };
    }
    let archives = needed.iter().any(|(file, kind)| {
        matches!(kind, Some(Kind::Rar | Kind::SevenZip | Kind::Zip | Kind::Disc))
            || is_archive(&file.name)
            || ending(&file.name).is_some_and(|end| end.parse::<u32>().is_ok())
    });
    let unseen = needed.iter().any(|(file, kind)| kind.is_none() && !says_what_it_is(&file.name));
    if archives || unseen {
        return Look::default();
    }
    let videos: Vec<(&Beginning, &'static str)> = needed
        .iter()
        .filter(|(file, _)| file.bytes >= SMALL_VIDEO && !file.name.to_lowercase().contains("sample"))
        .filter_map(|(file, kind)| match kind {
            Some(Kind::Video(end)) => Some((*file, *end)),
            _ => is_video(&file.name).then_some((*file, "mkv")),
        })
        .collect();
    // The recovery files know the names that files get back, by how they begin.
    let set = files.iter().filter(|f| is_par2(f)).find_map(|f| rust_par2::parse(f.path.as_deref()?).ok());
    let restored = |file: &Beginning| -> Option<String> {
        let hash = rust_par2::compute_hash_16k(file.path.as_deref()?).ok()?;
        set.as_ref()?.files.values().find(|known| known.hash_16k == hash).map(|known| known.filename.trim().to_string())
    };
    let sources: Vec<Source> = videos
        .iter()
        .map(|(file, _)| Source {
            own: restored(file).unwrap_or_else(|| file.name.clone()),
            inner: file.inner.clone(),
            path: file.path.clone(),
        })
        .collect();
    let names = episode_names(&sources, release);
    let whole_season = ar_parser::pack_seasons(release).is_some();
    // Recovery files that cannot be read yet may still tell.
    let settled = !has_par2 || set.is_some();
    let useless = (settled && videos.len() > 1 && whole_season && !names.iter().any(|name| tells_episode(name)))
        .then(|| format!("none of its {} videos says which episode it is", videos.len()));
    let videos = names
        .into_iter()
        .zip(videos)
        .map(|(name, (_, end))| if is_video(&name) { name } else { format!("{name}.{end}") })
        .collect();
    Look { useless, videos, all_known: true }
}

fn is_par2(file: &Beginning) -> bool {
    file.name.to_ascii_lowercase().ends_with(".par2")
        || file.path.as_deref().is_some_and(|path| kind_of(&beginning(path, 8)) == Kind::Par2)
}

/// Where a name for a video can come from.
struct Source {
    own: String,
    /// The name in its articles.
    inner: Option<String>,
    path: Option<PathBuf>,
}

/// A name for each of several videos: its own, unless that says no episode and the one in its articles or the title
/// in the file does. What two of them share says nothing.
fn episode_names(videos: &[Source], release: &str) -> Vec<String> {
    let mut names: Vec<String> = videos.iter().map(|video| video.own.clone()).collect();
    if videos.len() < 2 {
        return names;
    }
    let inner: Vec<Option<String>> =
        videos.iter().map(|v| v.inner.clone().filter(|name| tells_episode(name))).collect();
    let season = match ar_parser::pack_seasons(release) {
        Some((ar_parser::PackSeasons::One(season), _)) => Some(season),
        _ => None,
    };
    let series = ar_parser::parse_episode(release).map(|parsed| parsed.release.title).unwrap_or_default();
    let titles = videos.iter().map(|video| {
        if tells_episode(&video.own) {
            return None;
        }
        let title = matroska_title(&beginning(video.path.as_deref()?, TITLE_WITHIN))?;
        if tells_episode(&title) {
            return Some(title);
        }
        // "Episode 5", "05 - Name": a number in the season of the pack.
        Some(format!("{series} - S{:02}E{:02}", season?, leading_number(&title)?))
    });
    for given in [inner, titles.collect()] {
        for (index, name) in given.iter().enumerate() {
            let Some(name) = name else { continue };
            let shared = given.iter().flatten().filter(|other| *other == name).count() > 1;
            if !shared && !tells_episode(&names[index]) {
                names[index] = name.clone();
            }
        }
    }
    names
}

/// The number a title begins with: "Episode 5: Name", "05 - Name". Not that of a name such as "12 Made Up Men".
fn leading_number(title: &str) -> Option<u32> {
    let lower = title.trim().to_lowercase();
    let word = ["episode", "ep.", "ep", "e"].iter().find_map(|word| lower.strip_prefix(word));
    let rest = word.unwrap_or(&lower).trim_start_matches([' ', '#']);
    let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let after = rest[digits..].trim_start();
    let ends = word.is_some() && !rest[digits..].starts_with(char::is_alphanumeric)
        || after.is_empty()
        || after.starts_with(['-', ':', '.', '–']);
    if (1..=3).contains(&digits) && ends { rest[..digits].parse().ok() } else { None }
}

fn name_of(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn rename(path: &Path, name: &str) -> Option<PathBuf> {
    let target = path.with_file_name(safe_file_name(name)?);
    if target == path || target.exists() {
        return None;
    }
    std::fs::rename(path, &target).ok()?;
    tracing::debug!(from = %path.display(), to = name, "a file got a name by what it is");
    Some(target)
}

/// The files of a folder whose names do not say what they are, in order.
fn nameless(folder: &Path) -> Vec<(PathBuf, Kind)> {
    let mut files: Vec<PathBuf> =
        std::fs::read_dir(folder).map(|entries| entries.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    files.retain(|path| {
        let name = name_of(path);
        std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) && !name.starts_with('.') && !says_what_it_is(&name)
    });
    files.sort();
    files.into_iter().map(|path| (kind_of_file(&path), path)).map(|(kind, path)| (path, kind)).collect()
}

/// Give recovery files their ending, so that the names they know and the repair are found. Returns how many.
pub fn name_recovery(folder: &Path) -> usize {
    let files = nameless(folder).into_iter().filter(|(_, kind)| *kind == Kind::Par2);
    files.filter_map(|(path, _)| rename(&path, &format!("{}.par2", name_of(&path)))).count()
}

/// Name every file of a folder whose ending does not say what it is by what is in it: archives so that they can be
/// unpacked, pieces of one file put together, and videos with the episode they say they are. `inner`: the names in the
/// articles, by the names on disk. Returns how many files have another name.
pub fn name_files(folder: &Path, inner: &HashMap<String, String>, release: &str) -> std::io::Result<usize> {
    let mut changed = join_pieces(folder)?;
    let files = nameless(folder);
    let of = |wanted: Kind| files.iter().filter(move |(_, kind)| *kind == wanted).map(|(path, _)| path.clone());
    // An archive for itself: a name that ends in ".part07" would be one volume of many.
    let alone = |path: &Path| match numbered(&name_of(path)) {
        Some((stem, number)) if !stem.is_empty() => format!("{stem} {number:02}"),
        _ => name_of(path),
    };
    for (kind, end) in [(Kind::SevenZip, "7z"), (Kind::Zip, "zip"), (Kind::Disc, "iso")] {
        changed += of(kind).filter_map(|path| rename(&path, &format!("{}.{end}", alone(&path)))).count();
    }
    for set in rar_sets(of(Kind::Rar).collect()) {
        match set {
            RarSet::Alone(path) => changed += usize::from(rename(&path, &format!("{}.rar", alone(&path))).is_some()),
            RarSet::Volumes(name, volumes) => {
                let width = volumes.last().map_or(1, |(number, _)| number.to_string().len()).max(2);
                for (number, path) in volumes {
                    changed += usize::from(rename(&path, &format!("{name}.part{number:0width$}.rar")).is_some());
                }
            }
        }
    }
    // Those that have their ending already count too: what two videos share says nothing.
    let mut videos: Vec<(PathBuf, &'static str)> = Vec::new();
    for entry in std::fs::read_dir(folder)?.flatten() {
        let (path, name) = (entry.path(), entry.file_name().to_string_lossy().into_owned());
        if !path.is_file() || name.starts_with('.') || name.to_lowercase().contains("sample") {
            continue;
        }
        match files.iter().find(|(known, _)| *known == path) {
            Some((_, Kind::Video(end))) => videos.push((path, end)),
            None if is_video(&name) => videos.push((path, "")),
            _ => {}
        }
    }
    videos.sort();
    let sources: Vec<Source> = videos
        .iter()
        .map(|(path, _)| Source {
            own: name_of(path),
            inner: inner.get(&name_of(path)).cloned(),
            path: Some(path.clone()),
        })
        .collect();
    for ((path, end), name) in videos.iter().zip(episode_names(&sources, release)) {
        let end = if end.is_empty() { ending(&name_of(path)).unwrap_or_default() } else { end.to_string() };
        let name = if name == name_of(path) && is_video(&name) {
            continue;
        } else if is_video(&name) {
            name
        } else {
            format!("{name}.{end}")
        };
        // Of two files with one name both are kept.
        let named = rename(path, &name).or_else(|| rename(path, &format!("{}.{end}", name_of(path))));
        changed += usize::from(named.is_some());
    }
    Ok(changed)
}

/// A file that was cut into pieces of one size ("x.001", "x.002" ...) has a known beginning only in the first. They are
/// put together again; those of a 7z archive get the names its volumes have.
fn join_pieces(folder: &Path) -> std::io::Result<usize> {
    let mut sets: BTreeMap<String, Vec<(u64, PathBuf, Kind)>> = BTreeMap::new();
    for (path, kind) in nameless(folder) {
        let name = name_of(&path);
        if let Some((stem, number)) = numbered(&name) {
            sets.entry(stem.to_string()).or_default().push((number, path, kind));
        }
    }
    let mut changed = 0;
    for (stem, mut pieces) in sets {
        pieces.sort_by_key(|(number, ..)| *number);
        // One file with a number at its end is no piece of anything.
        let [(first, start, kind), middle @ .., last] = pieces.as_slice() else { continue };
        let size = |path: &Path| std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        let whole = size(start);
        let in_a_row = *first <= 1 && pieces.iter().zip(*first..).all(|((number, ..), next)| *number == next);
        let alike = middle.iter().all(|(_, path, _)| size(path) == whole) && size(&last.1) <= whole;
        let only_the_first_begins = !matches!(kind, Kind::Unknown | Kind::Par2)
            && middle.iter().chain([last]).all(|(_, _, kind)| *kind == Kind::Unknown);
        if !in_a_row || !alike || !only_the_first_begins {
            continue;
        }
        if *kind == Kind::SevenZip {
            for (place, (_, path, _)) in pieces.iter().enumerate() {
                changed += usize::from(rename(path, &format!("{stem}.7z.{:03}", place + 1)).is_some());
            }
            continue;
        }
        tracing::info!(pieces = pieces.len(), file = %stem, "a file that was cut into pieces is put together");
        let mut target = File::options().append(true).open(start)?;
        for (_, path, _) in middle.iter().chain([last]) {
            std::io::copy(&mut File::open(path)?, &mut target)?;
            std::fs::remove_file(path)?;
        }
        drop(target);
        // The name before the number may have the right ending already.
        rename(start, &stem);
        changed += pieces.len();
    }
    Ok(changed)
}

enum RarSet {
    Alone(PathBuf),
    /// The name of the set, and its volumes with their numbers from 1 on.
    Volumes(String, Vec<(u64, PathBuf)>),
}

/// Which RAR files belong together, and in what order: by the numbers in the volumes themselves, else by their names.
fn rar_sets(files: Vec<PathBuf>) -> Vec<RarSet> {
    let mut sets = Vec::new();
    let mut groups: BTreeMap<String, Vec<(Option<u64>, PathBuf)>> = BTreeMap::new();
    for path in files {
        let name = name_of(&path);
        match rarpeek::volume(&path) {
            Some(rarpeek::Volume::Alone) | None => sets.push(RarSet::Alone(path)),
            Some(rarpeek::Volume::Number(number)) => {
                let stem = numbered(&name).map(|(stem, _)| stem.to_string()).unwrap_or_default();
                groups.entry(stem).or_default().push((number, path));
            }
        }
    }
    for (stem, volumes) in groups {
        let by_inside: Option<Vec<u64>> =
            volumes.iter().map(|(number, _)| number.map(|n| n.saturating_add(1))).collect();
        let by_name: Option<Vec<u64>> =
            volumes.iter().map(|(_, path)| numbered(&name_of(path)).map(|(_, n)| n)).collect();
        let distinct = |numbers: &Vec<u64>| numbers.iter().collect::<HashSet<_>>().len() == numbers.len();
        // Numbers in names may begin at 0.
        let from_one = |numbers: Vec<u64>| {
            let add = u64::from(numbers.contains(&0));
            numbers.into_iter().map(|n| n.saturating_add(add)).collect::<Vec<_>>()
        };
        let numbers = by_inside.filter(distinct).or_else(|| by_name.filter(distinct).map(from_one));
        let Some(numbers) = numbers else {
            // Several archives with names that tie nothing together: each is left to itself.
            sets.extend(volumes.into_iter().map(|(_, path)| RarSet::Alone(path)));
            continue;
        };
        let mut volumes: Vec<(u64, PathBuf)> =
            numbers.into_iter().zip(volumes.into_iter().map(|(_, path)| path)).collect();
        volumes.sort();
        let name = if stem.is_empty() { "archive".to_string() } else { stem };
        sets.push(RarSet::Volumes(name, volumes));
    }
    sets
}

#[cfg(test)]
mod tests;
