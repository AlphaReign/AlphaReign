//! Old folders whose files go into a library that is here (docs/takeover.md): which library that can be, the steps that
//! bring the files of a title there, whether they are renamed or copied, and how much room a copy needs.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ar_catalog::Library;
use ar_db::Db;
use ar_db::rusqlite::{self, params};
use serde::{Deserialize, Serialize};

use crate::list::{Scope, Services, Sum};
use crate::moves::{self, Moves, Step, Whose, after_stem, disk, folder_of, name_of, points_elsewhere, stem};
use crate::{TakeoverError, TakeoverResult, counted};

/// For the libraries the import made: into which other one their files go. None: they stay in their own. One that is not
/// in it goes as it is suggested.
pub type Into = BTreeMap<i64, Option<i64>>;

/// A library that the files of an old folder can go into.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub id: i64,
    pub name: String,
    pub kind: String,
}

/// An old folder that the import made a library for, and where its files go.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OldFolder {
    pub library_id: i64,
    pub library: String,
    pub folder: String,
    pub kind: String,
    pub titles: usize,
    pub files: Sum,
    /// The library its files go into in this list. None: they stay in a library of their own.
    pub into: Option<i64>,
    /// The one that has its kind and its name.
    pub suggested: Option<i64>,
    /// Every library its files could go into.
    pub choices: Vec<Target>,
    /// `renamed`: on one disk, done at once, and takes no room. `copied`: each file is written once more, compared, and
    /// then the old one goes. `refused`: AlphaReign may not write there. None when they stay.
    pub how: Option<String>,
    /// Why it is refused.
    pub why: Option<String>,
    /// Titles that stay in their library all the same. Each says why in the list.
    pub stay: usize,
}

/// Files that are written once more on one disk, and whether that fits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Copies {
    /// The libraries they go into.
    pub libraries: Vec<String>,
    pub files: usize,
    pub bytes: i64,
    /// Room it takes at most at one time. Less than `bytes` when the old files are on the same disk: each goes before the
    /// next one is copied.
    pub needs: i64,
    /// Free now, without what is to stay free and what the downloads still need. None when it cannot be measured.
    pub free: Option<i64>,
    pub fits: bool,
}

/// How a file gets from one folder into another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Way {
    Renamed,
    Copied,
    Refused(String),
}

/// Says the way between the folders of two libraries.
pub type WayOf = Arc<dyn Fn(&Path, &Path) -> Way + Send + Sync>;
/// The free room on the disk of a folder.
pub type Room = Arc<dyn Fn(&Path) -> Option<u64> + Send + Sync>;

/// Two mounts of one disk look like one disk, and a rename between them fails all the same. So it is tried: a hidden empty
/// file goes from one folder into the other, and is removed.
pub fn way(from: &Path, into: &Path) -> Way {
    let since = std::time::UNIX_EPOCH.elapsed().map_or(0, |since| since.as_nanos());
    let name = format!(".alphareign-try-{}-{since}", std::process::id());
    let (here, there) = (from.join(&name), into.join(&name));
    let make = |file: &Path| std::fs::OpenOptions::new().write(true).create_new(true).open(file).map(drop);
    let refused = |folder: &Path, error: std::io::Error| {
        Way::Refused(format!("AlphaReign cannot write in the folder {}: {error}.", folder.display()))
    };
    if let Err(error) = make(&here) {
        return refused(from, error);
    }
    let renamed = ar_db::names::rename_new(&here, &there);
    let _ = std::fs::remove_file(if renamed.is_ok() { &there } else { &here });
    match renamed {
        Ok(()) => Way::Renamed,
        Err(error) if error.kind() == ErrorKind::CrossesDevices => match make(&there) {
            Ok(()) => {
                let _ = std::fs::remove_file(&there);
                Way::Copied
            }
            Err(error) => refused(into, error),
        },
        Err(error) => refused(into, error),
    }
}

// ----- which library --------------------------------------------------------------------------

/// Whether the titles of one library can live in the other.
fn fits(from: &Library, into: &Library) -> bool {
    let kind = |library: &Library| if library.kind == "anime" { "series" } else { library.kind.as_str() }.to_string();
    from.id != into.id && kind(from) == kind(into) && from.kind != "music"
}

/// What a name says beside the kind: "kids-movies" and "Kids Movies" both say "kids".
fn says(name: &str) -> String {
    const KINDS: [&str; 12] =
        ["movies", "movie", "films", "film", "tvshows", "tvseries", "tv", "shows", "show", "series", "serien", "anime"];
    let words: Vec<String> = name
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty() && !KINDS.contains(word))
        .map(String::from)
        .collect();
    words.join(" ")
}

/// The one library that has the kind and the name of an old folder.
fn suggested(from: &Library, choices: &[&Library]) -> Option<i64> {
    let plain = |name: &str| name.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    let own = from.folder.rsplit('/').next().unwrap_or(&from.folder);
    let only = |fits: &dyn Fn(&Library) -> bool| {
        let mut all = choices.iter().filter(|library| library.kind == from.kind && fits(library));
        all.next().filter(|_| all.next().is_none()).map(|library| library.id)
    };
    only(&|library| plain(&library.name) == plain(own)).or_else(|| only(&|library| says(&library.name) == says(own)))
}

/// The libraries the import made, and for each the ones its files could go into.
fn old_and_new(db: &Db, libraries: &[Library]) -> TakeoverResult<Vec<(Library, Vec<Library>)>> {
    let made: HashSet<i64> = {
        let conn = db.read()?;
        let mut stmt = conn.prepare("SELECT library_id FROM hands_off_library WHERE made = 1")?;
        stmt.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
    };
    let (old, new): (Vec<&Library>, Vec<&Library>) = libraries.iter().partition(|library| made.contains(&library.id));
    let choices = |from: &Library| new.iter().filter(|into| fits(from, into)).map(|into| (*into).clone()).collect();
    Ok(old.into_iter().map(|from| (from.clone(), choices(from))).collect())
}

/// What was chosen, without libraries that are not there any more: a list is often made again with the same choice.
pub fn still(libraries: &[Library], into: &Into) -> Into {
    let there = |id: &i64| libraries.iter().any(|library| library.id == *id);
    into.iter()
        .filter(|(from, to)| there(from) && to.as_ref().is_none_or(there))
        .map(|(from, to)| (*from, *to))
        .collect()
}

/// Whether what was chosen is possible.
pub fn check(db: &Db, libraries: &[Library], into: &Into) -> TakeoverResult<()> {
    let old = old_and_new(db, libraries)?;
    for (from, to) in into {
        let Some((from, choices)) = old.iter().find(|(library, _)| library.id == *from) else {
            return Err(TakeoverError::Invalid("The import made no library with this id.".into()));
        };
        if to.is_some_and(|to| !choices.iter().any(|library| library.id == to)) {
            return Err(TakeoverError::Invalid(format!("The files of {} cannot go into that library.", from.name)));
        }
    }
    Ok(())
}

// ----- the titles -----------------------------------------------------------------------------

/// A title whose files go into another library.
#[derive(Debug, Clone)]
pub struct Crossing {
    pub from: i64,
    pub from_name: String,
    pub into: i64,
    pub into_name: String,
    pub moves: Moves,
}

/// What becomes of the old folders, worked out on the copy of the database.
#[derive(Debug, Default)]
pub struct Crossings {
    pub folders: Vec<OldFolder>,
    /// By title. One that cannot go has `moves.held`, and stays in its library.
    pub titles: HashMap<i64, Crossing>,
    /// Where a file of them is now, by the id of its row.
    pub paths: HashMap<i64, String>,
    pub copies: Vec<Copies>,
}

impl Crossings {
    /// The library a title goes to.
    pub fn into(&self, title: i64) -> Option<i64> {
        self.titles.get(&title).filter(|crossing| crossing.moves.held.is_none()).map(|crossing| crossing.into)
    }
}

/// Work out the steps of every title that goes, and put it into its new library in the database behind `services`, which
/// is a copy. `names`: the files get AlphaReign's names.
pub fn cross(
    services: &Services,
    scope: &Scope,
    whose: &mut Whose,
    into: &Into,
    names: bool,
    way: &WayOf,
    room: &Room,
) -> TakeoverResult<Crossings> {
    let mut out = Crossings::default();
    let libraries = services.catalog.libraries()?;
    let mut copied = Vec::new();
    for (from, choices) in old_and_new(&services.db, &libraries)? {
        let titles = titles_of(&services.db, scope, from.id)?;
        if titles.is_empty() {
            continue;
        }
        let suggested = suggested(&from, &choices.iter().collect::<Vec<_>>());
        let to = into.get(&from.id).copied().unwrap_or(suggested);
        let to = to.and_then(|to| choices.iter().find(|library| library.id == to));
        let mut folder = OldFolder {
            library_id: from.id,
            library: from.name.clone(),
            folder: from.folder.clone(),
            kind: from.kind.clone(),
            titles: titles.len(),
            files: Sum::default(),
            into: to.map(|library| library.id),
            suggested,
            choices: choices.iter().map(|l| Target { id: l.id, name: l.name.clone(), kind: l.kind.clone() }).collect(),
            how: None,
            why: None,
            stay: 0,
        };
        let (root, to_root) =
            (services.catalog.library_path(&from), to.map(|library| services.catalog.library_path(library)));
        let how = to_root.as_ref().map(|to_root| way(&root, to_root));
        match &how {
            Some(Way::Renamed) => folder.how = Some("renamed".into()),
            Some(Way::Copied) => folder.how = Some("copied".into()),
            Some(Way::Refused(why)) => (folder.how, folder.why) = (Some("refused".into()), Some(why.clone())),
            None => {}
        }
        for title in titles {
            let files = files_of(&services.db, title, from.id)?;
            let videos: BTreeMap<&String, i64> = files.iter().map(|(_, path, size)| (path, *size)).collect();
            folder.files.files += videos.len();
            folder.files.bytes += videos.values().sum::<i64>();
            let (Some(to), Some(to_root), Some(how)) = (to, &to_root, &how) else { continue };
            let moves = if files.is_empty() {
                Moves::default()
            } else {
                let names = if names { Some(services.importer.names_in(title, from.id, to)?) } else { None };
                over_there(
                    whose,
                    (from.id, &root),
                    (to.id, to_root),
                    title,
                    &videos.keys().map(|path| (*path).clone()).collect(),
                    names.as_ref().map(|(folder, names)| (folder.as_str(), names)),
                    *how != Way::Copied,
                )
            };
            if moves.held.is_some() {
                folder.stay += 1;
            } else {
                move_rows(&services.db, title, to.id, &files, &moves)?;
                out.paths.extend(files.iter().map(|(id, path, _)| (*id, path.clone())));
                for step in moves.steps.iter().filter(|step| step.copies) {
                    copied.push(Copied { file: root.join(&step.path), into: to.id, size: step.size });
                }
            }
            let crossing = Crossing {
                from: from.id,
                from_name: from.name.clone(),
                into: to.id,
                into_name: to.name.clone(),
                moves,
            };
            out.titles.insert(title, crossing);
        }
        out.folders.push(folder);
    }
    out.copies = copies(services, &copied, room)?;
    Ok(out)
}

/// The titles of a library that are left alone as a whole, in the order of the list.
fn titles_of(db: &Db, scope: &Scope, library: i64) -> TakeoverResult<Vec<i64>> {
    let conn = db.read()?;
    let mut stmt = conn.prepare("SELECT id FROM title WHERE library_id = ?1 ORDER BY sort_name, id")?;
    let all: Vec<i64> = stmt.query_map([library], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    Ok(all.into_iter().filter(|title| scope.titles.contains(title)).collect())
}

/// The live files of a title in a library: row, path and size.
fn files_of(db: &Db, title: i64, library: i64) -> TakeoverResult<Vec<(i64, String, i64)>> {
    let conn = db.read()?;
    let mut stmt = conn.prepare(
        "SELECT f.id, f.path, f.size_bytes FROM media_file f JOIN item i ON i.id = f.item_id
          WHERE i.title_id = ?1 AND f.library_id = ?2 AND f.deleted_at IS NULL ORDER BY f.path, f.id",
    )?;
    Ok(stmt.query_map([title, library], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?)
}

fn move_rows(db: &Db, title: i64, into: i64, files: &[(i64, String, i64)], moves: &Moves) -> TakeoverResult<()> {
    let mut conn = db.write();
    let tx = conn.transaction()?;
    tx.execute("UPDATE title SET library_id = ?2 WHERE id = ?1", [title, into])?;
    for (id, path, _) in files {
        tx.execute(
            "UPDATE media_file SET library_id = ?2, path = ?3 WHERE id = ?1",
            params![id, into, moves.after(path)],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// The same once more on another copy.
pub fn move_all(db: &Db, crossings: &Crossings) -> TakeoverResult<()> {
    for (title, crossing) in crossings.titles.iter().filter(|(_, crossing)| crossing.moves.held.is_none()) {
        move_rows(db, *title, crossing.into, &files_of(db, *title, crossing.from)?, &crossing.moves)?;
    }
    Ok(())
}

type Place<'a> = (i64, &'a Path);

/// The steps that bring everything of a title into another library. `names`: the folder of the title there and the name of
/// each of its videos; None when the names stay. `renames`: a folder can be renamed from one library into the other.
/// Every entry has its new place in `becomes`, also when the path is the same.
fn over_there(
    whose: &mut Whose,
    (from, root): Place<'_>,
    (into, into_root): Place<'_>,
    title: i64,
    videos: &BTreeSet<String>,
    names: Option<(&str, &HashMap<String, String>)>,
    renames: bool,
) -> Moves {
    let mut moves = Moves { folders: whose.own(from, title, videos), ..Default::default() };
    match moves::lying(root, &moves.folders, videos) {
        Ok(entries) => moves.entries = entries,
        Err(why) => {
            moves.held = Some(why);
            return moves;
        }
    }
    let hold = |mut moves: Moves, why: String| {
        moves.held = Some(why);
        moves.steps.clear();
        moves.entries.iter_mut().for_each(|entry| entry.becomes = None);
        moves
    };
    if videos.iter().any(|path| whose.is_shared(from, path)) {
        return hold(moves, "One of its files is another title's too.".into());
    }
    if let Some(link) = moves.entries.iter().find(|entry| points_elsewhere(&root.join(&entry.path))) {
        let why = format!("{} is a link that says its way from its own folder, and would lead nowhere.", link.path);
        return hold(moves, why);
    }

    // Where a thing is when only its folder goes there.
    let top_there = |top: &str| names.map_or(top, |(folder, _)| folder).to_string();
    let home = |path: &str| match path.split_once('/') {
        Some((top, rest)) if moves.folders.iter().any(|folder| folder == top) => format!("{}/{rest}", top_there(top)),
        _ => names.map_or_else(|| path.to_string(), |(folder, _)| format!("{folder}/{}", name_of(path))),
    };
    let homes: Vec<String> = moves.entries.iter().map(|entry| home(&entry.path)).collect();
    let mut at_home: HashMap<String, usize> = HashMap::new();
    for (at, home) in homes.iter().enumerate() {
        at_home.entry(home.to_lowercase()).or_insert(at);
    }
    let mut taken: HashSet<String> = HashSet::new();
    let mut becomes: Vec<Option<String>> = vec![None; moves.entries.len()];
    // A name is free when nothing has it there, no other one gets it, and no other one has it on its way.
    let mut choose = |at: usize, wished: Option<String>| {
        // The last is for two old folders of one title that have a thing of the same name.
        let twice = std::fs::symlink_metadata(into_root.join(&homes[at])).is_err();
        let apart = names.filter(|_| twice).map(|(folder, _)| format!("{folder}/{}", moves.entries[at].path));
        let found = wished.into_iter().chain([homes[at].clone()]).chain(apart).find(|name| {
            let low = name.to_lowercase();
            !taken.contains(&low)
                && at_home.get(&low).is_none_or(|other| *other == at)
                && std::fs::symlink_metadata(into_root.join(name)).is_err()
        })?;
        taken.insert(found.to_lowercase());
        Some(found)
    };
    for at in (0..moves.entries.len()).filter(|at| moves.entries[*at].video) {
        becomes[at] = choose(at, names.and_then(|(_, names)| names.get(&moves.entries[at].path).cloned()));
    }
    for at in (0..moves.entries.len()).filter(|at| !moves.entries[*at].video) {
        let path = &moves.entries[at].path;
        // What has the name of a video goes with it, and with the one that fits it best.
        let of = (0..moves.entries.len())
            .filter(|other| {
                let other = &moves.entries[*other];
                other.video
                    && folder_of(&other.path) == folder_of(path)
                    && after_stem(name_of(path), name_of(&other.path)).is_some()
            })
            .max_by_key(|other| stem(name_of(&moves.entries[*other].path)).len());
        let wished = of.and_then(|of| {
            let (video, there) = (&moves.entries[of].path, becomes[of].as_ref()?);
            let rest = after_stem(name_of(path), name_of(video))?;
            let name = format!("{}{rest}", stem(name_of(there)));
            Some(if folder_of(there).is_empty() { name } else { format!("{}/{name}", folder_of(there)) })
        });
        becomes[at] = choose(at, wished);
    }
    if let Some(at) = becomes.iter().position(Option::is_none) {
        let why = format!("{} is there already, and nothing is written over.", homes[at]);
        return hold(moves, why);
    }
    let becomes: Vec<String> = becomes.into_iter().flatten().collect();

    let tops: BTreeSet<String> =
        becomes.iter().chain(&homes).filter_map(|path| path.split_once('/')).map(|(top, _)| top.to_string()).collect();
    for top in &tops {
        if whose.claimed_by_another(into, top, title) {
            return hold(moves, format!("Another title gets the folder {top}."));
        }
        if into_root.join(top).exists() && whose.shared(into, top, title) {
            return hold(moves, format!("The folder {top} there has files of another title."));
        }
    }

    // The folder as a whole when it can, so that everything in it goes along, and then what gets another name in it.
    let mut whole: HashSet<String> = HashSet::new();
    let own_disk = disk(root);
    for top in &moves.folders {
        let there = top_there(top);
        let free = std::fs::symlink_metadata(into_root.join(&there)).is_err()
            && !moves.steps.iter().any(|step: &Step| step.becomes.eq_ignore_ascii_case(&there));
        if renames && free && disk(&root.join(top)) == own_disk {
            whole.insert(top.clone());
            moves.steps.push(Step { folder: true, path: top.clone(), becomes: there, ..Default::default() });
        }
    }
    for (at, entry) in moves.entries.iter_mut().enumerate() {
        let new = becomes[at].clone();
        let in_whole = entry.path.split_once('/').is_some_and(|(top, _)| whole.contains(top));
        if !in_whole || homes[at] != new {
            moves.steps.push(Step {
                folder: false,
                path: if in_whole { homes[at].clone() } else { entry.path.clone() },
                becomes: new.clone(),
                copies: !in_whole && (!renames || disk(&root.join(&entry.path)) != own_disk),
                size: entry.size,
                modified: entry.modified,
                there: in_whole,
            });
        }
        entry.becomes = Some(new);
    }
    for top in tops {
        whose.claim(into, &top, title);
    }
    moves
}

// ----- the room -------------------------------------------------------------------------------

/// A file that is written once more.
#[derive(Debug, Clone)]
pub struct Copied {
    pub file: PathBuf,
    pub into: i64,
    pub size: i64,
}

fn links(file: &Path) -> u64 {
    #[cfg(unix)]
    return std::fs::symlink_metadata(file).map_or(1, |meta| std::os::unix::fs::MetadataExt::nlink(&meta));
    #[cfg(not(unix))]
    {
        let _ = file;
        1
    }
}

/// How much room files need on the disk `to` at most at one time. An old file there goes before the next one is copied,
/// and then only the largest needs its room twice. One with another name elsewhere takes its room as long as that is there.
pub fn needs<'f>(files: impl IntoIterator<Item = (&'f Path, i64)>, to: Option<u64>) -> i64 {
    let (mut all, mut largest) = (0, 0);
    for (file, size) in files {
        if to.is_some() && disk(file) == to && links(file) < 2 {
            largest = largest.max(size);
        } else {
            all += size;
        }
    }
    all + largest
}

/// How much room the copies need, for each disk they go to.
pub fn copies(services: &Services, files: &[Copied], room: &Room) -> TakeoverResult<Vec<Copies>> {
    let libraries: HashMap<i64, Library> = services.catalog.libraries()?.into_iter().map(|l| (l.id, l)).collect();
    let mut by_disk: BTreeMap<Option<u64>, Vec<&Copied>> = BTreeMap::new();
    for file in files {
        let Some(library) = libraries.get(&file.into) else { continue };
        by_disk.entry(moves::disk_in(&services.catalog.library_path(library))).or_default().push(file);
    }
    let mut out = Vec::new();
    for (to, files) in by_disk {
        let names: BTreeSet<i64> = files.iter().map(|file| file.into).collect();
        let root = names.first().and_then(|id| libraries.get(id)).map(|library| services.catalog.library_path(library));
        let taken = i64::try_from(services.lifecycle.room_spoken_for(None)?).unwrap_or(i64::MAX);
        let free = root.and_then(|root| room(&root));
        let free = free.map(|free| i64::try_from(free).unwrap_or(i64::MAX).saturating_sub(taken).max(0));
        let needs = needs(files.iter().map(|file| (file.file.as_path(), file.size)), to);
        out.push(Copies {
            libraries: names.iter().filter_map(|id| libraries.get(id)).map(|library| library.name.clone()).collect(),
            files: files.len(),
            bytes: files.iter().map(|file| file.size).sum(),
            needs,
            free,
            fits: free.is_none_or(|free| free >= needs),
        });
    }
    Ok(out)
}

/// "1.5 TB", "640 MB".
pub fn size(bytes: i64) -> String {
    let (mut size, mut unit) = (bytes.max(0) as f64, "bytes");
    for next in ["KB", "MB", "GB", "TB"] {
        if size < 1000.0 {
            break;
        }
        (size, unit) = (size / 1000.0, next);
    }
    if size < 10.0 && unit != "bytes" { format!("{size:.1} {unit}") } else { format!("{size:.0} {unit}") }
}

/// Why a Go cannot begin for lack of room.
pub fn no_room(copies: &[Copies]) -> Option<String> {
    let lacks = copies.iter().find(|copies| !copies.fits)?;
    Some(format!(
        "There is too little room. The disk of {} is another one than that of the old folder, or is mounted a second time, so {} are copied. That needs {}, and {} are free beside what is to stay free. Nothing was begun.",
        lacks.libraries.join(", "),
        counted(lacks.files, "file"),
        size(lacks.needs),
        size(lacks.free.unwrap_or_default()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_folder_is_told_by_its_name() {
        for (folder, name) in [
            ("kids-movies", "Kids Movies"),
            ("movies", "Movies"),
            ("movies", "Films"),
            ("tvshows", "TV Shows"),
            ("kids-tvshows", "Kids Series"),
            ("anime", "Anime"),
        ] {
            assert_eq!(says(folder), says(name), "{folder}");
        }
        assert_ne!(says("kids-movies"), says("Movies"));
        assert_ne!(says("movies"), says("Movies 4K"));
    }

    #[test]
    fn a_folder_nobody_may_write_in_is_refused() {
        let dir = std::env::temp_dir().join(format!("ar-way-{}", std::process::id()));
        let (from, into) = (dir.join("from"), dir.join("into"));
        std::fs::create_dir_all(&from).unwrap();
        assert!(matches!(way(&from, &into), Way::Refused(_)));
        std::fs::create_dir_all(&into).unwrap();
        assert_eq!(way(&from, &into), Way::Renamed);
        // It leaves nothing.
        for folder in [&from, &into] {
            assert_eq!(std::fs::read_dir(folder).unwrap().count(), 0);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sizes_are_said_short() {
        assert_eq!([size(12), size(1_500_000), size(9_460_000_000_000)], ["12 bytes", "1.5 MB", "9.5 TB"]);
    }
}
