//! Giving files new names without ever writing over something that is there.

use std::io::ErrorKind;
use std::path::Path;

/// What a Mac lays beside a file (`._film.mkv`) on a disk that has no other place for what it knows of it. It has the
/// ending of that file, and is neither a video nor a subtitle nor a track.
pub fn is_of_a_mac(name: &str) -> bool {
    name.starts_with("._")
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

/// Give something a new name on the same disk. Fails when the name exists: what is there is never written over. The
/// system itself sees to it, in the same moment as the renaming; where a disk cannot, a look directly before it does.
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
