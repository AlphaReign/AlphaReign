//! Several files and folders that change their names together: a title that is renamed, an old file that is put back by
//! hand, a title that goes to another library, and the tracks of an album. It is the same as with one file (see
//! [`crate::switch`], whose steps, marks and next look these are): what is meant is written down first, and there is one
//! rule. Until the database knows the new names, a stop or an error takes everything back, from the last name to the
//! first. From then on only what is left over is cleared away.
//!
//! What goes to another disk is copied under a hidden name first, and the file it is made of goes at the end, so at no
//! moment there is none. Nothing is written over, in neither direction. What is not what was written down stays.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use ar_db::names::{Stands, rename_new, stands};
use ar_db::now;
use ar_db::rusqlite::{self, params};

use crate::rename::same_entry;
use crate::switch::{At, Broken, Mark, at_work, broken_off, copy_whole, ended, is, is_there, mark, one, part_of};
use crate::{ImportError, ImportResult, Importer, REPLACED_FOLDER};

/// A place in a library, or anywhere: of a file of a download.
#[derive(Debug, Clone)]
pub(crate) struct Spot {
    library: Option<i64>,
    root: PathBuf,
    pub path: String,
}

impl Spot {
    pub fn inside(library: i64, root: &Path, path: &str) -> Self {
        Self { library: Some(library), root: root.into(), path: path.into() }
    }

    /// The same for a whole path in the library.
    pub fn of(library: i64, root: &Path, file: &Path) -> ImportResult<Self> {
        let outside = |_| ImportError::Unusable("the file is not in its library".into());
        Ok(Self::inside(library, root, &file.strip_prefix(root).map_err(outside)?.to_string_lossy()))
    }

    pub fn download(file: &Path) -> Self {
        Self { library: None, root: PathBuf::new(), path: file.to_string_lossy().into_owned() }
    }

    pub fn full(&self) -> PathBuf {
        self.root.join(&self.path)
    }

    /// The folder of ours that hides files from others, when it is in one.
    fn hidden_top(&self) -> Option<PathBuf> {
        let top = self.path.split('/').next().filter(|top| top.starts_with(".alphareign-"))?;
        self.library.map(|_| self.root.join(top))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Open,
    Copied,
    Freed,
}

impl State {
    fn as_str(self) -> &'static str {
        match self {
            State::Open => "open",
            State::Copied => "copied",
            State::Freed => "freed",
        }
    }

    fn parse(text: &str) -> Self {
        match text {
            "copied" => State::Copied,
            "freed" => State::Freed,
            _ => State::Open,
        }
    }
}

/// One file or folder and its new name.
#[derive(Debug, Clone)]
pub(crate) struct Step {
    id: i64,
    pub from: Spot,
    pub to: Spot,
    folder: bool,
    of: Mark,
    copy: Option<Mark>,
    state: State,
    stays: bool,
    drops: bool,
    made: usize,
    /// Its copy is changed before it gets its name.
    changes: bool,
    /// It may stay where it is when it cannot go: subtitles.
    may_stay: bool,
}

impl Step {
    pub fn new(from: Spot, to: Spot) -> Self {
        Self {
            id: 0,
            from,
            to,
            folder: false,
            of: (0, 0),
            copy: None,
            state: State::Open,
            stays: false,
            drops: false,
            made: 0,
            changes: false,
            may_stay: false,
        }
    }

    pub fn stays(self, stays: bool) -> Self {
        Self { stays, ..self }
    }

    pub fn drops(self) -> Self {
        Self { drops: true, ..self }
    }

    pub fn changes(self, changes: bool) -> Self {
        Self { changes, ..self }
    }

    fn may_stay(self) -> Self {
        Self { may_stay: true, ..self }
    }

    /// The steps for the subtitles of this video, which go along under its new name.
    pub fn subtitles(&self) -> Vec<Step> {
        let (file, stem) = (self.from.full(), self.from.full().with_extension(""));
        let to = self.to.path.rsplit_once('.').map_or(self.to.path.as_str(), |(to, _)| to);
        let all = ar_catalog::subtitle_siblings(&file).into_iter().filter_map(|subtitle| {
            let name = subtitle.to_string_lossy().into_owned();
            let ending = name.strip_prefix(&*stem.to_string_lossy())?;
            let from = match self.from.library {
                Some(library) => Spot::of(library, &self.from.root, &subtitle).ok()?,
                None => Spot::download(&subtitle),
            };
            Some(Step::new(from, Spot { path: format!("{to}{ending}"), ..self.to.clone() }).may_stay())
        });
        all.collect()
    }

    fn hidden(&self) -> PathBuf {
        part_of(&self.to.full())
    }

    /// Whether what is at the new name is what was brought there.
    fn is_ours(&self, there: &Path) -> bool {
        self.folder || is(mark(there), self.copy.unwrap_or(self.of)) || is(mark(there), self.of)
    }

    fn says(&self) -> String {
        format!("{} → {}", self.from.path, self.to.path)
    }
}

struct Group {
    id: i64,
    tidies: bool,
    steps: Vec<Step>,
    /// The names this process works at, until it ends.
    at_work: Vec<PathBuf>,
}

/// What is written down and not done.
struct OpenMove {
    id: i64,
    known: bool,
    tidies: bool,
}

impl Drop for Group {
    fn drop(&mut self) {
        at_work(|names| names.retain(|name| !self.at_work.contains(name)));
    }
}

fn exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

fn is_folder(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
}

/// Whether a file would have to be copied to get there.
fn is_other_disk(from: &Path, to: &Path) -> bool {
    let to = to.ancestors().skip(1).find(|folder| folder.is_dir());
    // The name is in the folder above it, also where it leads to another disk.
    matches!((from.parent(), to), (Some(from), Some(to)) if on_two_disks(from, to))
}

fn on_two_disks(from: &Path, to: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        matches!((std::fs::metadata(from), std::fs::metadata(to)), (Ok(from), Ok(to)) if from.dev() != to.dev())
    }
    #[cfg(not(unix))]
    {
        let _ = (from, to);
        false
    }
}

/// What a Mac keeps beside a file on a disk that has no place for it. It comes and goes with the file.
fn goes_with_another(folder: &Path, name: &std::ffi::OsStr) -> bool {
    name.to_string_lossy().strip_prefix("._").is_some_and(|name| exists(&folder.join(name)))
}

/// Copy a folder with everything in it.
fn copy_folder(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let (old, new) = (entry.path(), to.join(entry.file_name()));
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            return Err(std::io::Error::new(
                ErrorKind::InvalidInput,
                format!("{} is a link, which cannot go to another disk", old.display()),
            ));
        }
        if kind.is_dir() {
            copy_folder(&old, &new)?;
        } else if !goes_with_another(from, &entry.file_name()) {
            copy_whole(&old, &new)?;
        }
    }
    Ok(())
}

/// Remove the files of a folder that lie in another one just so, and the folders that leaves empty. Whatever came into it
/// meanwhile stays.
fn remove_same(folder: &Path, other: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let (here, there) = (entry.path(), other.join(entry.file_name()));
        let kind = entry.file_type()?;
        if kind.is_dir() {
            remove_same(&here, &there)?;
        } else if kind.is_file() && mark(&there).is_some_and(|of| is(mark(&here), of)) {
            std::fs::remove_file(&here)?;
        }
    }
    // Some disks keep what belonged to the files, which are gone now.
    for entry in std::fs::read_dir(folder)?.flatten() {
        let name = entry.file_name();
        let of = name.to_string_lossy().strip_prefix("._").map(|name| (folder.join(name), other.join(name)));
        if of.is_some_and(|(here, there)| !exists(&here) && exists(&there)) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    if let Err(error) = std::fs::remove_dir(folder) {
        tracing::warn!(folder = %folder.display(), %error, "a folder that was copied to another disk stays, as something is left in it");
    }
    Ok(())
}

/// Lay everything in a folder back into another one, as far as nothing has its name there.
fn merge_back(folder: &Path, into: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let (here, there) = (entry.path(), into.join(entry.file_name()));
        if !exists(&there) {
            rename_new(&here, &there)?;
        } else if is_folder(&here) && is_folder(&there) {
            merge_back(&here, &there)?;
        } else if exists(&here) {
            tracing::warn!(file = %here.display(), "a file could not go back, as its name is taken; it stays");
        }
    }
    let _ = std::fs::remove_dir(folder);
    Ok(())
}

/// Remove a file, a copy of a folder that was never in use, or nothing.
fn remove_hidden(hidden: &Path) -> std::io::Result<()> {
    let done = if is_folder(hidden) { std::fs::remove_dir_all(hidden) } else { std::fs::remove_file(hidden) };
    match done {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// The folders above a path that are empty go, up to the root, and at most so many.
fn remove_empty_above(path: &Path, root: &Path, most: usize) {
    for folder in path.ancestors().skip(1).take_while(|folder| *folder != root && folder.starts_with(root)).take(most) {
        if std::fs::remove_dir(folder).is_err() {
            break;
        }
    }
}

/// In the transaction that tells the database of a file: where it came from, until that is gone.
pub(crate) fn write_left_over(
    tx: &rusqlite::Transaction<'_>,
    library: i64,
    source: &Path,
    of: Mark,
    becomes: &str,
) -> rusqlite::Result<()> {
    tx.execute("INSERT INTO file_move (known, at) VALUES (1, ?1)", [now()])?;
    tx.execute(
        "INSERT INTO file_move_step (move_id, path, library_id, becomes, size, modified, state)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'copied')",
        params![tx.last_insert_rowid(), source.to_string_lossy(), library, becomes, of.0, of.1],
    )?;
    Ok(())
}

impl Importer {
    /// Give files and folders their new names, all of them or none. `change` changes the copy of a step that asks for it.
    /// `note` writes what the database then knows, in the transaction that ends it. An error says that everything has its
    /// old name, or will have with the next look.
    pub(crate) fn together(
        &self,
        steps: Vec<Step>,
        tidies: bool,
        change: &dyn Fn(&Path) -> Result<(), String>,
        note: impl FnOnce(&rusqlite::Transaction<'_>) -> rusqlite::Result<()>,
    ) -> ImportResult<()> {
        let group = self.write_moves(steps, tidies)?;
        self.carry_moves(group, change, note)
    }

    /// The same, when names among the kept files were chosen: that is over once they are written down.
    pub(crate) fn together_chosen(
        &self,
        steps: Vec<Step>,
        tidies: bool,
        chosen: std::sync::MutexGuard<'static, ()>,
        change: &dyn Fn(&Path) -> Result<(), String>,
        note: impl FnOnce(&rusqlite::Transaction<'_>) -> rusqlite::Result<()>,
    ) -> ImportResult<()> {
        let group = self.write_moves(steps, tidies)?;
        drop(chosen);
        self.carry_moves(group, change, note)
    }

    fn carry_moves(
        &self,
        mut group: Group,
        change: &dyn Fn(&Path) -> Result<(), String>,
        note: impl FnOnce(&rusqlite::Transaction<'_>) -> rusqlite::Result<()>,
    ) -> ImportResult<()> {
        let mut names = None;
        match self.names_change(&mut group, change, note, &mut names) {
            Ok(()) => {}
            Err(Broken::Killed) => return Err(broken_off()),
            Err(Broken::Error(error)) => {
                let _names = names.unwrap_or_else(|| self.lifecycle.hold_names());
                match self.take_all_back(&mut group) {
                    Ok(true) => {}
                    Ok(false) => {
                        tracing::error!("files that got new names could not all go back yet; it is tried again")
                    }
                    Err(Broken::Error(error)) => {
                        tracing::error!(%error, "files that got new names could not go back yet; it is tried again");
                    }
                    Err(killed) => return Err(ended(killed)),
                }
                return Err(error);
            }
        }
        drop(names);
        match self.turn(At::Told).and_then(|()| self.clear_left_over(&mut group)) {
            Err(Broken::Killed) => Err(broken_off()),
            Err(Broken::Error(error)) => {
                tracing::warn!(%error, "what is left under old names could not be cleared away yet; it is tried again");
                Ok(())
            }
            Ok(()) => Ok(()),
        }
    }

    /// Write down what is meant. Nothing that is there has one of the new names, unless it leaves before.
    fn write_moves(&self, mut steps: Vec<Step>, tidies: bool) -> ImportResult<Group> {
        let names: Vec<PathBuf> =
            steps.iter().flat_map(|step| [step.from.full(), step.to.full(), step.hidden()]).collect();
        let free = at_work(|all| {
            let free = !names.iter().any(|name| all.iter().any(|one| one.starts_with(name) || name.starts_with(one)));
            if free {
                all.extend(names.iter().cloned());
            }
            free
        });
        if !free {
            return Err(ImportError::Refused("Its files are being moved right now. Try again in a moment.".into()));
        }
        let mut group = Group { id: 0, tidies, steps: Vec::new(), at_work: names };
        // Nor what could not go back yet: the records do not say where that is.
        for open in self.open_moves()?.into_iter().filter(|open| !open.known) {
            let same = |step: &Step| {
                let of = [step.from.full(), step.to.full()];
                group.at_work.iter().any(|name| of.iter().any(|one| one.starts_with(name) || name.starts_with(one)))
            };
            if self.steps_of(open.id)?.iter().any(same) {
                return Err(ImportError::Refused(
                    "Its files were being moved when that was broken off, and could not go back yet.".into(),
                ));
            }
        }
        let mut at = 0;
        while at < steps.len() {
            let (from, to) = (steps[at].from.full(), steps[at].to.full());
            // Two videos can have one name before their ending, and the subtitles are those of both.
            if steps[at].may_stay && steps[..at].iter().any(|step| step.from.full() == from) {
                steps.remove(at);
                continue;
            }
            let gone = || std::io::Error::new(ErrorKind::NotFound, format!("{} is not there", steps[at].from.path));
            let leaves = |step: &Step| step.from.full() == to || same_entry(&step.from.full(), &to);
            if exists(&to) && !same_entry(&from, &to) && !steps[..at].iter().any(leaves) {
                let taken = format!("{} is there already", steps[at].to.path);
                if steps[at].may_stay {
                    tracing::warn!(file = %steps[at].from.path, "a subtitle file stays where it is: {taken}");
                    steps.remove(at);
                    continue;
                }
                return Err(std::io::Error::new(ErrorKind::AlreadyExists, taken).into());
            }
            let folder = is_folder(&from);
            let of = if folder { (0, 0) } else { mark(&from).ok_or_else(gone)? };
            let made = to.ancestors().skip(1).take_while(|folder| *folder != steps[at].to.root && !folder.exists());
            let made = made.count();
            let step = &mut steps[at];
            (step.folder, step.of, step.made) = (folder, of, made);
            at += 1;
        }
        (group.id, group.steps) = self.db.write_through(|tx| {
            tx.execute("INSERT INTO file_move (tidies, at) VALUES (?1, ?2)", params![tidies, now()])?;
            let id = tx.last_insert_rowid();
            for step in &mut steps {
                tx.execute(
                    "INSERT INTO file_move_step (move_id, from_library, path, library_id, becomes, folder, size, modified, stays, drops, made)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                    params![
                        id, step.from.library, step.from.path, step.to.library, step.to.path, step.folder, step.of.0,
                        step.of.1, step.stays, step.drops, step.made as i64
                    ],
                )?;
                step.id = tx.last_insert_rowid();
            }
            Ok((id, steps))
        })?;
        Ok(group)
    }

    fn names_change<'a>(
        &'a self,
        group: &mut Group,
        change: &dyn Fn(&Path) -> Result<(), String>,
        note: impl FnOnce(&rusqlite::Transaction<'_>) -> rusqlite::Result<()>,
        names: &mut Option<std::sync::MutexGuard<'a, ()>>,
    ) -> Result<(), Broken> {
        self.turn(At::Meant)?;
        // What takes its time comes first, while every file still has its name.
        for step in &mut group.steps {
            let across = match self.turn(At::Across) {
                Ok(()) => is_other_disk(&step.from.full(), &step.to.full()),
                Err(Broken::Error(_)) => true,
                Err(killed) => return Err(killed),
            };
            if step.stays || step.changes || across {
                self.copy_hidden(step, change)?;
            }
        }
        // Until the database has followed, no look at the disk takes a file for gone.
        *names = Some(self.lifecycle.hold_names());
        let mut stayed = Vec::new();
        for at in 0..group.steps.len() {
            let needed = {
                let from = group.steps[at].from.full();
                group.steps[at + 1..].iter().any(|later| later.to.full() == from || same_entry(&later.to.full(), &from))
            };
            let step = &mut group.steps[at];
            match self.name_changes(step, needed, change) {
                Ok(()) => {}
                // It has its old name still, and not the new one.
                Err(Broken::Error(error))
                    if step.may_stay
                        && exists(&step.from.full())
                        && (step.state == State::Open || exists(&step.hidden())) =>
                {
                    tracing::warn!(file = %step.says(), %error, "a subtitle file could not go with its video");
                    remove_hidden(&step.hidden())?;
                    self.db.write_through(|tx| tx.execute("DELETE FROM file_move_step WHERE id = ?1", [step.id]))?;
                    stayed.push(step.id);
                }
                Err(broken) => return Err(broken),
            }
        }
        group.steps.retain(|step| !stayed.contains(&step.id));
        self.db.write_through(|tx| {
            note(tx)?;
            tx.execute("UPDATE file_move SET known = 1 WHERE id = ?1", [group.id])
        })?;
        Ok(())
    }

    /// Make a copy under the hidden name, or a second name of the file, which is what has the new name later.
    fn copy_hidden(&self, step: &mut Step, change: &dyn Fn(&Path) -> Result<(), String>) -> Result<(), Broken> {
        let (from, to, hidden) = (step.from.full(), step.to.full(), step.hidden());
        if let Some(folder) = to.parent() {
            std::fs::create_dir_all(folder)?;
        }
        remove_hidden(&hidden)?;
        self.turn(At::Copying)?;
        if step.folder {
            copy_folder(&from, &hidden)?;
        } else {
            let linked = step.stays
                && !step.changes
                && match self.turn(At::Bringing) {
                    Ok(()) => std::fs::hard_link(&from, &hidden).is_ok(),
                    Err(Broken::Error(_)) => false,
                    Err(killed) => return Err(killed),
                };
            if !linked {
                copy_whole(&from, &hidden)?;
            }
            if step.changes
                && let Err(error) = change(&hidden)
            {
                tracing::warn!(file = %step.to.path, %error, "the tags of a track could not be written");
                // It may be half written.
                remove_hidden(&hidden)?;
                copy_whole(&from, &hidden)?;
            }
            step.copy = mark(&hidden);
        }
        // From here on something at the new name is this copy, as soon as the hidden name is gone.
        self.say(step, State::Copied)?;
        self.turn(At::Copied)
    }

    fn say(&self, step: &mut Step, state: State) -> Result<(), Broken> {
        self.db.write_through(|tx| {
            tx.execute(
                "UPDATE file_move_step SET state = ?2, new_size = ?3, new_modified = ?4 WHERE id = ?1",
                params![step.id, state.as_str(), step.copy.map(|of| of.0), step.copy.map(|of| of.1)],
            )
        })?;
        step.state = state;
        Ok(())
    }

    /// One new name. `needed`: a later file gets the old one.
    fn name_changes(
        &self,
        step: &mut Step,
        needed: bool,
        change: &dyn Fn(&Path) -> Result<(), String>,
    ) -> Result<(), Broken> {
        let (from, to, hidden) = (step.from.full(), step.to.full(), step.hidden());
        if let Some(folder) = to.parent() {
            std::fs::create_dir_all(folder)?;
        }
        self.turn(At::Renaming)?;
        if step.state == State::Open {
            match rename_new(&from, &to) {
                Err(error) if !matches!(error.kind(), ErrorKind::AlreadyExists | ErrorKind::NotFound) => {
                    // To another disk, and that showed only now.
                    tracing::debug!(%error, file = %step.says(), "it is copied");
                    self.copy_hidden(step, change)?;
                    rename_new(&hidden, &to)?;
                }
                done => done?,
            }
        } else {
            rename_new(&hidden, &to)?;
        }
        if !step.folder {
            crate::readable_by_all(&to);
        }
        if needed && step.state == State::Copied {
            std::fs::remove_file(&from)?;
            self.say(step, State::Freed)?;
        }
        self.turn(At::Renamed)
    }

    /// Everything gets its old name again, from the last step to the first. Each one that has it is only passed over, so
    /// this can begin anywhere. False: something has to wait.
    fn take_all_back(&self, group: &mut Group) -> Result<bool, Broken> {
        for step in group.steps.iter_mut().rev() {
            if !self.take_step_back(step)? {
                return Ok(false);
            }
            if step.to.path.starts_with(REPLACED_FOLDER) {
                crate::switch::remove_kept_folders(&step.to.full(), &step.to.root);
            } else {
                remove_empty_above(&step.to.full(), &step.to.root, step.made);
            }
            self.turn(At::TakenBack)?;
        }
        self.db.write().execute("DELETE FROM file_move WHERE id = ?1", [group.id])?;
        Ok(true)
    }

    fn take_step_back(&self, step: &mut Step) -> Result<bool, Broken> {
        let (from, to, hidden) = (step.from.full(), step.to.full(), step.hidden());
        match stands(&from, &to) {
            Stands::Old | Stands::Both if exists(&hidden) => {
                // The copy never got its name. First it is said, so that nothing at that name is taken for it.
                if step.state == State::Copied {
                    self.say(step, State::Open)?;
                }
                remove_hidden(&hidden)?;
            }
            // So that what has the new name from before is not taken for the copy that had it.
            Stands::Old if step.state == State::Copied => self.say(step, State::Open)?,
            Stands::Old => {}
            Stands::Both if step.state == State::Copied => {
                let same = crate::is_one_file(&from, &to) || (step.is_ours(&to) && step.is_ours(&from));
                if step.folder {
                    remove_same(&to, &from)?;
                } else if same {
                    std::fs::remove_file(&to)?;
                } else {
                    tracing::warn!(file = %step.says(), "both are there and are not the same; both stay");
                }
                self.turn(At::TakenBack)?;
                self.say(step, State::Open)?;
            }
            // Something came into the old folder when it was gone.
            Stands::Both if step.folder && step.state == State::Open => merge_back(&to, &from)?,
            Stands::Both => tracing::warn!(file = %step.says(), "the new name belongs to another file; both stay"),
            Stands::New if step.is_ours(&to) => {
                match from.parent() {
                    // The folder of a download is not there: this may be the last file there is.
                    Some(folder) if step.from.library.is_none() && !folder.is_dir() => {
                        tracing::warn!(file = %step.to.path, "an import was broken off, and the folder of its download is not there; what came of it stays");
                        return Ok(false);
                    }
                    Some(folder) => std::fs::create_dir_all(folder)?,
                    None => {}
                }
                match rename_new(&to, &from) {
                    Err(error) if !matches!(error.kind(), ErrorKind::AlreadyExists | ErrorKind::NotFound) => {
                        // It is on another disk. A copy there, and only then the file here goes.
                        let part = part_of(&from);
                        remove_hidden(&part)?;
                        if step.folder {
                            copy_folder(&to, &part)?
                        } else {
                            copy_whole(&to, &part)?
                        }
                        if step.state != State::Copied {
                            step.copy = mark(&to).filter(|_| !step.folder);
                            self.say(step, State::Copied)?;
                        }
                        rename_new(&part, &from)?;
                        if step.folder {
                            remove_same(&to, &from)?
                        } else {
                            std::fs::remove_file(&to)?
                        }
                        self.say(step, State::Open)?;
                    }
                    done => done?,
                }
            }
            Stands::New => {
                tracing::warn!(file = %step.says(), "another file has the new name, and the old one is gone; it stays");
            }
            Stands::Nowhere => tracing::warn!(file = %step.says(), "it is under neither name"),
        }
        Ok(true)
    }

    /// The database knows the new names: what is left under the old ones goes.
    fn clear_left_over(&self, group: &mut Group) -> Result<(), Broken> {
        for step in &group.steps {
            let (from, to) = (step.from.full(), step.to.full());
            if step.state == State::Copied && !step.stays && exists(&from) && exists(&to) && !same_entry(&from, &to) {
                if step.folder {
                    remove_same(&from, &to)?;
                } else if is(mark(&from), step.of) || crate::is_one_file(&from, &to) {
                    std::fs::remove_file(&from)?;
                }
            }
            if step.drops && step.is_ours(&to) && exists(&to) {
                std::fs::remove_file(&to)?;
                crate::switch::remove_kept_folders(&to, &step.to.root);
            }
            if let Some(top) = step.from.hidden_top() {
                remove_empty_above(&from, &top, usize::MAX);
                ar_db::remove_hidden_folder(&top);
            } else if group.tidies && step.from.library.is_some() {
                remove_empty_above(&from, &step.from.root, usize::MAX);
            }
            if let Some(top) = step.to.hidden_top() {
                ar_db::hide_folder(&top);
            }
            self.turn(At::Cleared)?;
        }
        self.db.write().execute("DELETE FROM file_move WHERE id = ?1", [group.id])?;
        Ok(())
    }

    /// Settle what a stop left of files that change their names together.
    pub(crate) fn settle_moves(&self) -> ImportResult<()> {
        let _one = one();
        for OpenMove { id, tidies, .. } in self.open_moves()? {
            let steps = self.steps_of(id)?;
            if at_work(|names| steps.iter().any(|step| names.contains(&step.hidden()))) {
                continue;
            }
            // Its work may have ended since.
            let known: Option<bool> = {
                let conn = self.db.read()?;
                let mut stmt = conn.prepare("SELECT known FROM file_move WHERE id = ?1")?;
                stmt.query_map([id], |r| r.get(0))?.next().transpose()?
            };
            let Some(known) = known else { continue };
            if !self.are_there(&steps, known)? {
                tracing::warn!("files got new names when the server stopped, and their library is not there now");
                continue;
            }
            let mut group = Group { id, tidies, steps: self.steps_of(id)?, at_work: Vec::new() };
            let _names = self.lifecycle.hold_names();
            let done = match known {
                true => self.clear_left_over(&mut group).map(|()| true),
                false => self.take_all_back(&mut group),
            };
            match done {
                Ok(true) if known => tracing::info!("cleared away what was left under old names"),
                Ok(true) => tracing::info!("giving files new names was broken off; they have their old ones"),
                Ok(false) => {}
                // The others are looked at all the same.
                Err(Broken::Error(error)) => {
                    tracing::error!(%error, "giving files new names was broken off, and that is not settled yet")
                }
                Err(killed) => return Err(ended(killed)),
            }
        }
        Ok(())
    }

    /// Whether the disks of these files are connected. A library without anything in it can be one that is not, or one that
    /// the files just left or were to come to.
    fn are_there(&self, steps: &[Step], known: bool) -> ImportResult<bool> {
        for step in steps {
            let (from, to) = (&step.from, &step.to);
            for (spot, is_new) in [(from, false), (to, true)] {
                let Some(library) = spot.library else { continue };
                if is_there(&spot.root) {
                    continue;
                }
                let has_files: bool = self.db.read()?.query_row(
                    "SELECT EXISTS (SELECT 1 FROM media_file WHERE library_id = ?1 AND deleted_at IS NULL)",
                    [library],
                    |r| r.get(0),
                )?;
                let is_empty = spot.root.is_dir()
                    && match (is_new, known) {
                        (true, true) => false,
                        // Nothing came to it yet, and the files are where they were.
                        (true, false) => !has_files && exists(&from.full()),
                        (false, true) => !has_files,
                        // Everything left it, by new names alone.
                        (false, false) => {
                            !on_two_disks(&spot.root, &to.root) && steps.iter().any(|step| exists(&step.to.full()))
                        }
                    };
                if !is_empty {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    /// The last one first, so that one that went on from another goes back before it.
    fn open_moves(&self) -> ImportResult<Vec<OpenMove>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare("SELECT id, known, tidies FROM file_move ORDER BY id DESC")?;
        let open = stmt.query_map([], |r| Ok(OpenMove { id: r.get(0)?, known: r.get(1)?, tidies: r.get(2)? }))?;
        Ok(open.collect::<rusqlite::Result<_>>()?)
    }

    fn steps_of(&self, id: i64) -> ImportResult<Vec<Step>> {
        let mut steps: Vec<Step> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT id, from_library, path, library_id, becomes, folder, size, modified, new_size, new_modified, state, stays, drops, made
                   FROM file_move_step WHERE move_id = ?1 ORDER BY id",
            )?;
            stmt.query_map([id], |r| {
                let spot = |library, path| Spot { library, root: PathBuf::new(), path };
                let copy: (Option<i64>, Option<i64>) = (r.get(8)?, r.get(9)?);
                Ok(Step {
                    id: r.get(0)?,
                    folder: r.get(5)?,
                    of: (r.get(6)?, r.get(7)?),
                    copy: copy.0.zip(copy.1),
                    state: State::parse(&r.get::<_, String>(10)?),
                    stays: r.get(11)?,
                    drops: r.get(12)?,
                    made: r.get::<_, i64>(13)? as usize,
                    ..Step::new(spot(r.get(1)?, r.get(2)?), spot(Some(r.get(3)?), r.get(4)?))
                })
            })?
            .collect::<rusqlite::Result<_>>()?
        };
        for step in &mut steps {
            for spot in [&mut step.from, &mut step.to] {
                if let Some(library) = spot.library {
                    spot.root = self.catalog.library_path(&self.catalog.library(library)?);
                }
            }
        }
        Ok(steps)
    }
}
