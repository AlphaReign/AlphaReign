//! Which subtitle files belong to a video file.

use std::path::{Path, PathBuf};

/// File name endings of subtitle files.
pub const SUBTITLE_EXTENSIONS: &[&str] = &["srt", "ass", "ssa", "vtt", "sub", "idx", "smi"];

fn is_subtitle(path: &Path) -> bool {
    !path.file_name().is_some_and(|name| ar_db::names::is_of_a_mac(&name.to_string_lossy()))
        && path.extension().is_some_and(|e| SUBTITLE_EXTENSIONS.contains(&e.to_string_lossy().to_lowercase().as_str()))
}

/// The subtitle files that belong to a video file: those beside it whose name is the
/// video's name followed by a dot, such as `Heat (1995).en.srt` for `Heat (1995).mkv`.
pub fn subtitle_siblings(video: &Path) -> Vec<PathBuf> {
    let (Some(folder), Some(stem)) = (video.parent(), video.file_stem().map(|s| s.to_string_lossy().into_owned()))
    else {
        return Vec::new();
    };
    let prefix = format!("{stem}.");
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut found: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && is_subtitle(path))
        .filter(|path| path.file_name().is_some_and(|name| name.to_string_lossy().starts_with(&prefix)))
        .collect();
    found.sort();
    found
}

/// The subtitle files a download brought for `video`, each with the ending to give it in the
/// library (".en.srt", ".srt"). Files beside the video and in a `Subs` or `Subtitles` folder
/// are taken when their name starts with the video's name, or, when `only_video` says the
/// download holds one video, whatever their name is.
pub fn downloaded_subtitles(video: &Path, only_video: bool) -> Vec<(PathBuf, String)> {
    let (Some(folder), Some(stem)) = (video.parent(), video.file_stem().map(|s| s.to_string_lossy().into_owned()))
    else {
        return Vec::new();
    };
    let mut places = vec![folder.to_path_buf()];
    places
        .extend(["Subs", "subs", "Subtitles", "subtitles"].iter().map(|name| folder.join(name)).filter(|p| p.is_dir()));
    let mut found: Vec<(PathBuf, String)> = Vec::new();
    for place in places {
        let Ok(entries) = std::fs::read_dir(&place) else { continue };
        for path in entries.flatten().map(|entry| entry.path()).filter(|path| path.is_file() && is_subtitle(path)) {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let extension = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            let body = name.rsplit_once('.').map(|(body, _)| body).unwrap_or(&name);
            // What stands between the video's name and the ending says the language: ".en", ".eng.forced".
            let tag = if let Some(rest) = body.strip_prefix(&stem) {
                rest.to_string()
            } else if only_video {
                // "English.srt" in a Subs folder, or "2_English.srt": the name itself is the tag.
                let word: String = body.chars().filter(|c| c.is_alphanumeric() || *c == '-').collect();
                if word.is_empty() { String::new() } else { format!(".{}", word.to_lowercase()) }
            } else {
                continue;
            };
            let tag: String =
                tag.chars().filter(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_')).take(40).collect();
            let tag = if tag.is_empty() || tag.starts_with('.') { tag } else { format!(".{tag}") };
            let ending = format!("{tag}.{extension}");
            if !found.iter().any(|(_, taken)| *taken == ending) {
                found.push((path, ending));
            }
        }
    }
    found.sort();
    found
}
