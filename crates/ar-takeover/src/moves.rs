//! What lies in the folders of a title, and the single steps that give its files their names (docs/takeover.md, part 3).
//! Worked out when the list is made; the Go carries out just these. Nothing here changes a file.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::time::UNIX_EPOCH;

use ar_db::Db;
use ar_db::rusqlite::{self, params};
use ar_import::rename::RenamePlan;

use crate::TakeoverResult;

/// Something in the folder of a title, as it is on the disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Inside the library.
    pub path: String,
    /// Where it is after the Go. None: where it was.
    pub becomes: Option<String>,
    pub size: i64,
    /// In nanoseconds since 1970.
    pub modified: i64,
    /// A file AlphaReign plays, not one that lies beside it.
    pub video: bool,
}

/// One step on the disk.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Step {
    /// The folder with everything in it. Else one file.
    pub folder: bool,
    pub path: String,
    pub becomes: String,
    /// The new place is on another disk.
    pub copies: bool,
    pub size: i64,
    pub modified: i64,
    /// For a title that goes into another library: `path` is in that one already, as its folder went there before.
    /// `becomes` always is.
    pub there: bool,
}

/// What the Go does with the files of a title.
#[derive(Debug, Clone, Default)]
pub struct Moves {
    /// The folders that are the title's own: everything in them is looked at.
    pub folders: Vec<String>,
    pub entries: Vec<Entry>,
    pub steps: Vec<Step>,
    /// Why the title keeps its names, when it does.
    pub held: Option<String>,
}

impl Moves {
    /// Where a file is after the Go.
    pub fn after<'p>(&'p self, path: &'p str) -> &'p str {
        self.entries.iter().find(|entry| entry.path == path).and_then(|entry| entry.becomes.as_deref()).unwrap_or(path)
    }
}

/// Size and date of a file or a link itself.
pub fn about(path: &Path) -> std::io::Result<(i64, i64)> {
    let meta = std::fs::symlink_metadata(path)?;
    Ok((meta.len() as i64, modified(&meta)))
}

pub fn modified(meta: &std::fs::Metadata) -> i64 {
    let Ok(time) = meta.modified() else { return 0 };
    match time.duration_since(UNIX_EPOCH) {
        Ok(since) => since.as_nanos() as i64,
        Err(before) => -(before.duration().as_nanos() as i64),
    }
}

/// Files a system makes for itself. They go along with a folder, and nobody looks at them.
fn of_the_system(name: &str) -> bool {
    matches!(name, ".DS_Store" | "Thumbs.db" | "desktop.ini" | "@eaDir" | ".AppleDouble")
        || ar_db::names::is_of_a_mac(name)
}

/// Which disk something is on.
#[cfg(unix)]
pub fn disk(path: &Path) -> Option<u64> {
    Some(std::os::unix::fs::MetadataExt::dev(&std::fs::symlink_metadata(path).ok()?))
}

#[cfg(not(unix))]
pub fn disk(_path: &Path) -> Option<u64> {
    None
}

/// The same for a folder: where a link leads, not where it lies.
pub fn disk_in(path: &Path) -> Option<u64> {
    disk(&std::fs::canonicalize(path).ok()?)
}

pub fn folder_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

pub fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The name of a file without its ending.
pub fn stem(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem,
        _ => name,
    }
}

/// What a name has after the name of a video it belongs to: `.en.srt`, `.nfo`, `-poster.jpg`.
pub fn after_stem<'n>(name: &'n str, video: &str) -> Option<&'n str> {
    name.strip_prefix(stem(video)).filter(|rest| rest.starts_with(['.', '-']))
}

fn walk(root: &Path, folder: &str, out: &mut Vec<Entry>) -> Result<(), String> {
    let entries =
        std::fs::read_dir(root.join(folder)).map_err(|e| format!("The folder {folder} cannot be read: {e}"))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("The folder {folder} cannot be read: {e}"))?;
        let Ok(name) = entry.file_name().into_string() else {
            return Err(format!("The folder {folder} has a file whose name cannot be read."));
        };
        if of_the_system(&name) {
            continue;
        }
        let path = format!("{folder}/{name}");
        let kind = entry.file_type().map_err(|e| format!("{path} cannot be read: {e}"))?;
        if kind.is_dir() {
            walk(root, &path, out)?;
        } else {
            out.push(entry_at(root, path, false)?);
        }
    }
    Ok(())
}

fn entry_at(root: &Path, path: String, video: bool) -> Result<Entry, String> {
    let (size, modified) = about(&root.join(&path)).map_err(|e| format!("{path} cannot be read: {e}"))?;
    Ok(Entry { path, becomes: None, size, modified, video })
}

/// Everything in `folders`, and each of `videos` that lies elsewhere with what has its name. Sorted by path.
pub fn lying(root: &Path, folders: &[String], videos: &BTreeSet<String>) -> Result<Vec<Entry>, String> {
    let mut all = Vec::new();
    for folder in folders {
        walk(root, folder, &mut all)?;
    }
    let mut seen: HashSet<String> = all.iter().map(|entry| entry.path.clone()).collect();
    for video in videos.iter().filter(|video| !folders.iter().any(|f| f == video.split('/').next().unwrap_or(""))) {
        if seen.insert(video.clone()) {
            all.push(entry_at(root, video.clone(), true)?);
        }
        let folder = folder_of(video);
        let entries = std::fs::read_dir(root.join(folder)).map_err(|e| format!("{video} cannot be read: {e}"))?;
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else { continue };
            let path = if folder.is_empty() { name.clone() } else { format!("{folder}/{name}") };
            if after_stem(&name, name_of(video)).is_some()
                && !of_the_system(&name)
                && !entry.file_type().is_ok_and(|kind| kind.is_dir())
                && seen.insert(path.clone())
            {
                all.push(entry_at(root, path, false)?);
            }
        }
    }
    for entry in &mut all {
        entry.video = videos.contains(&entry.path);
    }
    all.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(all)
}

/// Which thing of a title is not where it was to be afterwards. What has a new place has it in `into`, the folder of the
/// library the title goes to, which is mostly its own.
pub fn lost(root: &Path, into: &Path, listed: &[Entry]) -> Option<String> {
    let of = |entry: &&Entry| {
        let path = entry.becomes.as_ref().map_or_else(|| root.join(&entry.path), |path| into.join(path));
        about(&path).is_ok_and(|is| is == (entry.size, entry.modified))
    };
    listed.iter().find(|entry| !of(entry)).map(|entry| entry.becomes.clone().unwrap_or_else(|| entry.path.clone()))
}

/// What is different from what the list saw, in a sentence. None when nothing is.
pub fn difference(listed: &[Entry], now: &[Entry]) -> Option<String> {
    let there: HashMap<&str, &Entry> = now.iter().map(|entry| (entry.path.as_str(), entry)).collect();
    for entry in listed {
        let Some(is) = there.get(entry.path.as_str()) else {
            return Some(format!("{} is not there any more.", entry.path));
        };
        if is.size != entry.size || is.modified != entry.modified {
            return Some(format!("{} was changed since.", entry.path));
        }
        if is.video != entry.video {
            return Some(format!("{} is another title's now, or of none.", entry.path));
        }
    }
    let listed: HashSet<&str> = listed.iter().map(|entry| entry.path.as_str()).collect();
    now.iter().find(|entry| !listed.contains(entry.path.as_str())).map(|new| format!("{} is new.", new.path))
}

/// The live files of a library and whose they are, to see which folders are a title's own.
pub struct Whose {
    /// By library: path to the titles whose file it is.
    files: HashMap<i64, BTreeMap<String, BTreeSet<i64>>>,
    /// Folders and names that titles get by the Go, in small letters.
    claimed: HashMap<(i64, String), i64>,
}

impl Whose {
    pub fn read(db: &Db) -> TakeoverResult<Self> {
        let mut files: HashMap<i64, BTreeMap<String, BTreeSet<i64>>> = HashMap::new();
        let conn = db.read()?;
        let mut stmt = conn.prepare(
            "SELECT f.library_id, f.path, i.title_id FROM media_file f JOIN item i ON i.id = f.item_id WHERE f.deleted_at IS NULL",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            files.entry(r.get(0)?).or_default().entry(r.get(1)?).or_default().insert(r.get(2)?);
        }
        Ok(Self { files, claimed: HashMap::new() })
    }

    /// Whether a file is that of two titles.
    pub fn is_shared(&self, library: i64, path: &str) -> bool {
        self.files.get(&library).and_then(|files| files.get(path)).is_some_and(|titles| titles.len() > 1)
    }

    /// A title gets a folder by the Go.
    pub fn claim(&mut self, library: i64, top: &str, title: i64) {
        self.claimed.insert((library, top.to_lowercase()), title);
    }

    pub fn claimed_by_another(&self, library: i64, top: &str, title: i64) -> bool {
        self.claimed.get(&(library, top.to_lowercase())).is_some_and(|other| *other != title)
    }

    /// Whether a file of another title lies in a folder.
    pub fn shared(&self, library: i64, folder: &str, title: i64) -> bool {
        let from = format!("{folder}/");
        self.files.get(&library).is_some_and(|files| {
            files
                .range(from.clone()..)
                .take_while(|(path, _)| path.starts_with(&from))
                .any(|(_, titles)| titles.iter().any(|other| *other != title))
        })
    }

    /// The folders of some files that hold files of no other title.
    pub fn own(&self, library: i64, title: i64, videos: &BTreeSet<String>) -> Vec<String> {
        let tops: BTreeSet<&str> = videos.iter().filter_map(|path| path.split_once('/')).map(|(top, _)| top).collect();
        tops.into_iter().filter(|top| !self.shared(library, top, title)).map(String::from).collect()
    }
}

/// The files of a title now: its folders, and everything that lies in them.
pub fn now_of(
    db: &Db,
    root: &Path,
    title: i64,
    library: i64,
    folders: &[String],
) -> TakeoverResult<Result<Vec<Entry>, String>> {
    let videos: BTreeSet<String> = {
        let conn = db.read()?;
        let mut stmt = conn.prepare(
            "SELECT DISTINCT f.path FROM media_file f JOIN item i ON i.id = f.item_id
              WHERE i.title_id = ?1 AND f.library_id = ?2 AND f.deleted_at IS NULL",
        )?;
        stmt.query_map(params![title, library], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
    };
    Ok(lying(root, folders, &videos))
}

/// Work out the steps for a title. `plan`: the names AlphaReign gives, None when it keeps its own. `goes`: files that
/// are deleted after the Go, which get no name any more.
pub fn steps(
    whose: &mut Whose,
    root: &Path,
    library: i64,
    title: i64,
    videos: &BTreeSet<String>,
    plan: Option<&RenamePlan>,
    goes: &HashSet<String>,
) -> Moves {
    let mut moves = Moves { folders: whose.own(library, title, videos), ..Default::default() };
    match lying(root, &moves.folders, videos) {
        Ok(entries) => moves.entries = entries,
        Err(why) => {
            moves.held = Some(why);
            return moves;
        }
    }
    // Nothing of it stays, so it gets no new folder either.
    if videos.iter().all(|path| goes.contains(path)) {
        return moves;
    }
    let Some(plan) = plan.filter(|plan| !plan.steps.is_empty()) else { return moves };
    if let Some(why) = two_titles(whose, root, library, title, plan, videos) {
        moves.held = Some(why);
        return moves;
    }

    // Where each thing is after the steps so far.
    let mut now: Vec<String> = moves.entries.iter().map(|entry| entry.path.clone()).collect();
    let mut taken: HashSet<String> = now.iter().map(|path| path.to_lowercase()).collect();
    let mut whole: Option<(String, String)> = None;
    for step in plan.steps.iter().filter(|step| step.problem.is_none()) {
        if step.kind == "folder" {
            if !moves.folders.contains(&step.from) {
                continue;
            }
            // A folder on a disk of its own cannot be renamed into the library: each file is brought over.
            let over = disk(&root.join(&step.from)) != disk_in(root);
            for path in &mut now {
                if let Some(rest) = path.strip_prefix(&step.from).filter(|rest| rest.starts_with('/')) {
                    *path = format!("{}{rest}", step.to);
                }
            }
            if !over {
                moves.steps.push(Step {
                    folder: true,
                    path: step.from.clone(),
                    becomes: step.to.clone(),
                    ..Default::default()
                });
                whole = Some((step.from.clone(), step.to.clone()));
            }
            taken = now.iter().map(|path| path.to_lowercase()).collect();
            continue;
        }
        let Some(at) = now.iter().position(|path| *path == step.from) else { continue };
        if goes.contains(&moves.entries[at].path) {
            continue;
        }
        let old = now[at].clone();
        now[at] = step.to.clone();
        taken.insert(step.to.to_lowercase());
        // What has the name of this video, and of no other one that fits it better.
        for beside in 0..now.len() {
            if moves.entries[beside].video || folder_of(&now[beside]) != folder_of(&old) {
                continue;
            }
            let name = name_of(&now[beside]).to_string();
            let Some(rest) = after_stem(&name, name_of(&old)) else { continue };
            let better = (0..now.len()).any(|other| {
                moves.entries[other].video
                    && other != at
                    && folder_of(&moves.entries[other].path) == folder_of(&moves.entries[beside].path)
                    && stem(name_of(&moves.entries[other].path)).len() > stem(name_of(&old)).len()
                    && after_stem(&name, name_of(&moves.entries[other].path)).is_some()
            });
            let target = format!("{}/{}{rest}", folder_of(&step.to), stem(name_of(&step.to)));
            if !better && !root.join(&target).exists() && taken.insert(target.to_lowercase()) {
                now[beside] = target;
            }
        }
    }
    // After the folder, each file goes straight to where it belongs.
    for (entry, now) in moves.entries.iter_mut().zip(now) {
        let from = match &whole {
            Some((old, new)) => match entry.path.strip_prefix(old).filter(|rest| rest.starts_with('/')) {
                Some(rest) => format!("{new}{rest}"),
                None => entry.path.clone(),
            },
            None => entry.path.clone(),
        };
        if from != now {
            let copies = other_disk(root, &entry.path, &now, whole.as_ref());
            if (copies || folder_of(&from) != folder_of(&now)) && points_elsewhere(&root.join(&entry.path)) {
                moves.held = Some(format!(
                    "{} is a link that says its way from its own folder, and would lead nowhere.",
                    entry.path
                ));
                moves.steps.clear();
                break;
            }
            moves.steps.push(Step {
                folder: false,
                path: from,
                becomes: now.clone(),
                copies,
                size: entry.size,
                modified: entry.modified,
                there: false,
            });
        }
        entry.becomes = (entry.path != now).then_some(now);
    }
    if moves.held.is_some() {
        moves.entries.iter_mut().for_each(|entry| entry.becomes = None);
        return moves;
    }
    for step in &moves.steps {
        whose.claim(library, step.becomes.split('/').next().unwrap_or_default(), title);
    }
    moves
}

/// Why a title cannot have its new folder: another title is in it, or gets it.
fn two_titles(
    whose: &Whose,
    root: &Path,
    library: i64,
    title: i64,
    plan: &RenamePlan,
    videos: &BTreeSet<String>,
) -> Option<String> {
    if videos.iter().any(|path| whose.is_shared(library, path)) {
        return Some("One of its files is another title's too.".into());
    }
    let tops: BTreeSet<&str> = plan.steps.iter().filter_map(|step| step.to.split('/').next()).collect();
    for top in tops {
        if whose.claimed_by_another(library, top, title) {
            return Some(format!("Another title gets the folder {top}."));
        }
        if root.join(top).exists() && whose.shared(library, top, title) {
            return Some(format!("The folder {top} has files of another title."));
        }
    }
    None
}

/// Whether the new place of a file is on another disk than the file.
fn other_disk(root: &Path, path: &str, becomes: &str, whole: Option<&(String, String)>) -> bool {
    let is = disk(&root.join(path));
    let mut folder = folder_of(becomes);
    loop {
        // Inside a folder that is renamed before, the old name is the one to look at.
        let old = whole.and_then(|(old, new)| folder.strip_prefix(new.as_str()).map(|rest| format!("{old}{rest}")));
        if let Some(there) = disk_in(&root.join(old.as_deref().unwrap_or(folder))) {
            return Some(there) != is;
        }
        if folder.is_empty() {
            return false;
        }
        folder = folder_of(folder);
    }
}

/// A link whose target is said from the folder it lies in.
pub fn points_elsewhere(path: &Path) -> bool {
    std::fs::read_link(path).is_ok_and(|target| target.is_relative())
}
