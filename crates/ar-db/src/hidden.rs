//! AlphaReign's own folders in a library (`.alphareign-versions`, `.alphareign-replaced`) are not
//! for the media servers that read the same library: a film would be there twice. Plex and Jellyfin
//! pass over a folder whose name begins with a dot; Emby does not always. So each also gets the file
//! that server looks for. They lie inside that folder only: in the library's own folder they would
//! hide its films.

use std::io::ErrorKind;
use std::path::Path;

/// Jellyfin and Emby 4.8: an empty file. Emby 4.9: a pattern. Plex: files here, and in the folders here.
const FILES: [(&str, &str); 3] = [(".ignore", ""), (".embyignore", "*\n"), (".plexignore", "*\n*/*\n")];

/// Hide a folder that is there from other media servers. One that cannot be written to stays as it is.
pub fn hide_folder(folder: &Path) {
    let own = folder.file_name().is_some_and(|n| n.to_string_lossy().starts_with(".alphareign-"));
    if !own || !folder.is_dir() {
        return;
    }
    for (name, text) in FILES {
        let written = std::fs::File::create_new(folder.join(name))
            .and_then(|mut file| std::io::Write::write_all(&mut file, text.as_bytes()));
        if let Err(error) = written
            && error.kind() != ErrorKind::AlreadyExists
        {
            tracing::warn!(folder = %folder.display(), %error, "the file that hides this folder from other media servers could not be written");
            return;
        }
    }
}

/// Remove such a folder when nothing but those files is in it.
pub fn remove_hidden_folder(folder: &Path) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    for entry in entries {
        let Ok(entry) = entry else { return };
        if !FILES.iter().any(|(name, _)| entry.file_name() == *name) {
            return;
        }
    }
    for (name, _) in FILES {
        let _ = std::fs::remove_file(folder.join(name));
    }
    if let Err(error) = std::fs::remove_dir(folder)
        && error.kind() != ErrorKind::NotFound
    {
        // Another task placed a file here between read_dir and remove_dir: restore the ignore files.
        hide_folder(folder);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_our_own_folders_get_the_files_and_what_is_there_stays() {
        let root = std::env::temp_dir().join(format!("ar-hidden-{}", std::process::id()));
        let ours = root.join(".alphareign-versions");
        std::fs::create_dir_all(&ours).unwrap();
        std::fs::write(ours.join(".plexignore"), "mine").unwrap();
        hide_folder(&root);
        hide_folder(&ours);
        hide_folder(&root.join(".alphareign-gone"));
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1, "nothing in the library's own folder");
        assert_eq!(std::fs::read(ours.join(".ignore")).unwrap(), b"");
        assert_eq!(std::fs::read(ours.join(".embyignore")).unwrap(), b"*\n");
        assert_eq!(std::fs::read(ours.join(".plexignore")).unwrap(), b"mine");
        std::fs::write(ours.join("film.mkv"), "a").unwrap();
        remove_hidden_folder(&ours);
        assert!(ours.join(".ignore").exists());
        std::fs::remove_file(ours.join("film.mkv")).unwrap();
        remove_hidden_folder(&ours);
        assert!(!ours.exists());
        std::fs::remove_dir_all(root).unwrap();
    }
}
