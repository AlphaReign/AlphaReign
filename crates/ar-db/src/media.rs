//! The media folder can be mounted one folder higher than before, so that AlphaReign sees folders beside it
//! (docs/takeover.md). The libraries then have the folder in between in their own one. This says what it is, for the
//! downloads, which are still in it, and for new libraries.

use std::path::{Path, PathBuf};

use crate::rusqlite::OptionalExtension;
use crate::{Db, DbResult};

/// The folder in the media folder that was the media folder before. None: it is the same.
pub fn inside(db: &Db) -> DbResult<Option<String>> {
    Ok(db.read()?.query_row("SELECT folder FROM media_inside", [], |r| r.get(0)).optional()?)
}

/// Where the downloads are. They sit beside the libraries, on the same disk, so an import is a move and not a copy.
pub fn downloads(media: &Path, inside: Option<&str>) -> PathBuf {
    match inside {
        Some(folder) => media.join(folder).join("downloads"),
        None => media.join("downloads"),
    }
}

/// Whether a folder inside the media folder is that of the downloads, or lies in it.
pub fn is_of_downloads(folder: &str, inside: Option<&str>) -> bool {
    let (folder, old) = (folder.to_lowercase(), inside.map(|inside| format!("{}/downloads", inside.to_lowercase())));
    ["downloads".to_string()].into_iter().chain(old).any(|own| folder == own || folder.starts_with(&format!("{own}/")))
}
