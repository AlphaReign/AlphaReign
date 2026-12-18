//! What `alphareign.yaml` gives beside settings: libraries, indexers, Usenet servers and media
//! servers. Each is made at the start when none of its name is there yet. One that is there is
//! left as it is, so what a person changes in the app afterwards stays.

use std::path::PathBuf;

use anyhow::{Context, Result, anyhow, bail};
use ar_server::AppState;
use serde::Deserialize;

#[derive(Debug, Clone, Default)]
pub struct Seed {
    pub libraries: Vec<Library>,
    pub indexers: Vec<Indexer>,
    pub usenet_servers: Vec<UsenetServer>,
    pub media_servers: Vec<MediaServer>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Library {
    pub name: String,
    /// `movie`, `series`, `anime` or `music`.
    pub kind: String,
    /// `keep` or `jit`. Left out: keep.
    pub retention: Option<String>,
    /// The name of a quality level or profile: Any, 4K, 1080p, 720p. Left out: Any.
    pub quality: Option<String>,
    /// The folder inside the media folder. Left out: named after the library.
    pub folder: Option<String>,
    /// New titles of this kind go here when no library is named.
    #[serde(default)]
    pub default: bool,
    pub by_season: Option<bool>,
    pub keep_ahead: Option<i64>,
    pub season_folders: Option<bool>,
    pub type_settings: Option<ar_catalog::TypeSettings>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Indexer {
    pub name: String,
    /// `newznab`, `torznab` or `nyaa`.
    pub kind: String,
    pub url: String,
    pub api_key: Option<String>,
    /// A file that holds the key, as a Docker secret is.
    pub api_key_file: Option<PathBuf>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsenetServer {
    pub name: String,
    pub host: String,
    /// Left out: 563 with TLS, 119 without.
    pub port: Option<u16>,
    /// Left out: yes.
    pub tls: Option<bool>,
    #[serde(default)]
    pub username: String,
    pub password: Option<String>,
    pub password_file: Option<PathBuf>,
    /// Left out: 16.
    pub connections: Option<usize>,
    /// 0 is tried first. Left out: 0.
    #[serde(default)]
    pub priority: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaServer {
    pub name: String,
    /// `jellyfin` or `plex`.
    pub kind: String,
    pub url: String,
    /// A Jellyfin API key, or a Plex token.
    pub token: Option<String>,
    pub token_file: Option<PathBuf>,
}

/// A secret written in the file, or read from the file it names.
fn secret(value: &Option<String>, file: &Option<PathBuf>, what: &str) -> Result<String> {
    match (value, file) {
        (Some(_), Some(_)) => bail!("{what}: give the value or the file that holds it, not both"),
        (Some(value), None) => Ok(value.trim().to_string()),
        (None, Some(path)) => Ok(std::fs::read_to_string(path)
            .with_context(|| format!("{what}: the file {} cannot be read", path.display()))?
            .trim()
            .to_string()),
        (None, None) => Ok(String::new()),
    }
}

fn same(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

impl Seed {
    /// Make what is not there yet. Returns how many things were made.
    pub fn apply(&self, state: &AppState) -> Result<usize> {
        let mut made = 0;
        let said = |what: &str, name: &str, error: String| anyhow!("alphareign.yaml: the {what} {name}: {error}");

        let libraries = state.catalog.libraries()?;
        for library in &self.libraries {
            if libraries.iter().any(|have| same(&have.name, &library.name)) {
                continue;
            }
            let quality = library.quality.as_deref().unwrap_or("Any");
            let profile = state
                .catalog
                .quality_profiles()?
                .into_iter()
                .find(|profile| same(&profile.name, quality))
                .ok_or_else(|| said("library", &library.name, format!("there is no quality named {quality}")))?;
            let options = ar_catalog::LibraryOptions {
                folder: library.folder.clone(),
                make_default: library.default,
                by_season: library.by_season,
                keep_ahead: library.keep_ahead,
                season_folders: library.season_folders,
                type_settings: library.type_settings.clone(),
            };
            state
                .catalog
                .create_library_with(
                    &library.name,
                    &library.kind,
                    library.retention.as_deref().unwrap_or("keep"),
                    profile.id,
                    &options,
                )
                .map_err(|e| said("library", &library.name, e.to_string()))?;
            made += 1;
        }

        let indexers = state.indexers.list()?;
        for indexer in &self.indexers {
            if indexers.iter().any(|have| same(&have.name, &indexer.name)) {
                continue;
            }
            let key = secret(&indexer.api_key, &indexer.api_key_file, &format!("the indexer {}", indexer.name))?;
            state
                .indexers
                .create(&indexer.kind, &indexer.name, &indexer.url, &key)
                .map_err(|e| said("indexer", &indexer.name, e.to_string()))?;
            made += 1;
        }

        let servers = state.usenet.servers()?;
        for server in &self.usenet_servers {
            if servers.iter().any(|have| same(&have.name, &server.name)) {
                continue;
            }
            let tls = server.tls.unwrap_or(true);
            let password =
                secret(&server.password, &server.password_file, &format!("the Usenet server {}", server.name))?;
            let input = ar_usenet::ServerInput {
                name: server.name.clone(),
                host: server.host.clone(),
                port: server.port.unwrap_or(if tls { 563 } else { 119 }),
                tls,
                username: server.username.clone(),
                password: Some(password),
                connections: server.connections.unwrap_or(16),
                priority: server.priority,
                enabled: true,
            };
            state.usenet.save_server(None, &input).map_err(|e| said("Usenet server", &server.name, e.to_string()))?;
            made += 1;
        }

        let media_servers = state.media_servers.list()?;
        for server in &self.media_servers {
            if media_servers.iter().any(|have| same(&have.name, &server.name) && same(&have.kind, &server.kind)) {
                continue;
            }
            let token = secret(&server.token, &server.token_file, &format!("the media server {}", server.name))?;
            state
                .media_servers
                .create(&server.kind, &server.name, &server.url, &token)
                .map_err(|e| said("media server", &server.name, e.to_string()))?;
            made += 1;
        }
        Ok(made)
    }
}
