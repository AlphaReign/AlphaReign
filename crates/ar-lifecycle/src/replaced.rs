//! The files that were replaced and are kept for a while, in a folder of their library.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Folder in a library where replaced files are kept, each in a folder named for the day it was moved there.
pub const REPLACED_FOLDER: &str = ".alphareign-replaced";

/// How long a replaced file is kept in [`REPLACED_FOLDER`], in days.
pub const KEEP_REPLACED_DAYS: i64 = 30;

/// Whether the replaced files of a library may be deleted at all now. Those of a takeover stay until it is done, and
/// as long again, also on a full disk.
pub fn may_go(db: &ar_db::Db, library_id: i64, now: i64) -> ar_db::DbResult<bool> {
    use ar_db::hands_off::Keeps;
    Ok(match ar_db::hands_off::keeps_replaced(db, library_id)? {
        Keeps::Days => true,
        Keeps::UntilDone => false,
        Keeps::DoneSince(at) => now >= at + KEEP_REPLACED_DAYS * 86_400,
    })
}

/// Days since 1970-01-01 of a date (proleptic Gregorian calendar).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// "2026-12-12": the day (UTC) of a time in seconds, as a folder name.
pub fn day_name(secs: i64) -> String {
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z - era * 146_097;
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let mp = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// The days since 1970 of a folder named "2026-12-12".
fn day_of_name(name: &str) -> Option<i64> {
    let mut parts = name.splitn(3, '-');
    let (year, month, day) = (parts.next()?, parts.next()?, parts.next()?);
    if year.len() != 4 || month.len() != 2 || day.len() != 2 {
        return None;
    }
    let (year, month, day): (i64, i64, i64) = (year.parse().ok()?, month.parse().ok()?, day.parse().ok()?);
    ((1..=12).contains(&month) && (1..=31).contains(&day)).then(|| days_from_civil(year, month, day))
}

/// Delete the files in a library's [`REPLACED_FOLDER`] that were moved there at least
/// [`KEEP_REPLACED_DAYS`] days before `now`, as told by the day folder they are in, and the
/// folders that leaves empty. Each removal is logged. Anything not in a day folder is left
/// alone. Returns the files removed.
pub fn clear_replaced(library_root: &Path, now: i64) -> Vec<PathBuf> {
    let kept = library_root.join(REPLACED_FOLDER);
    let Ok(days) = std::fs::read_dir(&kept) else { return Vec::new() };
    let today = now.div_euclid(86_400);
    let mut removed = Vec::new();
    for day in days.flatten() {
        let name = day.file_name().to_string_lossy().into_owned();
        // A file moved there late on that day has been there the full time once the next day is
        // KEEP_REPLACED_DAYS days past.
        let Some(moved) = day_of_name(&name) else { continue };
        if today < moved + 1 + KEEP_REPLACED_DAYS || !day.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let mut files = Vec::new();
        files_below(&day.path(), &mut files);
        for file in files {
            match std::fs::remove_file(&file) {
                Ok(()) => {
                    tracing::info!(file = %file.display(), "a replaced file kept for {KEEP_REPLACED_DAYS} days is deleted");
                    removed.push(file);
                }
                Err(error) => tracing::warn!(file = %file.display(), %error, "a replaced file could not be deleted"),
            }
        }
        remove_empty_folders(&day.path());
    }
    // The folder itself goes once it holds nothing; one from before gets what hides it.
    ar_db::remove_hidden_folder(&kept);
    ar_db::hide_folder(&kept);
    removed
}

/// Remove `folder` and every folder inside it that holds no file, deepest first.
fn remove_empty_folders(folder: &Path) {
    if let Ok(entries) = std::fs::read_dir(folder) {
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                remove_empty_folders(&entry.path());
            }
        }
    }
    let _ = std::fs::remove_dir(folder);
}

/// Every file in a folder and the folders in it. Symbolic links are not followed.
fn files_below(folder: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => files_below(&entry.path(), out),
            Ok(kind) if kind.is_file() => out.push(entry.path()),
            _ => {}
        }
    }
}

/// The room a download takes: twice its size when it is unpacked, and what others have yet to fetch.
pub(crate) fn needed(bytes: i64, unpacked: bool, to_come: i64) -> u64 {
    let own = bytes.max(0) as u64;
    own.saturating_mul(if unpacked { 2 } else { 1 }).saturating_add(to_come.max(0) as u64)
}

/// The folder of a library, and the free space its disk is to have.
pub struct Room {
    pub library_root: PathBuf,
    /// So many bytes at least.
    pub least: u64,
    /// So many, when that can be reached: a download waits for them.
    pub wanted: u64,
}

/// Which disk a folder is on, as far as that can be told.
pub(crate) fn disk_of(path: &Path) -> Option<u64> {
    #[cfg(unix)]
    return std::os::unix::fs::MetadataExt::dev(&std::fs::metadata(path).ok()?).into();
    #[cfg(not(unix))]
    fs4::total_space(path).ok()
}

/// Delete replaced files before their time where a disk has too little free space: the oldest first, of all
/// libraries on that disk, and no more than it takes. `free` measures the disk of a folder. Returns the files
/// and bytes.
pub fn make_room(rooms: &[Room], free: &dyn Fn(&Path) -> Option<u64>) -> (usize, u64) {
    struct Kept<'a> {
        day: i64,
        file: PathBuf,
        bytes: u64,
        disk: u64,
        root: &'a Path,
    }
    let mut kept = Vec::new();
    for room in rooms {
        let Some(disk) = disk_of(&room.library_root) else { continue };
        for day in std::fs::read_dir(room.library_root.join(REPLACED_FOLDER)).into_iter().flatten().flatten() {
            // Anything not in a day folder was put there by somebody else.
            let Some(moved) = day_of_name(&day.file_name().to_string_lossy()) else { continue };
            if !day.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let mut files = Vec::new();
            files_below(&day.path(), &mut files);
            // Deleting one that a torrent still seeds would give no room.
            files.retain(|file| !crate::has_other_links(file));
            kept.extend(files.into_iter().map(|file| {
                let bytes = std::fs::metadata(&file).map_or(0, |m| m.len());
                Kept { day: moved, file, bytes, disk, root: &room.library_root }
            }));
        }
    }
    // How much each disk lacks. One that cannot be measured is not seen as full.
    let mut lacks: HashMap<u64, u64> = HashMap::new();
    for room in rooms {
        let Some(disk) = disk_of(&room.library_root) else { continue };
        let Some(now) = free(&room.library_root) else { continue };
        let there: u64 = kept.iter().filter(|k| k.disk == disk).map(|k| k.bytes).sum();
        let goal = if now.saturating_add(there) >= room.wanted { room.wanted.max(room.least) } else { room.least };
        let lack = lacks.entry(disk).or_default();
        *lack = (*lack).max(goal.saturating_sub(now));
    }
    kept.sort_by(|a, b| (a.day, &a.file).cmp(&(b.day, &b.file)));
    let (mut removed, mut bytes) = (0, 0);
    for old in &kept {
        let Some(lack) = lacks.get_mut(&old.disk).filter(|lack| **lack > 0) else { continue };
        match std::fs::remove_file(&old.file) {
            Ok(()) => {
                tracing::info!(file = %old.file.display(), "a replaced file is deleted before its time: the disk is too full");
                *lack = lack.saturating_sub(old.bytes);
                removed += 1;
                bytes += old.bytes;
            }
            Err(error) => {
                tracing::warn!(file = %old.file.display(), %error, "a replaced file could not be deleted");
                continue;
            }
        }
        // The folders this leaves empty, up to the one of all kept files.
        let top = old.root.join(REPLACED_FOLDER);
        for folder in old.file.ancestors().skip(1).take_while(|folder| **folder != top) {
            if std::fs::remove_dir(folder).is_err() {
                break;
            }
        }
        ar_db::remove_hidden_folder(&top);
    }
    (removed, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_are_named_and_read_back() {
        assert_eq!(day_name(0), "1970-01-01");
        assert_eq!(day_name(1_797_033_600 + 86_399), "2026-12-12");
        assert_eq!(day_name(951_782_400), "2000-02-29");
        for name in ["1970-01-01", "2000-02-29", "2026-12-12", "2099-12-31"] {
            assert_eq!(day_name(day_of_name(name).unwrap() * 86_400), name);
        }
        assert_eq!(day_of_name("Made Up Show (2019)"), None);
        assert_eq!(day_of_name("2026-13-01"), None);
    }

    /// Two libraries on one disk with three kept files of 1000 bytes, and one that nobody put in a day folder.
    fn two_libraries(name: &str) -> (PathBuf, [PathBuf; 4]) {
        let root = std::env::temp_dir().join(format!("ar-room-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let files = [
            "a/.alphareign-replaced/2026-05-03/Film (2020)/old.mkv",
            "b/.alphareign-replaced/2026-05-01/Show (2020)/Season 01/old.mkv",
            "a/.alphareign-replaced/2026-05-02/Film (2021)/old.mkv",
            "a/.alphareign-replaced/by hand.mkv",
        ]
        .map(|file| root.join(file));
        for file in &files {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, [0; 1000]).unwrap();
        }
        (root, files)
    }

    fn rooms(root: &Path, least: u64, wanted: u64) -> [Room; 2] {
        ["a", "b"].map(|library| Room { library_root: root.join(library), least, wanted })
    }

    #[test]
    fn replaced_files_go_the_oldest_first_and_no_more_than_it_takes() {
        let (root, files) = two_libraries("oldest");
        let there = || files.each_ref().map(|f| f.exists());
        assert_eq!(make_room(&rooms(&root, 5000, 5000), &|_| Some(5000)), (0, 0), "there is room");
        assert_eq!(make_room(&rooms(&root, 5000, 5000), &|_| None), (0, 0), "nobody knows");
        // 1500 bytes lack: the two oldest, of both libraries.
        assert_eq!(make_room(&rooms(&root, 5000, 5000), &|_| Some(3500)), (2, 2000));
        assert_eq!(there(), [true, false, false, true]);
        assert!(!root.join("b/.alphareign-replaced").exists(), "its empty folders go too");
        // What is not in the folder of a day stays, however little room there is.
        assert_eq!(make_room(&rooms(&root, 5000, 5000), &|_| Some(0)), (1, 1000));
        assert_eq!(there(), [false, false, false, true]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn replaced_files_go_for_a_download_only_when_that_lets_it_in() {
        let (root, files) = two_libraries("download");
        assert_eq!(make_room(&rooms(&root, 5000, 9001), &|_| Some(6000)), (0, 0), "it would not fit all the same");
        assert_eq!(make_room(&rooms(&root, 5000, 6500), &|_| Some(6000)), (1, 1000));
        assert!(!files[1].exists() && files[2].exists());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
