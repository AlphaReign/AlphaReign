//! The definitions on disk. They are not part of AlphaReign: an install fetches them from the
//! Jackett project, where they are kept up to date, and reads them from its data folder.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use crate::engine::{CardigannError, Definition};

/// The Jackett project's files, as one packed download.
const JACKETT_ARCHIVE: &str = "https://codeload.github.com/Jackett/Jackett/tar.gz/refs/heads/master";
/// Where the definitions are inside it.
const DEFINITIONS_PATH: &str = "/src/Jackett.Common/Definitions/";

#[derive(Clone)]
pub struct Store {
    folder: PathBuf,
    loaded: Arc<RwLock<Option<Arc<Vec<Definition>>>>>,
}

impl Store {
    pub fn new(folder: &Path) -> Self {
        Self { folder: folder.to_path_buf(), loaded: Arc::default() }
    }

    /// Every definition in the folder that can be read, by name.
    pub fn all(&self) -> Arc<Vec<Definition>> {
        if let Some(loaded) = self.loaded.read().unwrap_or_else(|p| p.into_inner()).as_ref() {
            return loaded.clone();
        }
        let mut definitions: Vec<Definition> = std::fs::read_dir(&self.folder)
            .map(|entries| {
                entries
                    .flatten()
                    .map(|entry| entry.path())
                    .filter(|path| path.extension().is_some_and(|e| e == "yml"))
                    .filter_map(|path| std::fs::read_to_string(path).ok())
                    .filter_map(|text| Definition::parse(&text).ok())
                    .collect()
            })
            .unwrap_or_default();
        definitions.sort_by_key(|d| d.name.to_lowercase());
        let definitions = Arc::new(definitions);
        *self.loaded.write().unwrap_or_else(|p| p.into_inner()) = Some(definitions.clone());
        definitions
    }

    pub fn get(&self, id: &str) -> Option<Definition> {
        self.all().iter().find(|d| d.id == id).cloned()
    }

    /// Fetch the definitions from the Jackett project and put them in the folder, in place of
    /// what was there. Returns how many were written.
    pub async fn update(&self, http: &reqwest::Client) -> Result<usize, CardigannError> {
        let address = std::env::var("AR_DEFINITIONS_ARCHIVE").unwrap_or_else(|_| JACKETT_ARCHIVE.to_string());
        let response =
            http.get(address).send().await.map_err(|e| CardigannError::Unreachable(e.without_url().to_string()))?;
        if !response.status().is_success() {
            return Err(CardigannError::Unreachable(format!("the download answered {}", response.status())));
        }
        const MAX_ARCHIVE_BYTES: usize = 200 * 1024 * 1024;
        if response.content_length().is_some_and(|len| len > MAX_ARCHIVE_BYTES as u64) {
            return Err(CardigannError::Unreachable("the download is far larger than it should be".into()));
        }
        let mut response = response;
        let mut packed = Vec::new();
        while let Some(chunk) =
            response.chunk().await.map_err(|e| CardigannError::Unreachable(e.without_url().to_string()))?
        {
            if packed.len().saturating_add(chunk.len()) > MAX_ARCHIVE_BYTES {
                return Err(CardigannError::Unreachable("the download is far larger than it should be".into()));
            }
            packed.extend_from_slice(&chunk);
        }
        let folder = self.folder.clone();
        let written = tokio::task::spawn_blocking(move || unpack(&packed, &folder))
            .await
            .map_err(|e| CardigannError::Unreachable(e.to_string()))??;
        *self.loaded.write().unwrap_or_else(|p| p.into_inner()) = None;
        Ok(written)
    }
}

/// Take the definition files out of the packed download. Only plain `.yml` files directly in
/// the definitions folder are written, each under its own file name.
fn unpack(packed: &[u8], folder: &Path) -> Result<usize, CardigannError> {
    let bad = |e: std::io::Error| CardigannError::Unreachable(format!("the download could not be unpacked: {e}"));
    let fresh = folder.with_extension("new");
    let _ = std::fs::remove_dir_all(&fresh);
    std::fs::create_dir_all(&fresh).map_err(bad)?;
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(packed));
    let mut written = 0;
    for entry in archive.entries().map_err(bad)? {
        let mut entry = entry.map_err(bad)?;
        if !entry.header().entry_type().is_file() || entry.size() > 2 * 1024 * 1024 {
            continue;
        }
        let path = entry.path().map_err(bad)?.to_string_lossy().into_owned();
        let Some(at) = path.find(DEFINITIONS_PATH) else { continue };
        let name = &path[at + DEFINITIONS_PATH.len()..];
        let plain = !name.is_empty()
            && name.ends_with(".yml")
            && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            && !name.contains("..");
        if !plain {
            continue;
        }
        let mut text = String::new();
        if (&mut entry).take(2 * 1024 * 1024 + 1).read_to_string(&mut text).is_err() || text.len() > 2 * 1024 * 1024 {
            continue;
        }
        // Only what AlphaReign can read as a definition is kept.
        if Definition::parse(&text).is_ok() {
            std::fs::write(fresh.join(name), text).map_err(bad)?;
            written += 1;
        }
    }
    if written == 0 {
        let _ = std::fs::remove_dir_all(&fresh);
        return Err(CardigannError::Unreachable("the download holds no definitions".into()));
    }
    let _ = std::fs::remove_dir_all(folder);
    std::fs::rename(&fresh, folder).map_err(bad)?;
    Ok(written)
}
