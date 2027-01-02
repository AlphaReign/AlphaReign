//! The video files on the disk, and which of them a path of another app means. The apps often see the same folder
//! under another path, so a file is tied by the end of its path and nobody has to enter one.

use std::collections::HashMap;
use std::path::Path;

/// Files smaller than this are samples and extras, as when looking through a library.
pub const MIN_MOVIE_BYTES: u64 = 50 * 1024 * 1024;
pub const MIN_EPISODE_BYTES: u64 = 15 * 1024 * 1024;

/// How deep the media folder is looked through: a library can lie two folders down, with a folder for each title,
/// season and version in it.
const DEPTH: usize = 7;

#[derive(Debug, Clone)]
pub struct DiskFile {
    /// Inside the media folder, with `/` between.
    pub path: String,
    pub size: u64,
}

/// What a path of another app is on the disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tie {
    One(usize),
    /// These fit it equally well.
    Several(Vec<usize>),
    Nothing,
}

#[derive(Debug, Default)]
pub struct Disk {
    pub files: Vec<DiskFile>,
    by_name: HashMap<String, Vec<usize>>,
}

/// The parts of a path, also of one from Windows.
pub fn parts(path: &str) -> Vec<&str> {
    path.split(['/', '\\']).filter(|part| !part.is_empty()).collect()
}

impl Disk {
    /// Look through the media folder. Only names and sizes are read.
    pub fn read(root: &Path, inside: Option<&str>) -> Self {
        let mut files = Vec::new();
        walk(root, inside, "", 0, &mut files);
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Self::of(files)
    }

    pub fn of(files: Vec<DiskFile>) -> Self {
        let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
        for (at, file) in files.iter().enumerate() {
            by_name.entry(parts(&file.path).last().unwrap_or(&"").to_string()).or_default().push(at);
        }
        Self { files, by_name }
    }

    /// The file that a path of another app means: the same name and at least the folder above it, or the same name
    /// and the same size.
    pub fn tie(&self, path: &str, size: Option<u64>) -> Tie {
        let theirs = parts(path);
        let Some(candidates) = theirs.last().and_then(|name| self.by_name.get(*name)) else { return Tie::Nothing };
        let same_end = |at: usize| {
            let ours = parts(&self.files[at].path);
            ours.iter().rev().zip(theirs.iter().rev()).take_while(|(a, b)| a == b).count()
        };
        let same_size = |at: &usize| size == Some(self.files[*at].size);
        let best = candidates.iter().map(|at| same_end(*at)).max().unwrap_or(0);
        let fitting: Vec<usize> = candidates.iter().copied().filter(|at| same_end(*at) == best).collect();
        let fitting: Vec<usize> =
            if best >= 2 { fitting } else { candidates.iter().copied().filter(same_size).collect() };
        match fitting[..] {
            [] => Tie::Nothing,
            [only] => Tie::One(only),
            _ => {
                let mut sized = fitting.iter().copied().filter(same_size);
                match (sized.next(), sized.next()) {
                    (Some(only), None) => Tie::One(only),
                    _ => Tie::Several(fitting),
                }
            }
        }
    }
}

/// `old`: the folder that was the media folder before, with the downloads in it.
fn walk(root: &Path, old: Option<&str>, folder: &str, depth: usize, out: &mut Vec<DiskFile>) {
    let Ok(entries) = std::fs::read_dir(root.join(folder)) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        // Links are not followed, as everywhere. Hidden folders hold replaced files and what other apps keep.
        let Ok(kind) = entry.file_type() else { continue };
        let path = if folder.is_empty() { name.clone() } else { format!("{folder}/{name}") };
        if name.starts_with('.') || ar_db::media::is_of_downloads(&path, old) {
            continue;
        }
        if kind.is_dir() {
            if depth < DEPTH {
                walk(root, old, &path, depth + 1, out);
            }
        } else if kind.is_file()
            && ar_import::is_video_name(&name)
            && !name.to_lowercase().contains("sample")
            && !name.contains(".converting.")
            && let Ok(about) = entry.metadata()
        {
            out.push(DiskFile { path, size: about.len() });
        }
    }
}

/// The folder on the disk that is the other app's folder `root`, seen from one file both know: `app_path` lies under
/// `root` there, and is `disk_path` here. `None` when the paths differ above the file's own folders. Empty for the
/// media folder itself.
pub fn folder_of(root: &str, app_path: &str, disk_path: &str) -> Option<String> {
    let (root, theirs, ours) = (parts(root), parts(app_path), parts(disk_path));
    let below = theirs.strip_prefix(&root[..]).filter(|below| !below.is_empty())?;
    let folder = ours.strip_suffix(below)?;
    Some(folder.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disk(files: &[(&str, u64)]) -> Disk {
        Disk::of(files.iter().map(|(path, size)| DiskFile { path: path.to_string(), size: *size }).collect())
    }

    #[test]
    fn a_path_is_tied_by_its_end() {
        let disk = disk(&[
            ("Films/Invented (1999)/Invented.mkv", 10),
            ("Old/Invented (1999)/Invented.mkv", 20),
            ("Shows/Made Up/Season 01/E01.mkv", 5),
            ("Shows/Other/Season 01/E01.mkv", 6),
            ("Films/Loose.mkv", 7),
        ]);
        assert_eq!(disk.tie("/data/Films/Invented (1999)/Invented.mkv", None), Tie::One(0));
        assert_eq!(disk.tie("/movies/Invented (1999)/Invented.mkv", None), Tie::Several(vec![0, 1]));
        assert_eq!(disk.tie("/movies/Invented (1999)/Invented.mkv", Some(20)), Tie::One(1));
        assert_eq!(disk.tie("D:\\tv\\Other\\Season 01\\E01.mkv", None), Tie::One(3));
        // Only the name fits: the size must too.
        assert_eq!(disk.tie("/movies/Loose.mkv", None), Tie::Nothing);
        assert_eq!(disk.tie("/movies/Loose.mkv", Some(8)), Tie::Nothing);
        assert_eq!(disk.tie("/movies/Loose.mkv", Some(7)), Tie::One(4));
        assert_eq!(disk.tie("/movies/Nowhere.mkv", Some(7)), Tie::Nothing);
    }

    #[test]
    fn the_folder_of_another_app_is_found_on_the_disk() {
        let here = "Kids/Shows/Made Up/Season 01/E01.mkv";
        assert_eq!(folder_of("/tv/", "/tv/Made Up/Season 01/E01.mkv", here).as_deref(), Some("Kids/Shows"));
        assert_eq!(folder_of("/tv", "/tv/E01.mkv", "E01.mkv").as_deref(), Some(""));
        // Not under that folder, or laid out otherwise here.
        assert_eq!(folder_of("/anime", "/tv/Made Up/Season 01/E01.mkv", here), None);
        assert_eq!(folder_of("/tv", "/tv/Made Up/S1/E01.mkv", here), None);
    }
}
