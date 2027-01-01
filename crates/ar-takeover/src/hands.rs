//! The steps of the Go on the disk (docs/takeover.md, part 3). Nothing here writes over something: a name that exists
//! is refused by the system itself, in the same moment as the renaming.

use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

use crate::moves::{about, modified};

/// Why a step could not be done.
#[derive(Debug)]
pub enum Trouble {
    /// For the person: something is different, or the system refused it.
    Why(String),
    /// The disk has no room for the copy.
    NoRoom(String),
}

pub type Done<T> = Result<T, Trouble>;

fn why(what: &str, path: &Path, error: &std::io::Error) -> Trouble {
    let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
    match error.kind() {
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => {
            Trouble::NoRoom("The disk has no room for the copy.".to_string())
        }
        ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => {
            Trouble::Why(format!("AlphaReign may not {what} {name}: it has no right to write there."))
        }
        _ => Trouble::Why(format!("AlphaReign could not {what} {name}: {error}")),
    }
}

/// How a file or folder stands between its old and its new name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stands {
    Old,
    New,
    /// Something else has the new name, or the old one is a copy that is still there.
    Both,
    Nowhere,
}

/// Whether two names are one thing on the disk.
fn same_thing(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (std::fs::symlink_metadata(a), std::fs::symlink_metadata(b)) {
            (Ok(a), Ok(b)) => (a.dev(), a.ino()) == (b.dev(), b.ino()),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Whether a folder has an entry written just so. A disk may find "Show" under "show" too.
fn written_so(path: &Path) -> bool {
    let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else { return false };
    std::fs::read_dir(folder).is_ok_and(|entries| entries.flatten().any(|entry| entry.file_name() == name))
}

/// Where something is now.
pub fn stands(old: &Path, new: &Path) -> Stands {
    let there = |path: &Path| std::fs::symlink_metadata(path).is_ok();
    match (there(old), there(new)) {
        (false, false) => Stands::Nowhere,
        (true, false) => Stands::Old,
        (false, true) => Stands::New,
        (true, true) if same_thing(old, new) => {
            // One entry that the disk finds under both names, or two names of one file.
            let one_folder = match (old.parent(), new.parent()) {
                (Some(a), Some(b)) => a == b || same_thing(a, b),
                _ => false,
            };
            match (written_so(old), written_so(new)) {
                _ if one_folder && old.file_name() == new.file_name() => Stands::New,
                (true, true) => Stands::Both,
                (_, true) if one_folder => Stands::New,
                _ if one_folder => Stands::Old,
                _ => Stands::Both,
            }
        }
        (true, true) => Stands::Both,
    }
}

/// Give something a new name on the same disk. Fails when the name exists.
pub fn rename_new(old: &Path, new: &Path) -> std::io::Result<()> {
    if same_thing(old, new) {
        // The same entry, found under both names: only its letters change, and the system would say that it exists.
        return match stands(old, new) {
            Stands::Old => std::fs::rename(old, new),
            _ => Err(ErrorKind::AlreadyExists.into()),
        };
    }
    #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
    {
        use rustix::fs::{CWD, RenameFlags, renameat_with};
        use rustix::io::Errno;
        match renameat_with(CWD, old, CWD, new, RenameFlags::NOREPLACE) {
            // Some network disks and joined disks do not know it.
            Err(Errno::INVAL | Errno::NOSYS | Errno::NOTSUP) => {}
            other => return other.map_err(Into::into),
        }
    }
    if std::fs::symlink_metadata(new).is_ok() {
        return Err(ErrorKind::AlreadyExists.into());
    }
    std::fs::rename(old, new)
}

/// Make the folder for a new name, each one that lacks with the rights of `like`. Says which were made.
pub fn make_folder(folder: &Path, like: &Path) -> Done<Vec<PathBuf>> {
    let mut lacks: Vec<&Path> = folder.ancestors().take_while(|folder| !folder.exists()).collect();
    lacks.reverse();
    let rights = std::fs::metadata(like).map(|meta| meta.permissions()).ok();
    let mut made = Vec::new();
    for folder in lacks {
        match std::fs::create_dir(folder) {
            Ok(()) => made.push(folder.to_path_buf()),
            Err(error) if error.kind() == ErrorKind::AlreadyExists && folder.is_dir() => continue,
            Err(error) => return Err(why("make the folder", folder, &error)),
        }
        if let Some(rights) = &rights {
            let _ = std::fs::set_permissions(folder, rights.clone());
        }
        #[cfg(unix)]
        if let Ok(meta) = std::fs::metadata(like) {
            use std::os::unix::fs::MetadataExt;
            // Only an administrator may give something away. Else it is like every folder AlphaReign makes.
            let _ = std::os::unix::fs::chown(folder, Some(meta.uid()), Some(meta.gid()));
        }
    }
    Ok(made)
}

/// The rename of a step, in words when it does not go.
pub fn rename(old: &Path, new: &Path) -> Done<bool> {
    match rename_new(old, new) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == ErrorKind::CrossesDevices => Ok(false),
        Err(error) if matches!(error.kind(), ErrorKind::AlreadyExists | ErrorKind::DirectoryNotEmpty) => {
            Err(Trouble::Why(format!("The name {} is taken.", new.file_name().unwrap_or_default().to_string_lossy())))
        }
        Err(error) => Err(why("rename", old, &error)),
    }
}

/// Whether two files are the same, byte by byte.
pub fn same_bytes(a: &Path, b: &Path) -> std::io::Result<bool> {
    let (is_a, is_b) = (std::fs::symlink_metadata(a)?, std::fs::symlink_metadata(b)?);
    if is_a.is_symlink() || is_b.is_symlink() {
        return Ok(is_a.is_symlink() && is_b.is_symlink() && std::fs::read_link(a)? == std::fs::read_link(b)?);
    }
    if is_a.len() != is_b.len() {
        return Ok(false);
    }
    let (mut a, mut b) = (File::open(a)?, File::open(b)?);
    let (mut of_a, mut of_b) = (vec![0; 1 << 20], vec![0; 1 << 20]);
    loop {
        let many = a.read(&mut of_a)?;
        if many == 0 {
            return Ok(b.read(&mut of_b[..1])? == 0);
        }
        if b.read_exact(&mut of_b[..many]).is_err() || of_a[..many] != of_b[..many] {
            return Ok(false);
        }
    }
}

/// A copy under a hidden name on the other disk: with the rights and the date of the file, flushed to the disk, and
/// compared. It gets its own name afterwards.
pub fn copy(file: &Path, hidden: &Path, part: &dyn Fn() -> bool) -> Done<()> {
    let result = copy_inner(file, hidden, part);
    if let Err(error) = result {
        if !matches!(error.kind(), ErrorKind::Interrupted | ErrorKind::AlreadyExists) {
            let _ = std::fs::remove_file(hidden);
        }
        return Err(why("copy", file, &error));
    }
    match same_bytes(file, hidden) {
        Ok(true) => Ok(()),
        Ok(false) => {
            let _ = std::fs::remove_file(hidden);
            Err(Trouble::Why(format!("The copy of {} is not the same as the file.", name_of(file))))
        }
        Err(error) => Err(why("read", file, &error)),
    }
}

fn name_of(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

fn copy_inner(file: &Path, hidden: &Path, part: &dyn Fn() -> bool) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(file)?;
    #[cfg(unix)]
    let owner = (std::os::unix::fs::MetadataExt::uid(&meta), std::os::unix::fs::MetadataExt::gid(&meta));
    if meta.is_symlink() {
        #[cfg(unix)]
        {
            use rustix::fs::{AtFlags, CWD, Timespec, Timestamps, utimensat};
            std::os::unix::fs::symlink(std::fs::read_link(file)?, hidden)?;
            let _ = std::os::unix::fs::lchown(hidden, Some(owner.0), Some(owner.1));
            let at = modified(&meta);
            let time = Timespec { tv_sec: at.div_euclid(1_000_000_000), tv_nsec: at.rem_euclid(1_000_000_000) as _ };
            utimensat(
                CWD,
                hidden,
                &Timestamps { last_access: time, last_modification: time },
                AtFlags::SYMLINK_NOFOLLOW,
            )?;
            return Ok(());
        }
        #[cfg(not(unix))]
        return Err(ErrorKind::Unsupported.into());
    }
    let mut from = File::open(file)?;
    let mut to = OpenOptions::new().write(true).create_new(true).open(hidden)?;
    let mut buffer = vec![0; 1 << 20];
    loop {
        let many = from.read(&mut buffer)?;
        if many == 0 {
            break;
        }
        to.write_all(&buffer[..many])?;
        if part() {
            return Err(ErrorKind::Interrupted.into());
        }
    }
    #[cfg(unix)]
    let _ = std::os::unix::fs::fchown(&to, Some(owner.0), Some(owner.1));
    let _ = to.set_permissions(meta.permissions());
    to.set_modified(meta.modified()?)?;
    to.sync_all()
}

/// Write down on the disk itself what was renamed in a folder. Some disks do not know that, and then it comes a
/// little later.
pub fn flush_folder(folder: &Path) {
    #[cfg(unix)]
    if let Ok(folder) = File::open(folder) {
        let _ = folder.sync_all();
    }
    #[cfg(not(unix))]
    let _ = folder;
}

/// Remove a folder that is empty, and those above it that are empty then, up to `root`.
pub fn remove_if_empty(root: &Path, folder: &Path) {
    for folder in folder.ancestors().take_while(|folder| *folder != root && folder.starts_with(root)) {
        if std::fs::remove_dir(folder).is_err() {
            break;
        }
    }
}

/// Whether a file is the one that was meant.
pub fn is_it(path: &Path, size: i64, modified: i64) -> bool {
    about(path).is_ok_and(|is| is == (size, modified))
}

/// The room on the disk of a folder, or of the nearest one that exists.
pub fn room(folder: &Path) -> Option<u64> {
    let there = folder.ancestors().find(|folder| folder.exists())?;
    fs4::available_space(there).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ar-hands-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut all: Vec<String> =
            std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        all.sort();
        all
    }

    #[test]
    fn a_name_that_exists_is_refused() {
        let dir = folder("taken");
        std::fs::write(dir.join("a"), "one").unwrap();
        std::fs::write(dir.join("b"), "two").unwrap();
        assert!(matches!(rename(&dir.join("a"), &dir.join("b")), Err(Trouble::Why(why)) if why.contains("taken")));
        // Also an empty folder, which a plain rename would replace.
        std::fs::create_dir(dir.join("one")).unwrap();
        std::fs::create_dir(dir.join("two")).unwrap();
        assert!(rename(&dir.join("one"), &dir.join("two")).is_err());
        assert_eq!(std::fs::read_to_string(dir.join("b")).unwrap(), "two");
        // Two names of one file: nothing is done, and nothing is lost.
        std::fs::hard_link(dir.join("a"), dir.join("c")).unwrap();
        assert!(rename(&dir.join("a"), &dir.join("c")).is_err());
        assert_eq!(names(&dir), ["a", "b", "c", "one", "two"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn letters_and_accents_can_change() {
        let dir = folder("letters");
        for (old, new) in [("show", "Show"), ("caf\u{e9}", "cafe\u{301}"), ("Cafe\u{301}", "CAF\u{c9}")] {
            let (old, new) = (dir.join(old), dir.join(new));
            std::fs::create_dir(&old).unwrap();
            std::fs::write(old.join("file"), "x").unwrap();
            assert_eq!(stands(&old, &new), Stands::Old);
            assert!(rename(&old, &new).unwrap());
            assert_eq!(stands(&old, &new), Stands::New, "{}", new.display());
            assert_eq!(std::fs::read_to_string(new.join("file")).unwrap(), "x");
            assert_eq!(names(&dir).len(), 1);
            std::fs::remove_dir_all(&new).unwrap();
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_copy_has_the_date_and_every_byte() {
        let dir = folder("copy");
        let (file, hidden) = (dir.join("a"), dir.join(".b"));
        std::fs::write(&file, vec![7; 3_000_000]).unwrap();
        File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::new(1_559_347_200, 123_000_000))
            .unwrap();
        copy(&file, &hidden, &|| false).unwrap();
        assert!(same_bytes(&file, &hidden).unwrap());
        assert_eq!(about(&file).unwrap(), about(&hidden).unwrap());
        std::fs::write(&hidden, vec![8; 3_000_000]).unwrap();
        assert!(!same_bytes(&file, &hidden).unwrap());
        // It never writes over anything.
        assert!(copy(&file, &hidden, &|| false).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
