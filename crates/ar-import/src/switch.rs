//! Puts a new file in the place of another, so that at no moment the library has no file, or the database names one
//! that is not there (docs/takeover.md, *Nothing is deleted*): a converted file in that of its original, and what an
//! import brings in that of a file with the same name that is kept.
//!
//! What is meant is written down first, and is on the disk itself. Then the original is kept, where that is asked for,
//! the new file gets its name, and the database follows in one transaction. If a step fails, the original is back in its
//! place at once. If the server is killed, its next start looks at the files and goes to the end, or back. An import
//! always goes back: it is done again then.
//!
//! Also a file of a download that gets a name nothing has, and what follows when the database knows it: its subtitles,
//! and the old file with another name. Each is written down before, and nothing here writes over a file that is kept.
//! Several files that change their names together are in [`crate::moves`].

use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::UNIX_EPOCH;

use ar_db::names::rename_new;
use ar_db::now;
use ar_db::rusqlite::{self, params};
use ar_lifecycle::JOB_LIBRARY_CHANGED;
use serde_json::{Value, json};

use crate::{ImportError, ImportResult, Importer, REPLACED_FOLDER};

/// The steps, in their order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum At {
    /// The file of a download gets a second name in the library. Many network disks refuse that.
    Bringing,
    /// It has it, or is copied there.
    Brought,
    /// It is written down what is meant.
    Written,
    /// The original gets a second name in the folder for kept files. Many network disks refuse that.
    Linking,
    /// The original is kept: it has a second name, or only that one.
    Kept,
    /// The new file gets its name.
    Placing,
    /// It has it.
    Placed,
    /// The original is gone from the folder, where the new file has another name.
    OldGone,
    /// The database knows the file an import brought.
    Known,
    /// A file it replaced under another name is about to go to the kept ones.
    Leaving,
    /// It is there.
    Left,
    /// It is written down what several files get for names ([`crate::moves`]).
    Meant,
    /// Whether one of them goes to another disk is looked at. A step that fails says that it does.
    Across,
    /// One of them is about to be copied to another disk, or to get a second name.
    Copying,
    /// It lies there under a hidden name.
    Copied,
    /// One of them is about to get its name.
    Renaming,
    /// It has it.
    Renamed,
    /// The database knows all of them.
    Told,
    /// What was left of one under its old name is gone.
    Cleared,
    /// One has its old name again, or its copy is gone.
    TakenBack,
}

/// What a test does at a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    Go,
    /// The step fails, as on a disk that refuses it.
    Fail,
    /// Everything ends here, as when the server is killed.
    Kill,
}

/// How much room there is on the disk of a folder. None when it cannot be told.
pub type FreeRoom = Arc<dyn Fn(&Path) -> Option<u64> + Send + Sync>;

pub type Turns = Arc<dyn Fn(At) -> Turn + Send + Sync>;

/// One switch of two files. Two at once could be at the same file.
static ONE: Mutex<()> = Mutex::new(());

/// The names of kept files are chosen, and files put there, by one alone.
pub(crate) fn one() -> MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Size and date, by which a file is known again.
pub(crate) type Mark = (i64, i64);

pub(crate) fn mark(path: &Path) -> Option<Mark> {
    let meta = std::fs::metadata(path).ok()?;
    let at = meta.modified().ok().and_then(|at| at.duration_since(UNIX_EPOCH).ok()).map_or(0, |at| at.as_millis());
    Some((meta.len() as i64, at as i64))
}

/// Some disks keep dates only to two seconds, and say so only when they are connected anew.
pub(crate) fn is(there: Option<Mark>, meant: Mark) -> bool {
    there.is_some_and(|there| there.0 == meant.0 && (there.1 - meant.1).abs() <= 2000)
}

/// What is meant, as it is written down. Paths are inside the library.
#[derive(Debug, Clone)]
struct Meant {
    id: i64,
    library: i64,
    path: String,
    becomes: String,
    working: String,
    /// Where the original is kept. None: it is not.
    kept: Option<String>,
    old: Mark,
    new: Mark,
    brought: Option<Brought>,
}

/// What an import puts in the place of another file. It is never lost: the import needs it again after a stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Brought {
    /// The file of the download itself.
    Itself,
    /// Another name of it, or a copy.
    Copy,
}

impl Brought {
    fn as_str(self) -> &'static str {
        match self {
            Brought::Itself => "itself",
            Brought::Copy => "copy",
        }
    }

    fn parse(text: &str) -> Self {
        if text == "itself" { Brought::Itself } else { Brought::Copy }
    }
}

/// A new file that takes the place of an original.
pub(crate) struct New<'a> {
    pub library: i64,
    pub root: &'a Path,
    pub path: &'a str,
    pub becomes: &'a str,
    pub working: &'a Path,
    pub keep: bool,
    pub brought: Option<Brought>,
}

/// What became of files that were between two names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Settled {
    /// The new file is in place.
    Forward,
    /// The original is.
    Back,
    /// The disk is not there now.
    Later,
}

/// The hidden names this process works at now. What is written down and is not here was left by a kill.
static AT_WORK: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);

pub(crate) fn at_work<T>(what: impl FnOnce(&mut HashSet<PathBuf>) -> T) -> T {
    what(AT_WORK.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).get_or_insert_default())
}

/// What is written down of a file that comes into a library. Paths are inside it.
#[derive(Debug, Clone)]
struct Line {
    id: i64,
    library: i64,
    /// The hidden name it may have first.
    hidden: String,
    /// The name it gets, which nothing has. None: a switch answers for that.
    becomes: Option<String>,
    /// The file of the download it is made of.
    source: PathBuf,
    of: Mark,
}

/// A hidden name in a library that is written down, as long as it is worked at.
pub(crate) struct Part {
    line: Line,
    pub path: PathBuf,
}

/// A file of a download that gets a name nothing has.
pub(crate) struct Put<'a> {
    pub library: i64,
    pub root: &'a Path,
    pub source: &'a Path,
    pub target: &'a Path,
}

/// A file that a new one with another name has replaced, and that is to go.
#[derive(Debug)]
pub(crate) struct Old {
    id: i64,
    library: i64,
    path: String,
    new: String,
    of: Mark,
    keeps: bool,
    /// The name it gets among the kept files, once that is chosen.
    kept: Option<String>,
}

impl Old {
    /// The file that is at `path` now. None: there is none, or it is not inside the library.
    pub fn of(library: i64, root: &Path, path: &str, new: &str, keeps: bool) -> Option<Self> {
        let file = crate::manual::inside(root, path)?;
        let of = mark(&file).filter(|_| file.is_file())?;
        Some(Self { id: 0, library, path: path.into(), new: new.into(), of, keeps, kept: None })
    }

    /// In the transaction that tells the database of the new one.
    pub fn write_down(&self, tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<()> {
        tx.execute(
            "INSERT INTO file_old (library_id, path, new_path, size, modified, keeps, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![self.library, self.path, self.new, self.of.0, self.of.1, self.keeps, now()],
        )?;
        Ok(())
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        at_work(|parts| parts.remove(&self.path));
    }
}

/// The file of a download, ready to take its place.
pub(crate) enum Ready {
    /// Itself, where it lies.
    Itself,
    /// Under a second name in the library, or as a copy there.
    Part(Part),
}

fn refused() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::PermissionDenied, "refused")
}

pub(crate) fn broken_off() -> ImportError {
    ImportError::Unusable("it was broken off".into())
}

/// A disk that is not connected says nothing about its files.
pub(crate) fn is_there(root: &Path) -> bool {
    std::fs::read_dir(root).is_ok_and(|mut entries| entries.next().is_some())
}

fn is_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_symlink())
}

/// The name a copy has until it is whole. Always the same for a file, so that what a kill leaves is found by it.
pub(crate) fn part_of(to: &Path) -> PathBuf {
    to.with_file_name(format!(".{}.alphareign-kept.part", crate::hidden_stem(to)))
}

/// A copy with the rights and the date of the file, whole and on the disk before it has its name, which nothing has.
pub(crate) fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    let part = part_of(to);
    let _ = std::fs::remove_file(&part);
    let done = copy_whole(from, &part).and_then(|()| rename_new(&part, to));
    if done.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    done
}

/// The same under the name it is given.
pub(crate) fn copy_whole(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::copy(from, to)?;
    crate::readable_by_all(to);
    let file = std::fs::File::options().write(true).open(to)?;
    if let Ok(at) = std::fs::metadata(from)?.modified() {
        file.set_modified(at)?;
    }
    file.sync_all()
}

/// The folders that are empty now that a kept file left them go too.
pub(crate) fn remove_kept_folders(kept: &Path, root: &Path) {
    let top = root.join(REPLACED_FOLDER);
    for folder in kept.ancestors().skip(1).take_while(|folder| **folder != top) {
        if std::fs::remove_dir(folder).is_err() {
            break;
        }
    }
    ar_db::remove_hidden_folder(&top);
}

/// The subtitles beside a file go, as far as the same lie beside another one.
pub(crate) fn drop_subtitles(kept: &Path, source: &Path) {
    let (from, to) = (source.with_extension(""), kept.with_extension(""));
    for subtitle in ar_catalog::subtitle_siblings(kept) {
        let name = subtitle.to_string_lossy().into_owned();
        if let Some(ending) = name.strip_prefix(&*to.to_string_lossy())
            && Path::new(&format!("{}{ending}", from.display())).is_file()
        {
            let _ = std::fs::remove_file(&subtitle);
        }
    }
}

impl Importer {
    /// For tests: what happens at each step.
    pub fn with_turns(mut self, turns: Turns) -> Self {
        self.turns = Some(turns);
        self
    }

    /// For tests: another measure of the free room on the disk of a folder.
    pub fn with_room(mut self, room: FreeRoom) -> Self {
        self.room = room;
        self
    }

    pub(crate) fn turn(&self, at: At) -> Result<(), Broken> {
        match self.turns.as_ref().map_or(Turn::Go, |turns| turns(at)) {
            Turn::Go => Ok(()),
            Turn::Fail => Err(Broken::Error(refused().into())),
            Turn::Kill => Err(Broken::Killed),
        }
    }

    /// Put a converted file in the place of its original. An error says that the original is where it was, or will be
    /// again with the next look. Some: in words why it was left as it is.
    pub(crate) fn switch(&self, new: New<'_>, info: Option<&Value>) -> ImportResult<Option<String>> {
        self.carry(new, |meant| self.note(meant, info))
    }

    /// Put the file of a download in the place of another, which is kept. `note` writes what the database then knows,
    /// with the path of the kept file, in the transaction that ends it. An error says that both files are where they
    /// were, or will be again with the next look.
    pub(crate) fn replace(
        &self,
        new: New<'_>,
        note: impl Fn(&rusqlite::Transaction<'_>, &str) -> rusqlite::Result<()>,
    ) -> ImportResult<()> {
        let why = self.carry(new, |meant| {
            self.db.write_through(|tx| {
                note(tx, meant.kept.as_deref().unwrap_or_default())?;
                tx.execute("DELETE FROM file_switch WHERE id = ?1", [meant.id])?;
                Ok(())
            })?;
            Ok(())
        })?;
        why.map_or(Ok(()), |why| Err(ImportError::Unusable(why)))
    }

    /// Write down a hidden name beside where a file of a download goes, before it is made; and with `places` also that
    /// the file gets the name `target`.
    fn part(&self, library: i64, root: &Path, source: &Path, target: &Path, places: bool) -> ImportResult<Part> {
        if let Err(error) = self.settle_parts() {
            tracing::warn!(%error, "what an import left that was broken off could not be looked at");
        }
        let path = crate::temp_part_path(target);
        let inside = |path: &Path| {
            let inside = path.strip_prefix(root).map(|path| path.to_string_lossy().into_owned());
            inside.map_err(|_| ImportError::Unusable("the file is not in its library".into()))
        };
        let of = mark(source).ok_or_else(|| ImportError::Unusable("the file is not there now".into()))?;
        let becomes = places.then(|| inside(target)).transpose()?;
        let line = Line { id: 0, library, hidden: inside(&path)?, becomes, source: source.into(), of };
        at_work(|parts| parts.insert(path.clone()));
        let mut part = Part { line, path };
        let line = &part.line;
        part.line.id = self.db.write_through(|tx| {
            tx.execute(
                "INSERT INTO file_part (library_id, path, becomes, source, size, modified, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![library, line.hidden, line.becomes, source.to_string_lossy(), of.0, of.1, now()],
            )?;
            Ok(tx.last_insert_rowid())
        })?;
        Ok(part)
    }

    /// Nothing is under the hidden name any more, or nothing shall be.
    fn end_part(&self, part: &Part) {
        let gone = match std::fs::remove_file(&part.path) {
            Ok(()) => true,
            Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        };
        if gone && let Err(error) = self.forget_part(part.line.id) {
            tracing::warn!(%error, "a hidden name could not be forgotten yet; the next start does it");
        }
    }

    /// The same, when no switch was written down that answers for the name.
    pub(crate) fn end_unused(&self, part: &Part) {
        let open = self.db.read().ok().and_then(|conn| {
            conn.query_row("SELECT EXISTS (SELECT 1 FROM file_part WHERE id = ?1)", [part.line.id], |r| r.get(0)).ok()
        });
        if open == Some(true) {
            self.end_part(part);
        }
    }

    fn forget_part(&self, id: i64) -> ImportResult<()> {
        self.db.write().execute("DELETE FROM file_part WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Make the file of a download under its hidden name: as a second name of it, or as a copy. None: it is itself
    /// what takes the place, as the disk knows no second names and nobody else needs it.
    fn fill(&self, source: &Path, part: &Path, stays: bool) -> Result<bool, Broken> {
        let linked = match self.turn(At::Bringing) {
            Ok(()) => std::fs::hard_link(source, part),
            Err(Broken::Error(_)) => Err(std::io::ErrorKind::Unsupported.into()),
            Err(killed) => return Err(killed),
        };
        if let Err(error) = linked {
            if !stays && error.kind() != std::io::ErrorKind::CrossesDevices {
                return Ok(false);
            }
            copy_whole(source, part).map_err(ImportError::from)?;
        }
        self.turn(At::Brought)?;
        Ok(true)
    }

    /// The file of a download, ready to take the place of another.
    pub(crate) fn bring(
        &self,
        library: i64,
        root: &Path,
        source: &Path,
        target: &Path,
        stays: bool,
    ) -> ImportResult<Ready> {
        let part = self.part(library, root, source, target, false)?;
        match self.fill(source, &part.path, stays) {
            Ok(true) => Ok(Ready::Part(part)),
            Ok(false) => {
                self.end_part(&part);
                Ok(Ready::Itself)
            }
            Err(Broken::Error(error)) => {
                self.end_part(&part);
                Err(error)
            }
            Err(Broken::Killed) => Err(broken_off()),
        }
    }

    /// Give the file of a download a name in its library that nothing has. `stays`: it is needed where it lies, too.
    /// `note` writes what the database then knows, in the transaction that ends it. An error says that nothing is in the
    /// library, or will be after the next look, and that the download has its file.
    pub(crate) fn put(
        &self,
        new: Put<'_>,
        stays: bool,
        note: impl Fn(&rusqlite::Transaction<'_>) -> rusqlite::Result<()>,
    ) -> ImportResult<()> {
        let Put { library, root, source, target } = new;
        let part = self.part(library, root, source, target, true)?;
        // Until the database has followed, no look at the disk takes the file for gone.
        let mut names = None;
        let mut place = || -> Result<(), Broken> {
            let hidden = self.fill(source, &part.path, stays)?;
            names = Some(self.lifecycle.hold_names());
            self.turn(At::Placing)?;
            match rename_new(if hidden { &part.path } else { source }, target) {
                // The download lies on another disk, and that showed only now.
                Err(error) if !hidden && !matches!(error.kind(), ErrorKind::AlreadyExists | ErrorKind::NotFound) => {
                    names = None;
                    self.fill(source, &part.path, true)?;
                    names = Some(self.lifecycle.hold_names());
                    rename_new(&part.path, target)?;
                }
                done => done?,
            }
            self.turn(At::Placed)?;
            crate::readable_by_all(target);
            self.db.write_through(|tx| {
                note(tx)?;
                tx.execute("DELETE FROM file_part WHERE id = ?1", [part.line.id])?;
                Ok(())
            })?;
            Ok(())
        };
        match place() {
            Ok(()) => {}
            Err(Broken::Killed) => return Err(broken_off()),
            Err(Broken::Error(error)) => {
                if let Err(error) = self.take_back(&part.line, root) {
                    tracing::error!(file = %target.display(), %error, "a new file could not be taken back yet; it is tried again");
                }
                return Err(error);
            }
        }
        drop(names);
        self.known_now()?;
        if !stays && source.exists() {
            std::fs::remove_file(source)?;
        }
        Ok(())
    }

    /// The database knows the new file.
    pub(crate) fn known_now(&self) -> ImportResult<()> {
        self.turn(At::Known).map_err(ended)
    }

    /// Take back what a kill left of files that came into a library: what is under a hidden name, and what has its name
    /// already and is not known to the database.
    pub(crate) fn settle_parts(&self) -> ImportResult<()> {
        let lines: Vec<Line> = {
            let conn = self.db.read()?;
            let mut stmt = conn
                .prepare("SELECT id, library_id, path, becomes, source, size, modified FROM file_part ORDER BY id")?;
            stmt.query_map([], |r| {
                Ok(Line {
                    id: r.get(0)?,
                    library: r.get(1)?,
                    hidden: r.get(2)?,
                    becomes: r.get(3)?,
                    source: r.get::<_, String>(4)?.into(),
                    of: (r.get(5)?, r.get(6)?),
                })
            })?
            .collect::<rusqlite::Result<_>>()?
        };
        for line in lines {
            let root = self.catalog.library_path(&self.catalog.library(line.library)?);
            if at_work(|parts| parts.contains(&root.join(&line.hidden))) {
                continue;
            }
            // Its work ended since the lines were read: the name is another's matter now.
            let open: bool =
                self.db
                    .read()?
                    .query_row("SELECT EXISTS (SELECT 1 FROM file_part WHERE id = ?1)", [line.id], |r| r.get(0))?;
            if open && let Err(error) = self.take_back(&line, &root) {
                tracing::warn!(file = %line.hidden, %error, "what a broken off import left could not be taken back yet");
            }
        }
        Ok(())
    }

    /// Take back one file that did not come to its end. Only what was written down, and only beside the file it was made
    /// of, or by giving that its place back: else it may be the last copy there is, and stays.
    fn take_back(&self, line: &Line, root: &Path) -> ImportResult<()> {
        if !is_there(root) {
            return Ok(());
        }
        let Line { source, of, .. } = line;
        let stays = |path: &str| {
            tracing::warn!(file = %path, "an import was broken off, and the file of its download is not there; what came of it stays");
            Ok(())
        };
        if let Some(becomes) = &line.becomes {
            let target = root.join(becomes);
            if crate::is_one_file(source, &target) || is(mark(&target), *of) {
                if is(mark(source), *of) {
                    std::fs::remove_file(&target)?;
                } else if std::fs::symlink_metadata(source).is_err() && source.parent().is_some_and(Path::is_dir) {
                    crate::move_new(&target, source)?;
                } else {
                    return stays(becomes);
                }
                tracing::info!(file = %becomes, "took back what a broken off import had put in place");
            }
        }
        let hidden = root.join(&line.hidden);
        if std::fs::symlink_metadata(&hidden).is_ok() {
            if !is(mark(source), *of) {
                return stays(&line.hidden);
            }
            std::fs::remove_file(&hidden)?;
            tracing::info!(file = %line.hidden, "removed what a broken off import left");
        }
        self.forget_part(line.id)
    }

    /// Before the import of the download in `folder`: what was broken off is settled, and its files are in it again.
    pub(crate) async fn settle_before(&self, folder: &Path) -> ImportResult<()> {
        let open = |conn: &rusqlite::Connection| -> rusqlite::Result<bool> {
            conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM file_part) OR EXISTS (SELECT 1 FROM file_switch)
                     OR EXISTS (SELECT 1 FROM file_old) OR EXISTS (SELECT 1 FROM file_beside)
                     OR EXISTS (SELECT 1 FROM file_move)",
                [],
                |r| r.get(0),
            )
        };
        if !open(&*self.db.read()?)? {
            return Ok(());
        }
        self.settle_switches().await?;
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT source FROM file_part WHERE becomes IS NOT NULL
             UNION SELECT working FROM file_switch WHERE brought = 'itself'
             UNION SELECT s.path FROM file_move_step s JOIN file_move m ON m.id = s.move_id
                    WHERE s.from_library IS NULL AND NOT m.known",
        )?;
        let files = stmt.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        // It is in a library that is not there now. Without it the import would take the download for a bad one.
        if files.iter().map(Path::new).any(|file| file.starts_with(folder) && !file.exists()) {
            return Err(std::io::Error::other("the library a file of this download went to is not there now").into());
        }
        Ok(())
    }

    /// Lay the subtitles that came with a video beside it.
    pub(crate) fn settle_beside(&self) -> ImportResult<()> {
        let _one = one();
        let open: Vec<(i64, i64, String, String, bool)> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare("SELECT id, library_id, path, source, stays FROM file_beside ORDER BY id")?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
                .collect::<rusqlite::Result<_>>()?
        };
        for (id, library, path, source, stays) in open {
            let root = self.catalog.library_path(&self.catalog.library(library)?);
            if !is_there(&root) {
                continue;
            }
            let (source, beside) = (Path::new(&source), root.join(&path));
            // It can be there already, and a kill came before the line went. The hidden name is always the same, so that
            // what a kill leaves of it is written on.
            if crate::rename::same_entry(source, &beside) {
                // At most other letters.
                if let Err(error) = rename_new(source, &beside) {
                    tracing::debug!(file = %source.display(), %error, "a subtitle file keeps its name");
                }
            } else if source.exists() {
                let part = part_of(&beside);
                let placed = copy_whole(source, &part).and_then(|()| std::fs::rename(&part, &beside));
                match placed {
                    Ok(()) if !stays => drop(std::fs::remove_file(source)),
                    Ok(()) => {}
                    Err(error) => {
                        let _ = std::fs::remove_file(&part);
                        tracing::warn!(file = %source.display(), %error, "a subtitle file could not be put in the library");
                    }
                }
            }
            self.db.write().execute("DELETE FROM file_beside WHERE id = ?1", [id])?;
        }
        Ok(())
    }

    /// Take the files from a library that new ones under other names have replaced: to the kept ones, or for good.
    pub(crate) fn settle_old(&self) -> ImportResult<()> {
        let _one = one();
        let open: Vec<Old> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT id, library_id, path, new_path, size, modified, keeps, kept FROM file_old ORDER BY id",
            )?;
            stmt.query_map([], |r| {
                Ok(Old {
                    id: r.get(0)?,
                    library: r.get(1)?,
                    path: r.get(2)?,
                    new: r.get(3)?,
                    of: (r.get(4)?, r.get(5)?),
                    keeps: r.get(6)?,
                    kept: r.get(7)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?
        };
        for old in open {
            match self.put_away(&old) {
                Ok(()) => {}
                Err(Broken::Error(error)) => {
                    tracing::warn!(file = %old.path, %error, "a replaced file could not be put away; it stays where it is, and is tried again");
                }
                Err(killed) => return Err(ended(killed)),
            }
        }
        Ok(())
    }

    fn put_away(&self, old: &Old) -> Result<(), Broken> {
        let root = self.catalog.library_path(&self.catalog.library(old.library).map_err(ImportError::from)?);
        if !is_there(&root) {
            return Ok(());
        }
        let (file, new) = (root.join(&old.path), root.join(&old.new));
        let known = |kept: &str| {
            self.db.write_through(|tx| {
                crate::kept::note_kept(tx, old.library, &old.path, kept)?;
                tx.execute("DELETE FROM file_old WHERE id = ?1", [old.id])?;
                Ok(())
            })
        };
        // It was moved, and the records do not say so yet.
        if let Some(kept) = &old.kept
            && is(mark(&root.join(kept)), old.of)
            && mark(&file).is_none()
        {
            return Ok(known(kept)?);
        }
        // It holds another episode too, which has no other file; it is another file by now; or it is the new one with
        // other letters, on a disk that does not tell them apart. Then it stays.
        let used: bool = self.db.read()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM media_file WHERE library_id = ?1 AND path = ?2 AND deleted_at IS NULL)",
            params![old.library, old.path],
            |r| r.get(0),
        )?;
        let stays = used || !is(mark(&file), old.of) || !new.is_file() || crate::rename::same_entry(&file, &new);
        if stays || !old.keeps {
            if !stays {
                crate::remove_with_subtitles(&file);
            }
            self.db.write().execute("DELETE FROM file_old WHERE id = ?1", [old.id])?;
            return Ok(());
        }
        let kept = match &old.kept {
            // Its subtitles may be there already.
            Some(kept) if std::fs::symlink_metadata(root.join(kept)).is_err() => kept.clone(),
            _ => {
                let day = root.join(REPLACED_FOLDER).join(crate::manual::day_name(now()));
                let kept = self.kept_name(&root, &old.path, &day)?;
                let kept = kept.strip_prefix(&root).unwrap_or(&kept).to_string_lossy().into_owned();
                self.db.write_through(|tx| {
                    tx.execute("UPDATE file_old SET kept = ?1 WHERE id = ?2", params![kept, old.id])
                })?;
                kept
            }
        };
        self.turn(At::Leaving)?;
        crate::move_with_subtitles(&file, &root.join(&kept))?;
        self.turn(At::Left)?;
        Ok(known(&kept)?)
    }

    /// Write down what is meant.
    fn begin(&self, new: &New<'_>, source: &Path) -> ImportResult<Meant> {
        let inside = |path: &Path| path.strip_prefix(new.root).map(|path| path.to_string_lossy().into_owned());
        let outside = |_| ImportError::Unusable("the file is not in its library".into());
        let gone = || ImportError::Unusable("the file is not there now".into());
        // Else a power cut could leave its name without what is in it.
        std::fs::File::options().write(true).open(new.working)?.sync_all()?;
        let kept = match new.keep {
            true => {
                let day = new.root.join(REPLACED_FOLDER).join(crate::manual::day_name(now()));
                Some(self.kept_name(new.root, new.path, &day)?)
            }
            false => None,
        };
        let mut meant = Meant {
            id: 0,
            library: new.library,
            path: new.path.into(),
            becomes: new.becomes.into(),
            working: match new.brought {
                // It lies in the folder of the download.
                Some(Brought::Itself) => new.working.to_string_lossy().into_owned(),
                _ => inside(new.working).map_err(outside)?,
            },
            kept: kept.as_deref().map(inside).transpose().map_err(outside)?,
            old: mark(source).ok_or_else(gone)?,
            new: mark(new.working).ok_or_else(gone)?,
            brought: new.brought,
        };
        meant.id = self.db.write_through(|tx| {
            tx.execute(
                "INSERT INTO file_switch (library_id, path, becomes, working, kept, old_size, old_modified, new_size, new_modified, brought, at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    meant.library, meant.path, meant.becomes, meant.working, meant.kept,
                    meant.old.0, meant.old.1, meant.new.0, meant.new.1, meant.brought.map(Brought::as_str), now()
                ],
            )?;
            let id = tx.last_insert_rowid();
            // From here on this line answers for its name.
            tx.execute("DELETE FROM file_part WHERE library_id = ?1 AND path = ?2", params![meant.library, meant.working])?;
            Ok(id)
        })?;
        Ok(meant)
    }

    fn carry(&self, new: New<'_>, finish: impl Fn(&Meant) -> ImportResult<()>) -> ImportResult<Option<String>> {
        let _one = one();
        let source = new.root.join(new.path);
        let mut meant = self.begin(&new, &source)?;
        // From the moment a name changes until the database has followed, no look at the disk takes a file for gone.
        let mut names = None;
        let why = match self.steps(&mut meant, new.root, &mut names) {
            Ok(None) => match finish(&meant) {
                Ok(()) => return Ok(None),
                Err(error) => Err(error),
            },
            Ok(Some(why)) => Ok(Some(why)),
            Err(Broken::Killed) => return Err(broken_off()),
            Err(Broken::Error(error)) => Err(error),
        };
        let _names = names.unwrap_or_else(|| self.lifecycle.hold_names());
        match self.settle(&meant, new.root) {
            // It failed when the new file was in place already.
            Ok(Settled::Forward) => return Ok(None),
            Ok(Settled::Later) => {
                tracing::error!(file = %source.display(), "the disk went away while a new file was put in place; the next look settles it");
            }
            Ok(_) => {}
            Err(error) => {
                tracing::error!(file = %source.display(), %error, "an original could not be put back yet; it is tried again");
            }
        }
        why
    }

    /// The steps on the disk. Some: why nothing was done.
    fn steps<'a>(
        &'a self,
        meant: &mut Meant,
        root: &Path,
        names: &mut Option<MutexGuard<'a, ()>>,
    ) -> Result<Option<String>, Broken> {
        let (source, target, working) = (root.join(&meant.path), root.join(&meant.becomes), root.join(&meant.working));
        let kept = meant.kept.as_ref().map(|kept| root.join(kept));
        // Somebody else put a file there since the name was chosen: it is not ours, and nothing is done.
        let mut taken = |error: std::io::Error| {
            meant.kept = None;
            Broken::from(error)
        };
        self.turn(At::Written)?;
        // Where the disk can do it, the original has both names until the new file takes its place. A file that is only
        // a link is kept as the file it leads to.
        let mut safe = kept.is_none();
        if let Some(kept) = &kept {
            let refuses = match self.turn(At::Linking) {
                Ok(()) => false,
                Err(Broken::Error(_)) => true,
                Err(killed) => return Err(killed),
            };
            if is_link(&source) {
                self.copied(&source, kept)?;
                safe = true;
            } else if !refuses {
                safe = match std::fs::hard_link(&source, kept) {
                    Ok(()) => true,
                    // Never by the other way then: that is for disks without second names.
                    Err(error) if error.kind() == ErrorKind::AlreadyExists => return Err(taken(error)),
                    Err(_) => false,
                };
            }
        }
        *names = Some(self.lifecycle.hold_names());
        if let Some(kept) = kept.as_ref().filter(|_| !safe)
            && let Err(error) = rename_new(&source, kept)
        {
            if error.kind() == ErrorKind::AlreadyExists {
                return Err(taken(error));
            }
            // To another disk it is copied, and stays where it is meanwhile. Nobody waits for that.
            *names = None;
            self.copied(&source, kept)?;
            *names = Some(self.lifecycle.hold_names());
        }
        if let Some(kept) = &kept {
            crate::copy_subtitles(&source, kept);
        }
        self.turn(At::Kept)?;
        if meant.brought.is_none()
            && let Some(why) = self.left_alone(meant)?
        {
            return Ok(Some(why));
        }
        self.turn(At::Placing)?;
        if target == source || crate::rename::same_entry(&source, &target) {
            std::fs::rename(&working, &target)?;
        } else if let Err(error) = rename_new(&working, &target) {
            if error.kind() == ErrorKind::AlreadyExists {
                return Ok(Some("another file has the name it would get, so it was left as it is".into()));
            }
            return Err(error.into());
        }
        self.turn(At::Placed)?;
        remove_old(&source, &target, meant)?;
        self.turn(At::OldGone)?;
        Ok(None)
    }

    /// Keep the original as a copy, when there is room for it.
    fn copied(&self, source: &Path, kept: &Path) -> Result<(), Broken> {
        let bytes = std::fs::metadata(source).map_err(ImportError::from)?.len();
        if (self.room)(kept.parent().unwrap_or(kept)).is_some_and(|free| free < self.room_to_keep(bytes, None)) {
            return Err(Broken::Error(ImportError::Unusable("there is no room to keep the original".into())));
        }
        copy(source, kept).map_err(|error| Broken::Error(error.into()))
    }

    /// Whether somebody gave the file another name, or took it back, while it was converted.
    fn left_alone(&self, meant: &Meant) -> ImportResult<Option<String>> {
        let items: Vec<i64> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT DISTINCT item_id FROM media_file WHERE library_id = ?1 AND path = ?2 AND deleted_at IS NULL",
            )?;
            stmt.query_map(params![meant.library, meant.path], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        if items.is_empty() {
            return Ok(Some("the file was removed or renamed while it was converted".into()));
        }
        for item in items {
            if let Some(why) = ar_db::hands_off::reason_for_item(&*self.db.read()?, item)? {
                return Ok(Some(why));
            }
        }
        Ok(None)
    }

    /// The database follows: the original as a file that was replaced, for each item it is of, so that it can be put
    /// back, and the new file in its place. All of it, or nothing.
    fn note(&self, meant: &Meant, info: Option<&Value>) -> ImportResult<()> {
        self.db.write_through(|tx| {
            if let Some(kept) = &meant.kept {
                let rows: Vec<i64> = tx
                    .prepare("SELECT id FROM media_file WHERE library_id = ?1 AND path = ?2 AND deleted_at IS NULL")?
                    .query_map(params![meant.library, meant.path], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                for id in rows {
                    // The new file is the newer row.
                    tx.execute(
                        "INSERT INTO media_file (item_id, library_id, path, size_bytes, quality, release_name, release_group, added_at)
                         SELECT item_id, library_id, path, size_bytes, quality, release_name, release_group, added_at
                           FROM media_file WHERE id = ?1",
                        [id],
                    )?;
                    tx.execute(
                        "UPDATE media_file SET deleted_at = ?2, converted_at = ?2, kept_path = ?3 WHERE id = ?1",
                        params![id, now(), kept],
                    )?;
                }
            }
            // A file that holds two episodes has a row for each: all of them follow the file.
            tx.execute(
                "UPDATE media_file SET converted_at = ?1, path = ?2, size_bytes = ?3, media_info = coalesce(?4, media_info)
                  WHERE library_id = ?5 AND path = ?6 AND deleted_at IS NULL",
                params![now(), meant.becomes, meant.new.0, info.map(Value::to_string), meant.library, meant.path],
            )?;
            tx.execute("DELETE FROM file_switch WHERE id = ?1", [meant.id])?;
            Ok(())
        })?;
        if let Err(error) = self.jobs.enqueue(JOB_LIBRARY_CHANGED, json!({"libraryId": meant.library}), 5) {
            tracing::warn!(%error, "the library cannot be looked through yet");
        }
        Ok(())
    }

    /// Look where the files are, and go to the end when the new one is in place, else back to the original.
    fn settle(&self, meant: &Meant, root: &Path) -> ImportResult<Settled> {
        if !is_there(root) {
            return Ok(Settled::Later);
        }
        let (source, target, working) = (root.join(&meant.path), root.join(&meant.becomes), root.join(&meant.working));
        let kept = meant.kept.as_ref().map(|kept| root.join(kept));
        let is_kept = kept.as_ref().is_none_or(|kept| is(mark(kept), meant.old));
        // The new file has its name when it has no other any more.
        let is_placed = is(mark(&target), meant.new) && mark(&working).is_none() && is_kept;
        if is_placed && meant.brought.is_some() {
            rename_new(&target, &working)?;
        } else if is_placed {
            remove_old(&source, &target, meant)?;
            self.note(meant, None)?;
            return Ok(Settled::Forward);
        }
        if let Some(kept) = &kept {
            // A copy that did not get whole: the file it was made of is still there.
            for (of, to) in [(&source, kept), (kept, &source)] {
                if of.is_file() {
                    let _ = std::fs::remove_file(part_of(to));
                }
            }
            let there = mark(&source);
            if there.is_none() && is(mark(kept), meant.old) {
                crate::move_new(kept, &source)?;
            } else if is(there, meant.old) && (crate::is_one_file(&source, kept) || is(mark(kept), meant.old)) {
                std::fs::remove_file(kept)?;
            }
            drop_subtitles(kept, &source);
            remove_kept_folders(kept, root);
        }
        // Only beside the original. Else it may be the last one there is.
        if meant.brought != Some(Brought::Itself) && source.is_file() && is(mark(&working), meant.new) {
            std::fs::remove_file(&working)?;
        }
        self.db.write().execute("DELETE FROM file_switch WHERE id = ?1", [meant.id])?;
        Ok(Settled::Back)
    }

    /// Settle what a stop of the server left between two names. Before anything looks for files, and before each run of
    /// the converter.
    pub async fn settle_switches(&self) -> ImportResult<()> {
        if let Err(error) = self.settle_parts() {
            tracing::error!(%error, "what an import left that was broken off could not be looked at");
        }
        if let Err(error) = self.settle_beside() {
            tracing::error!(%error, "subtitles that came with a video could not be laid beside it");
        }
        if let Err(error) = self.settle_old() {
            tracing::error!(%error, "the files that new ones have replaced could not be looked at");
        }
        if let Err(error) = self.settle_moves() {
            tracing::error!(%error, "files that were given new names when the server stopped could not be looked at");
        }
        let mut placed = Vec::new();
        {
            let _one = one();
            let open: Vec<Meant> = {
                let conn = self.db.read()?;
                let mut stmt = conn.prepare(
                    "SELECT id, library_id, path, becomes, working, kept, old_size, old_modified, new_size, new_modified, brought
                       FROM file_switch ORDER BY id",
                )?;
                stmt.query_map([], |r| {
                    Ok(Meant {
                        id: r.get(0)?,
                        library: r.get(1)?,
                        path: r.get(2)?,
                        becomes: r.get(3)?,
                        working: r.get(4)?,
                        kept: r.get(5)?,
                        old: (r.get(6)?, r.get(7)?),
                        new: (r.get(8)?, r.get(9)?),
                        brought: r.get::<_, Option<String>>(10)?.as_deref().map(Brought::parse),
                    })
                })?
                .collect::<rusqlite::Result<_>>()?
            };
            for meant in open {
                let root = self.catalog.library_path(&self.catalog.library(meant.library)?);
                let _names = self.lifecycle.hold_names();
                match self.settle(&meant, &root) {
                    Ok(Settled::Forward) => placed.push((meant.library, root.join(&meant.becomes), meant.becomes)),
                    Ok(Settled::Back) => {
                        tracing::info!(file = %meant.path, "putting a new file in place was broken off; the one from before is there")
                    }
                    Ok(Settled::Later) => {
                        tracing::warn!(file = %meant.path, "putting a new file in place was broken off, and its library is not there now")
                    }
                    // The others are looked at all the same.
                    Err(error) => {
                        tracing::error!(file = %meant.path, %error, "putting a new file in place was broken off, and that is not settled")
                    }
                }
            }
        }
        for (library, file, path) in placed {
            tracing::info!(file = %path, "a conversion was broken off; the new file is in its place");
            if let Some(info) = (self.read_facts)(file).await.map(|facts| facts.to_json()) {
                self.db.write().execute(
                    "UPDATE media_file SET media_info = ?1 WHERE library_id = ?2 AND path = ?3 AND deleted_at IS NULL",
                    params![info.to_string(), library, path],
                )?;
            }
        }
        Ok(())
    }
}

/// The original goes from the folder when the new file has another name. On a disk that does not tell letters apart both
/// can be one, and then it is the new file that stands there.
fn remove_old(source: &PathBuf, target: &PathBuf, meant: &Meant) -> ImportResult<()> {
    if source == target {
        return Ok(());
    }
    if crate::rename::same_entry(source, target) {
        // It kept the letters of the original's name. The database has the others.
        std::fs::rename(source, target)?;
    } else if is(mark(source), meant.old) && !is(mark(source), meant.new) {
        std::fs::remove_file(source)?;
    }
    Ok(())
}

pub(crate) enum Broken {
    Error(ImportError),
    Killed,
}

pub(crate) fn ended(broken: Broken) -> ImportError {
    match broken {
        Broken::Error(error) => error,
        Broken::Killed => broken_off(),
    }
}

impl<E: Into<ImportError>> From<E> for Broken {
    fn from(error: E) -> Self {
        Self::Error(error.into())
    }
}
