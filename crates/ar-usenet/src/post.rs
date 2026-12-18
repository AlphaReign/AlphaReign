//! After the download: repair with par2 when articles were lost, then unpack archives.
//!
//! Both steps call helper programs. AlphaReign looks for them beside its own binary first,
//! then on the PATH, so a packaged AlphaReign can ship them and a development build uses
//! whatever is installed.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use tokio::process::Command;

/// Find a helper program by any of its usual names.
pub fn find_tool(names: &[&str]) -> Option<PathBuf> {
    let beside_ata = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf));
    let path_dirs = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect::<Vec<_>>()).unwrap_or_default();
    // Windows programs install into their own folder, which is not on the PATH.
    let installed: Vec<PathBuf> = if cfg!(windows) {
        ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"]
            .iter()
            .filter_map(std::env::var_os)
            .flat_map(|base| ["7-Zip", "WinRAR"].map(|folder| Path::new(&base).join(folder)))
            .collect()
    } else {
        Vec::new()
    };
    for dir in beside_ata.into_iter().chain(path_dirs).chain(installed) {
        for name in names {
            for candidate in [dir.join(name), dir.join(format!("{name}.exe"))] {
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

pub fn par2_tool() -> Option<PathBuf> {
    find_tool(&["par2", "par2cmdline", "par2cmdline-turbo"])
}

async fn run(mut command: Command) -> Result<(), String> {
    let output = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| format!("the helper program could not be started: {e}"))?;
    if output.status.success() {
        return Ok(());
    }
    // The last lines of output are where these tools say what went wrong.
    let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    let tail: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).rev().take(3).collect();
    Err(tail.into_iter().rev().collect::<Vec<_>>().join(" / "))
}

fn files_in(folder: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_file()))
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    files
}

/// Every regular file in `folder` and non-symlink subdirectories (up to 4 levels deep).
fn all_files_in(folder: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
            let ft = meta.file_type();
            if ft.is_symlink() {
                continue;
            }
            if ft.is_file() {
                out.push(path);
            } else if ft.is_dir() && depth < 4 {
                walk(&path, depth + 1, out);
            }
        }
    }
    let mut files = Vec::new();
    walk(folder, 0, &mut files);
    files.sort();
    files
}

/// Remove any symlinks an archive tool extracted inside `folder`.
fn remove_symlinks(folder: &Path) {
    fn sweep(dir: &Path, depth: usize) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
            let ft = meta.file_type();
            if ft.is_symlink() {
                if std::fs::remove_file(&path).is_err() {
                    let _ = std::fs::remove_dir(&path);
                }
            } else if ft.is_dir() && depth < 8 {
                sweep(&path, depth + 1);
            }
        }
    }
    sweep(folder, 0);
}

fn lower_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// The par2 index file of a post: the `.par2` that is not a recovery volume.
pub fn main_par2(folder: &Path) -> Option<PathBuf> {
    let mut par2: Vec<PathBuf> = files_in(folder).into_iter().filter(|p| lower_name(p).ends_with(".par2")).collect();
    par2.sort_by_key(|p| (lower_name(p).contains(".vol"), std::fs::metadata(p).map(|m| m.len()).unwrap_or(u64::MAX)));
    par2.into_iter().next()
}

/// The files the par2 set names that are not in `folder`: whole files the post lacks, or that
/// did not arrive. Run after [`restore_names`]. Empty when there is no par2 set.
pub fn missing_from_set(folder: &Path) -> Vec<String> {
    let Some(index) = main_par2(folder) else { return Vec::new() };
    let Ok(set) = rust_par2::parse(&index) else { return Vec::new() };
    let mut missing: Vec<String> = set
        .files
        .values()
        .map(|file| file.filename.trim().to_string())
        .filter(|name| !name.is_empty() && !name.contains(['/', '\\']) && !folder.join(name).is_file())
        .collect();
    missing.sort();
    missing
}

/// Repair the files in `folder` from its par2 set.
///
/// AlphaReign does this itself. An installed par2 program is only asked when AlphaReign's own repair
/// cannot read the set or fails.
pub async fn repair(folder: &Path) -> Result<(), String> {
    let index = main_par2(folder).ok_or("the post has no par2 files")?;
    let (set_folder, set_index) = (folder.to_path_buf(), index.clone());
    let built_in = tokio::task::spawn_blocking(move || repair_built_in(&set_folder, &set_index))
        .await
        .map_err(|e| format!("the repair stopped unexpectedly: {e}"))?;
    let reason = match built_in {
        Ok(()) => return Ok(()),
        // More is broken than the recovery volumes can mend: another program cannot change that.
        Err(RepairFailure::NotEnough(reason)) => return Err(reason),
        Err(RepairFailure::Other(reason)) => reason,
    };
    let Some(tool) = par2_tool() else { return Err(reason) };
    tracing::warn!(%reason, "the built-in repair failed; trying the installed par2 program");
    // The program runs inside the folder, so it gets the file's name and not a path:
    // a path relative to AlphaReign's own folder would not be found from there.
    let name = index.file_name().ok_or("the post has no par2 files")?;
    let mut command = Command::new(tool);
    command.arg("r").arg("-q").arg("--").arg(name).current_dir(folder);
    run(command).await.map_err(|e| format!("par2 could not repair the files: {e}"))
}

enum RepairFailure {
    NotEnough(String),
    Other(String),
}

/// Check the files against the par2 set and mend what is broken. Heavy work: call it off the async threads.
fn repair_built_in(folder: &Path, index: &Path) -> Result<(), RepairFailure> {
    let set =
        rust_par2::parse(index).map_err(|e| RepairFailure::Other(format!("the par2 file could not be read: {e}")))?;
    let checked = rust_par2::verify(&set, folder);
    if checked.all_correct() {
        return Ok(());
    }
    let needed = checked.blocks_needed();
    if !checked.repair_possible {
        return Err(RepairFailure::NotEnough(format!(
            "too much is missing to repair: {needed} blocks are needed and the post has {} recovery blocks",
            checked.recovery_blocks_available
        )));
    }
    let result = rust_par2::repair_from_verify(&set, folder, &checked)
        .map_err(|e| RepairFailure::Other(format!("the files could not be repaired: {e}")))?;
    if result.success {
        tracing::info!(blocks = result.blocks_repaired, files = result.files_repaired, "repaired with the par2 set");
        Ok(())
    } else {
        Err(RepairFailure::Other(format!("the files could not be repaired: {}", result.message)))
    }
}

/// The first volume of every archive set in `folder` (and any non-symlink subfolders).
pub fn archives(folder: &Path) -> Vec<PathBuf> {
    all_files_in(folder)
        .into_iter()
        .filter(|path| {
            let name = lower_name(path);
            if let Some(stem) = name.strip_suffix(".rar") {
                // In a multi-volume set only the first part is opened: .part1.rar, .part01.rar, .part001.rar
                return match stem.rsplit_once(".part") {
                    Some((_, n)) if n.chars().all(|c| c.is_ascii_digit()) && !n.is_empty() => n.parse::<u32>() == Ok(1),
                    _ => true,
                };
            }
            name.ends_with(".7z") || name.ends_with(".zip") || name.ends_with(".7z.001")
        })
        .collect()
}

/// Give files their real names back. Posts often hide the names; the par2 set knows each file
/// by a hash of its first 16 KB and by the name it should have. Returns how many were renamed.
pub fn restore_names(folder: &Path) -> usize {
    let Some(index) = main_par2(folder) else { return 0 };
    let Ok(set) = rust_par2::parse(&index) else { return 0 };
    let mut renamed = 0;
    for path in files_in(folder) {
        if lower_name(&path).ends_with(".par2") {
            continue;
        }
        let Ok(hash) = rust_par2::compute_hash_16k(&path) else { continue };
        let Some(known) = set.files.values().find(|file| file.hash_16k == hash) else { continue };
        // The name comes from the post: only a plain file name is taken from it.
        let name = known.filename.trim();
        let plain = !name.is_empty() && !name.contains(['/', '\\']) && name != "." && name != "..";
        let target = folder.join(name);
        if !plain || target == path || target.exists() {
            continue;
        }
        if std::fs::rename(&path, &target).is_ok() {
            tracing::debug!(from = %path.display(), to = name, "a file got its real name back");
            renamed += 1;
        }
    }
    renamed
}

/// Give the volumes of each RAR set `x.partN.rar` numbers of one width, the width of the set's
/// first volume. Some posts number volume 10 and up with an extra 0 (`part09`, then `part010`);
/// unrar and 7-Zip count the next names themselves (`part10`) and stop with "Missing volume".
/// No file is overwritten. Run after [`restore_names`] and before unpacking. Returns how many
/// files were renamed.
pub fn even_volume_numbers(folder: &Path) -> usize {
    // The volumes of each set, by the set's name in small letters: (path, where the number starts, number).
    let mut sets: std::collections::HashMap<String, Vec<(PathBuf, usize, String)>> = std::collections::HashMap::new();
    for path in files_in(folder) {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
        // Only ASCII is lowered, so places in `lower` are places in `name`.
        let lower = name.to_ascii_lowercase();
        let Some(stem) = lower.strip_suffix(".rar") else { continue };
        let Some(at) = stem.rfind(".part") else { continue };
        let digits = &stem[at + 5..];
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        sets.entry(stem[..at].to_string()).or_default().push((path.clone(), at + 5, digits.to_string()));
    }
    let mut renamed = 0;
    for volumes in sets.values() {
        let Some(width) = volumes.iter().find(|(_, _, n)| n.parse::<u64>() == Ok(1)).map(|(_, _, n)| n.len()) else {
            continue;
        };
        for (path, start, digits) in volumes {
            let Ok(number) = digits.parse::<u64>() else { continue };
            let even = format!("{number:0width$}");
            if &even == digits {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
            let target = folder.join(format!("{}{even}{}", &name[..*start], &name[start + digits.len()..]));
            if target.exists() {
                continue;
            }
            if std::fs::rename(path, &target).is_ok() {
                tracing::debug!(from = name, to = %target.display(), "a volume got the number width of its set");
                renamed += 1;
            }
        }
    }
    renamed
}

/// True for the name of the first part of a RAR archive: `x.rar`, `x.part1.rar`, `x.part001.rar`.
pub fn is_first_rar_volume(name: &str) -> bool {
    let name = name.to_lowercase();
    let Some(stem) = name.strip_suffix(".rar") else { return false };
    match stem.rsplit_once(".part") {
        Some((_, n)) if n.chars().all(|c| c.is_ascii_digit()) && !n.is_empty() => n.parse::<u32>() == Ok(1),
        _ => true,
    }
}

fn is_archive_volume(path: &Path) -> bool {
    let name = lower_name(path);
    let rar_volume = name.rsplit_once('.').is_some_and(|(_, ext)| {
        ext == "rar"
            || (ext.len() == 3
                && (ext.starts_with('r') || ext.starts_with('s'))
                && ext[1..].chars().all(|c| c.is_ascii_digit()))
    });
    let numbered_7z = name.rsplit_once(".7z.").is_some_and(|(_, n)| n.chars().all(|c| c.is_ascii_digit()));
    rar_volume || numbered_7z || name.ends_with(".7z") || name.ends_with(".zip")
}

/// Unpack every archive in `folder` into it, then remove the archive volumes.
/// Returns how many archive sets were unpacked.
pub async fn unpack(folder: &Path, password: Option<&str>) -> Result<usize, String> {
    // An archive can hold another archive: what comes out is looked at again, a few times at most.
    let mut total = 0;
    for _ in 0..3 {
        let unpacked = unpack_once(folder, password).await?;
        if unpacked == 0 {
            break;
        }
        total += unpacked;
    }
    Ok(total)
}

async fn unpack_once(folder: &Path, password: Option<&str>) -> Result<usize, String> {
    let sets = archives(folder);
    if sets.is_empty() {
        return Ok(0);
    }
    // Snapshot the archive volumes that exist before this pass so any nested archives extracted
    // during this pass survive to be unpacked on the next pass instead of being wiped early.
    let pre_existing_volumes: Vec<PathBuf> =
        all_files_in(folder).into_iter().filter(|path| is_archive_volume(path)).collect();
    let unrar = find_tool(&["unrar"]);
    let seven_zip = find_tool(&["7zz", "7z", "7za"]);
    let bsdtar = find_tool(&["bsdtar"]);

    for archive in &sets {
        let safe_archive = if archive.is_relative() { Path::new(".").join(archive) } else { archive.clone() };
        let safe_folder = if folder.is_relative() { Path::new(".").join(folder) } else { folder.to_path_buf() };
        let is_rar = lower_name(archive).ends_with(".rar");
        let command = if let (true, Some(tool)) = (is_rar, &unrar) {
            let mut c = Command::new(tool);
            // -o+ overwrite, -y yes to all, -p- never ask for a password on the terminal.
            c.arg("x").arg("-o+").arg("-y").arg(password.map(|p| format!("-p{p}")).unwrap_or_else(|| "-p-".into()));
            c.arg("--").arg(&safe_archive).arg(&safe_folder);
            c
        } else if let Some(tool) = &seven_zip {
            let mut c = Command::new(tool);
            c.arg("x").arg("-y").arg(format!("-p{}", password.unwrap_or("")));
            c.arg(format!("-o{}", safe_folder.display())).arg("--").arg(&safe_archive);
            c
        } else if let (Some(tool), None) = (&bsdtar, password) {
            let mut c = Command::new(tool);
            c.arg("-C").arg(&safe_folder).arg("-xf").arg(&safe_archive);
            c
        } else {
            return Err(if password.is_some() {
                "the archive has a password and no unrar or 7-Zip program is installed".into()
            } else {
                "no program to unpack archives is installed (unrar, 7-Zip or bsdtar)".into()
            });
        };
        let name = archive.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let result = run(command).await;
        remove_symlinks(folder);
        result.map_err(|e| format!("{name} could not be unpacked: {e}"))?;
    }
    for path in pre_existing_volumes {
        let _ = std::fs::remove_file(path);
    }
    Ok(sets.len())
}

/// The names and sizes of what `folder` holds, and one level down, for the log. At most 80 entries.
pub fn folder_listing(folder: &Path) -> String {
    let mut lines = Vec::new();
    let mut add = |path: &Path, prefix: &str| {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match std::fs::metadata(path) {
            Ok(meta) if meta.is_dir() => lines.push(format!("{prefix}{name}/")),
            Ok(meta) => lines.push(format!("{prefix}{name} ({} bytes)", meta.len())),
            Err(_) => lines.push(format!("{prefix}{name} (unreadable)")),
        }
    };
    let entries = |dir: &Path| -> Vec<PathBuf> {
        let mut all: Vec<PathBuf> =
            std::fs::read_dir(dir).map(|e| e.flatten().map(|e| e.path()).collect()).unwrap_or_default();
        all.sort();
        all
    };
    for path in entries(folder) {
        add(&path, "");
        if path.is_dir() {
            let dir = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            for inner in entries(&path) {
                add(&inner, &format!("{dir}/"));
            }
        }
    }
    let total = lines.len();
    if total == 0 {
        return "nothing".into();
    }
    if total > 80 {
        lines.truncate(80);
        lines.push(format!("and {} more", total - 80));
    }
    lines.join(", ")
}

/// Remove par2 files once they are no longer needed.
pub fn remove_par2(folder: &Path) {
    for path in files_in(folder) {
        if lower_name(&path).ends_with(".par2") {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder_with(names: &[&str]) -> PathBuf {
        // Tests run side by side, and two can start in the same instant: a counter keeps their folders apart.
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "alphareign-post-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        for (i, name) in names.iter().enumerate() {
            std::fs::write(dir.join(name), vec![0u8; 10 + i]).unwrap();
        }
        dir
    }

    fn names(paths: Vec<PathBuf>) -> Vec<String> {
        paths.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn only_the_first_volume_of_a_set_is_opened() {
        let dir = folder_with(&[
            "m.part01.rar",
            "m.part02.rar",
            "m.part10.rar",
            "old.rar",
            "old.r00",
            "old.r01",
            "x.7z",
            "movie.mkv",
        ]);
        assert_eq!(names(archives(&dir)), ["m.part01.rar", "old.rar", "x.7z"]);
        assert!(is_archive_volume(&dir.join("old.r01")) && is_archive_volume(&dir.join("m.part10.rar")));
        assert!(!is_archive_volume(&dir.join("movie.mkv")));
        assert!(!is_archive_volume(&dir.join("readme.rtf")));
    }

    #[test]
    fn volumes_numbered_with_an_extra_zero_get_the_width_of_their_set() {
        let dir = folder_with(&[
            "Movie.Name.2020-GRP.part01.rar",
            "Movie.Name.2020-GRP.part02.rar",
            "Movie.Name.2020-GRP.part09.rar",
            "Movie.Name.2020-GRP.part010.rar",
            "Movie.Name.2020-GRP.part011.rar",
            "Movie.Name.2020-GRP.part0100.rar",
            "Other.Film-GRP.part001.rar",
            "Other.Film-GRP.part010.rar",
            "Other.Film-GRP.part100.rar",
            "Movie.Name.2020-GRP.vol-01.par2",
        ]);
        assert_eq!(even_volume_numbers(&dir), 3);
        assert_eq!(
            names(files_in(&dir)),
            [
                "Movie.Name.2020-GRP.part01.rar",
                "Movie.Name.2020-GRP.part02.rar",
                "Movie.Name.2020-GRP.part09.rar",
                "Movie.Name.2020-GRP.part10.rar",
                "Movie.Name.2020-GRP.part100.rar",
                "Movie.Name.2020-GRP.part11.rar",
                "Movie.Name.2020-GRP.vol-01.par2",
                "Other.Film-GRP.part001.rar",
                "Other.Film-GRP.part010.rar",
                "Other.Film-GRP.part100.rar",
            ]
        );
        assert_eq!(names(archives(&dir)), ["Movie.Name.2020-GRP.part01.rar", "Other.Film-GRP.part001.rar"]);
        // Run again, nothing is left to do; a name that is taken is never overwritten.
        assert_eq!(even_volume_numbers(&dir), 0);
        let taken = folder_with(&["a.part01.rar", "a.part010.rar", "a.part10.rar"]);
        assert_eq!(even_volume_numbers(&taken), 0);
        assert!(taken.join("a.part010.rar").is_file());
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(taken);
    }

    #[test]
    fn the_folder_listing_names_files_and_one_level_down() {
        let dir = folder_with(&["Made.Up.Film.nfo", "Made.Up.Film.part01.rar"]);
        std::fs::create_dir_all(dir.join("BDMV/STREAM")).unwrap();
        std::fs::write(dir.join("BDMV/index.bdmv"), b"abc").unwrap();
        assert_eq!(
            folder_listing(&dir),
            "BDMV/, BDMV/STREAM/, BDMV/index.bdmv (3 bytes), Made.Up.Film.nfo (10 bytes), Made.Up.Film.part01.rar (11 bytes)"
        );
        let empty = folder_with(&[]);
        assert_eq!(folder_listing(&empty), "nothing");
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(empty);
    }

    #[test]
    fn the_par2_index_is_the_file_without_vol() {
        let dir = folder_with(&["m.vol00+01.par2", "m.par2", "m.vol01+02.par2", "m.mkv"]);
        assert_eq!(names(vec![main_par2(&dir).unwrap()]), ["m.par2"]);
        remove_par2(&dir);
        assert_eq!(names(files_in(&dir)), ["m.mkv"]);
        assert!(main_par2(&dir).is_none());
    }

    #[tokio::test]
    async fn a_folder_without_archives_is_left_alone() {
        let dir = folder_with(&["movie.mkv", "movie.nfo"]);
        assert_eq!(unpack(&dir, None).await, Ok(0));
        assert_eq!(files_in(&dir).len(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn nested_archives_are_found_and_symlinks_are_removed() {
        let dir = folder_with(&["note.nfo"]);
        let sub = dir.join("nested");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("inner.part1.rar"), b"part1").unwrap();
        std::fs::write(sub.join("inner.part2.rar"), b"part2").unwrap();
        assert_eq!(names(archives(&dir)), ["inner.part1.rar"]);

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc/hosts", sub.join("escaped.mkv")).unwrap();
            assert!(std::fs::symlink_metadata(sub.join("escaped.mkv")).is_ok());
            remove_symlinks(&dir);
            assert!(std::fs::symlink_metadata(sub.join("escaped.mkv")).is_err());
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
