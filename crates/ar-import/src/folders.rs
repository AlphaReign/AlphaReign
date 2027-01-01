//! The folders of a title, made before it has files: a person opens them over the network share
//! and puts files in, without having to type a name. They have the names an import gives them.

use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::path::Path;

use serde::Serialize;

use crate::manual::inside;
use crate::{ImportError, ImportResult, Importer, season_folder};

/// One folder a title's files go in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TitleFolder {
    /// From the media folder down, the library's folder first: "Shows/Dark (2017)/Season 01".
    pub path: String,
    /// The season it is for; `None` for the title's own folder. 0 holds the specials.
    pub season: Option<i64>,
    pub exists: bool,
}

/// The folders of a title: its own, then one for each season where the library has season folders.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TitleFolders {
    /// The title's own folder, as the first of `folders`.
    pub path: String,
    pub folders: Vec<TitleFolder>,
    /// Every one of them is there.
    pub complete: bool,
}

impl Importer {
    /// The folders of a movie or a series in its library, and which of them are there.
    pub fn folders_of_title(&self, title_id: i64) -> ImportResult<TitleFolders> {
        let title = self.catalog.title(title_id)?;
        if !matches!(title.kind.as_str(), "movie" | "series") {
            return Err(ImportError::Refused("Only a movie or a series has folders to put files in.".into()));
        }
        let library = self.catalog.library(title.library_id.ok_or(ImportError::NotFound("The title's library"))?)?;
        let root = self.catalog.library_path(&library);
        let own = self.title_folder(title.id, &title.name, title.year)?;
        let mut wanted = vec![(own.clone(), None)];
        if title.kind == "series" && library.season_folders {
            let seasons: BTreeSet<i64> =
                title.items.iter().filter(|i| i.kind == "episode").filter_map(|i| i.season_number).collect();
            // Specials last, as on the page.
            let (specials, seasons): (Vec<i64>, Vec<i64>) = seasons.into_iter().partition(|season| *season == 0);
            wanted.extend(seasons.into_iter().chain(specials).map(|s| (season_folder(&own, s), Some(s))));
        }
        let folders: Vec<TitleFolder> = wanted
            .into_iter()
            .map(|(relative, season)| TitleFolder {
                exists: inside(&root, &relative).is_some_and(|path| path.is_dir()),
                path: format!("{}/{relative}", library.folder),
                season,
            })
            .collect();
        Ok(TitleFolders {
            path: folders[0].path.clone(),
            complete: folders.iter().all(|folder| folder.exists),
            folders,
        })
    }

    /// Make the folders of a title that are missing, and give how many were made. One that is there
    /// is left as it is. For [`ar_lifecycle::KEEP_MADE_FOLDERS_DAYS`] days nothing tidies them away.
    pub fn make_title_folders(&self, title_id: i64, by_user: Option<i64>) -> ImportResult<(usize, TitleFolders)> {
        let folders = self.folders_of_title(title_id)?;
        if folders.complete {
            return Ok((0, folders));
        }
        if let Some(why) = ar_db::hands_off::title(&self.db, title_id)? {
            return Err(ImportError::Refused(why));
        }
        let title = self.catalog.title(title_id)?;
        let library = self.catalog.library(title.library_id.ok_or(ImportError::NotFound("The title's library"))?)?;
        let root = self.catalog.library_path(&library);
        let refused = |why: String| ImportError::Refused(why);
        if !root.is_dir() {
            return Err(refused(format!(
                "The folder of the library {} is not there: {}. Its disk may not be connected.",
                library.name,
                root.display()
            )));
        }
        // An empty folder where files should be is the place of a disk that is not connected. A
        // folder made there would be hidden once it is, and would make the library look connected.
        let empty = std::fs::read_dir(&root).is_ok_and(|mut entries| entries.next().is_none());
        if empty && self.library_has_files(library.id)? {
            return Err(refused(format!(
                "The folder of the library {} is empty, though it should hold files: {}. Its disk may not be connected, so nothing was made.",
                library.name,
                root.display()
            )));
        }
        let mut made = 0;
        let mut failed = None;
        for folder in folders.folders.iter().filter(|folder| !folder.exists) {
            let path = folder
                .path
                .strip_prefix(&format!("{}/", library.folder))
                .and_then(|relative| inside(&root, relative))
                .ok_or_else(|| refused(format!("{} is not inside the library's folder.", folder.path)))?;
            match std::fs::create_dir(&path) {
                Ok(()) => {
                    open_to_group(&path);
                    made += 1;
                }
                // Made by an import in this very moment.
                Err(error) if error.kind() == ErrorKind::AlreadyExists && path.is_dir() => {}
                Err(error) => {
                    failed = Some(match error.kind() {
                        ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => format!(
                            "AlphaReign may not write in the library {}, so {} was not made. Let the user it runs as write in {}.",
                            library.name,
                            folder.path,
                            root.display()
                        ),
                        ErrorKind::AlreadyExists => {
                            format!("{} was not made: something else with that name is there.", folder.path)
                        }
                        _ => format!("{} could not be made: {error}.", folder.path),
                    });
                    break;
                }
            }
        }
        if made > 0 {
            self.lifecycle.record_folders_made(
                title_id,
                by_user,
                &format!("Made the folders of {} to put files in", title.name),
            )?;
        }
        match failed {
            Some(why) => Err(refused(why)),
            None => Ok((made, self.folders_of_title(title_id)?)),
        }
    }

    fn library_has_files(&self, library_id: i64) -> ImportResult<bool> {
        Ok(self.db.read()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM media_file WHERE library_id = ?1 AND deleted_at IS NULL)",
            [library_id],
            |r| r.get(0),
        )?)
    }
}

/// Let the group of a folder just made write in it: the person who puts files in comes over the
/// network share as another user of that group. Its owner and group are those of every folder an
/// import makes. Where the group may write already, or the owner has less than full rights, the
/// rights come from an access list of the folder above, which a change of mode could break.
fn open_to_group(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let Ok(meta) = std::fs::metadata(path) else { return };
        let mode = meta.permissions().mode();
        if mode & 0o700 == 0o700
            && mode & 0o070 != 0o070
            && let Err(error) = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode | 0o070))
        {
            tracing::warn!(folder = %path.display(), %error, "the group could not be let write in a folder just made");
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}
