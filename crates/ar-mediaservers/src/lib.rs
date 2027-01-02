//! Plex and Jellyfin: which libraries they show, who watched what, and telling them to rescan.

pub mod client;
pub mod items;
pub mod plex_tv;

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, Hasher};
use std::sync::{Arc, Mutex};

use ar_db::rusqlite::{self, OptionalExtension, params};
use ar_db::{Db, DbError, hands_off, now};
use ar_lifecycle::{Lifecycle, LifecycleError};
use serde::Serialize;

pub use client::{Client, Kind, ServerInfo, ServerLibrary, ServerUser};
pub use items::ServerItem;

/// Job that reads played marks from every media server.
pub const JOB_WATCH_SYNC: &str = "watch_sync";

#[derive(Debug, thiserror::Error)]
pub enum MediaServerError {
    #[error(transparent)]
    Db(#[from] DbError),
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Lifecycle(#[from] LifecycleError),
    #[error("{0}")]
    Invalid(String),
    #[error("{0} was not found")]
    NotFound(&'static str),
    #[error("the media server could not be reached: {0}")]
    Unreachable(String),
    #[error("{0}")]
    Refused(String),
    #[error("the media server sent an answer AlphaReign cannot read: {0}")]
    BadAnswer(String),
}

pub type MediaServerResult<T> = Result<T, MediaServerError>;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryLink {
    pub library_id: i64,
    pub server_key: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkedAccount {
    pub user_id: i64,
    pub server_user_id: String,
    pub server_username: Option<String>,
    /// The account's own token for the server. A Plex user who is not the owner has one;
    /// with it the server answers for that person.
    #[serde(skip)]
    pub token: Option<String>,
}

/// A person who proved who they are on a media server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerIdentity {
    pub media_server_id: i64,
    pub server_user_id: String,
    pub username: String,
    /// The person's own token for the server, when the server gives one.
    pub token: Option<String>,
    /// True for the owner of a Plex server.
    pub owner: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaServer {
    pub id: i64,
    pub kind: String,
    pub name: String,
    #[serde(serialize_with = "ar_db::address::serialize")]
    pub url: String,
    pub enabled: bool,
    pub last_error: Option<String>,
    pub links: Vec<LibraryLink>,
    pub accounts: Vec<LinkedAccount>,
    #[serde(skip)]
    token: String,
}

impl MediaServer {
    pub fn client(&self) -> MediaServerResult<Client> {
        let kind =
            Kind::parse(&self.kind).ok_or(MediaServerError::Invalid("The kind must be plex or jellyfin.".into()))?;
        Ok(Client::new(kind, &self.url, &self.token))
    }
}

/// How a media server names an item: id source, id, and season and episode for an episode.
type ItemKey = (String, String, Option<(i64, i64)>);

/// What one watch sync did.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncReport {
    pub servers: usize,
    pub newly_watched: usize,
    pub no_longer_watched: usize,
    pub errors: Vec<String>,
}

#[derive(Clone)]
pub struct MediaServers {
    db: Db,
    lifecycle: Lifecycle,
    /// Plex sign-ins in progress: PIN id to (account token, time approved). Kept in memory only.
    plex_signins: Arc<Mutex<HashMap<i64, (String, i64)>>>,
    /// What each library did not name among the played, by library and person. In memory: after a start it is asked once.
    not_said: Arc<Mutex<HashMap<LookedAt, NotSaid>>>,
}

/// Server, its library, the library here, and the person here and there.
type LookedAt = (i64, String, i64, i64, String);

/// Items with a mark from a server that it does not name among the played any more.
struct NotSaid {
    items: HashSet<i64>,
    /// When to ask about the same ones again.
    again_at: i64,
}

/// The whole library is listed again after this long while nothing changed, and sooner when it could not be read.
const LIST_AGAIN_SECONDS: i64 = 24 * 3600;
const LIST_AFTER_ERROR_SECONDS: i64 = 3600;

/// Whether to list a whole library to learn why it does not name these items. One that is gone from the server stays
/// unnamed for good, so the same ones are not asked about at every look.
fn must_list(last: Option<&NotSaid>, items: &HashSet<i64>, now: i64) -> bool {
    !items.is_empty() && last.is_none_or(|last| now >= last.again_at || !items.is_subset(&last.items))
}

/// How long an approved Plex sign-in can still be used to add a server.
const PLEX_SIGNIN_SECONDS: i64 = 15 * 60;

impl MediaServers {
    pub fn new(db: Db, lifecycle: Lifecycle) -> Self {
        Self { db, lifecycle, plex_signins: Arc::default(), not_said: Arc::default() }
    }

    pub fn list(&self) -> MediaServerResult<Vec<MediaServer>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT id, kind, name, url, token, enabled, last_error FROM media_server ORDER BY name COLLATE NOCASE",
        )?;
        let mut servers: Vec<MediaServer> = stmt
            .query_map([], |r| {
                Ok(MediaServer {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    name: r.get(2)?,
                    url: r.get(3)?,
                    token: r.get(4)?,
                    enabled: r.get(5)?,
                    last_error: r.get(6)?,
                    links: vec![],
                    accounts: vec![],
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let mut links = conn.prepare("SELECT library_id, server_key FROM library_link WHERE media_server_id = ?1")?;
        let mut accounts = conn.prepare(
            "SELECT user_id, server_user_id, server_username, token FROM linked_account WHERE media_server_id = ?1",
        )?;
        for server in &mut servers {
            server.links = links
                .query_map([server.id], |r| Ok(LibraryLink { library_id: r.get(0)?, server_key: r.get(1)? }))?
                .collect::<rusqlite::Result<_>>()?;
            server.accounts = accounts
                .query_map([server.id], |r| {
                    Ok(LinkedAccount {
                        user_id: r.get(0)?,
                        server_user_id: r.get(1)?,
                        server_username: r.get(2)?,
                        token: r.get(3)?,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?;
        }
        Ok(servers)
    }

    pub fn get(&self, id: i64) -> MediaServerResult<MediaServer> {
        self.list()?.into_iter().find(|s| s.id == id).ok_or(MediaServerError::NotFound("The media server"))
    }

    fn check(kind: &str, name: &str, url: &str) -> MediaServerResult<Kind> {
        let kind = Kind::parse(kind).ok_or(MediaServerError::Invalid("The kind must be plex or jellyfin.".into()))?;
        if name.trim().is_empty() || name.chars().count() > 64 {
            return Err(MediaServerError::Invalid("The server name must be 1 to 64 characters.".into()));
        }
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err(MediaServerError::Invalid("The address must start with http:// or https://.".into()));
        }
        Ok(kind)
    }

    fn check_token(token: &str) -> MediaServerResult<()> {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            return Err(MediaServerError::Invalid("The server needs a token or API key.".into()));
        }
        if trimmed.chars().any(|c| c.is_control() || c == '"') {
            return Err(MediaServerError::Invalid("The token contains invalid characters.".into()));
        }
        Ok(())
    }

    /// Ask a server for its name, libraries and users without saving anything.
    pub async fn probe(&self, kind: &str, url: &str, token: &str) -> MediaServerResult<ServerInfo> {
        let kind = Self::check(kind, "probe", url)?;
        Self::check_token(token)?;
        Client::new(kind, url, token).info().await
    }

    /// The identifier that names this install to Plex. Made once, then kept.
    fn plex_client_id(&self) -> MediaServerResult<String> {
        const KEY: &str = "internal.plex_client_id";
        let conn = self.db.write();
        let saved: Option<String> =
            conn.query_row("SELECT value FROM setting WHERE key = ?1", [KEY], |r| r.get(0)).optional()?;
        if let Some(id) = saved.and_then(|raw| serde_json::from_str::<String>(&raw).ok()) {
            return Ok(id);
        }
        let random = || std::collections::hash_map::RandomState::new().build_hasher().finish();
        let id = format!("alphareign-{:016x}{:016x}", random(), random());
        conn.execute(
            "INSERT INTO setting (key, value, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
            params![KEY, serde_json::Value::String(id.clone()).to_string(), now()],
        )?;
        Ok(id)
    }

    fn plex_tv(&self) -> MediaServerResult<plex_tv::PlexTv> {
        Ok(plex_tv::PlexTv::new(&self.plex_client_id()?))
    }

    /// Start a sign-in with a Plex account. The person opens the page in the answer.
    pub async fn plex_start(&self) -> MediaServerResult<plex_tv::Pin> {
        self.plex_tv()?.create_pin().await
    }

    fn plex_account_token(&self, pin_id: i64) -> Option<String> {
        let mut signins = self.plex_signins.lock().unwrap_or_else(|p| p.into_inner());
        signins.retain(|_, (_, at)| now() - *at < PLEX_SIGNIN_SECONDS);
        signins.get(&pin_id).map(|(token, _)| token.clone())
    }

    /// The account's servers once the person has approved the sign-in, `None` before that.
    pub async fn plex_servers(&self, pin_id: i64) -> MediaServerResult<Option<Vec<plex_tv::PlexServer>>> {
        let plex = self.plex_tv()?;
        let token = match self.plex_account_token(pin_id) {
            Some(token) => token,
            None => {
                let Some(token) = plex.check_pin(pin_id).await? else { return Ok(None) };
                let mut signins = self.plex_signins.lock().unwrap_or_else(|p| p.into_inner());
                signins.insert(pin_id, (token.clone(), now()));
                token
            }
        };
        Ok(Some(plex.servers(&token).await?))
    }

    /// Save one of the account's servers, at the first of its addresses that answers.
    pub async fn plex_add(&self, pin_id: i64, server_id: &str, name: &str) -> MediaServerResult<MediaServer> {
        let servers = self
            .plex_servers(pin_id)
            .await?
            .ok_or_else(|| MediaServerError::Refused("the Plex sign-in is not approved yet".into()))?;
        let server =
            servers.into_iter().find(|s| s.id == server_id).ok_or(MediaServerError::NotFound("Plex server"))?;
        if !server.owned {
            return Err(MediaServerError::Invalid(
                "Sign in with the account that owns this Plex server. Shared servers come in a later phase.".into(),
            ));
        }
        let name = if name.trim().is_empty() { server.name.as_str() } else { name };
        let uri = plex_tv::working_connection(&server).await?;
        let saved = self.create("plex", name, &uri, &server.access_token)?;
        self.plex_signins.lock().unwrap_or_else(|p| p.into_inner()).remove(&pin_id);
        Ok(saved)
    }

    /// Check a Jellyfin user name and password against a saved Jellyfin server.
    pub async fn jellyfin_sign_in(&self, id: i64, username: &str, password: &str) -> MediaServerResult<ServerIdentity> {
        let server = self.get(id)?;
        if server.kind != "jellyfin" || !server.enabled {
            return Err(MediaServerError::NotFound("The Jellyfin server"));
        }
        let (server_user_id, username) = server.client()?.jellyfin_authenticate(username, password).await?;
        Ok(ServerIdentity { media_server_id: id, server_user_id, username, token: None, owner: false })
    }

    /// Once a Plex sign-in is approved: who signed in, for each saved Plex server they may use.
    /// `None` while the person has not approved it yet. An empty list means the account has
    /// no access to any Plex server AlphaReign knows.
    pub async fn plex_identities(&self, pin_id: i64) -> MediaServerResult<Option<Vec<ServerIdentity>>> {
        let plex = self.plex_tv()?;
        let Some(account_token) = plex.check_pin(pin_id).await? else { return Ok(None) };
        let (account_id, username) = plex.account(&account_token).await?;
        let theirs = plex.servers(&account_token).await?;
        let mut identities = Vec::new();
        for server in self.list()?.into_iter().filter(|s| s.kind == "plex" && s.enabled) {
            // A Plex server is known at plex.tv by its machine identifier.
            let Ok(machine) = server.client()?.plex_machine_id().await else { continue };
            if let Some(resource) = theirs.iter().find(|r| r.id == machine) {
                identities.push(ServerIdentity {
                    media_server_id: server.id,
                    server_user_id: account_id.clone(),
                    username: username.clone(),
                    token: Some(resource.access_token.clone()),
                    owner: resource.owned,
                });
            }
        }
        Ok(Some(identities))
    }

    /// The AlphaReign user an identity belongs to, if it is linked.
    pub fn user_of(&self, identity: &ServerIdentity) -> MediaServerResult<Option<i64>> {
        Ok(self
            .db
            .read()?
            .query_row(
                "SELECT user_id FROM linked_account WHERE media_server_id = ?1 AND server_user_id = ?2",
                params![identity.media_server_id, identity.server_user_id],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// The AlphaReign user who is linked as the owner of a Plex server: the link the admin made
    /// in Settings, which has no token of its own.
    pub fn owner_user(&self, media_server_id: i64) -> MediaServerResult<Option<i64>> {
        Ok(self
            .db
            .read()?
            .query_row(
                "SELECT user_id FROM linked_account WHERE media_server_id = ?1 AND token IS NULL ORDER BY user_id LIMIT 1",
                [media_server_id],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Tie an identity to an AlphaReign user, with its token. An older link of that user to the server is replaced.
    pub fn link_identity(&self, user_id: i64, identity: &ServerIdentity) -> MediaServerResult<()> {
        if let Some(token) = &identity.token {
            Self::check_token(token)?;
        }
        let conn = self.db.write();
        conn.execute(
            "DELETE FROM linked_account WHERE media_server_id = ?1 AND (user_id = ?2 OR server_user_id = ?3)",
            params![identity.media_server_id, user_id, identity.server_user_id],
        )?;
        conn.execute(
            "INSERT INTO linked_account (user_id, media_server_id, server_user_id, server_username, token)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![user_id, identity.media_server_id, identity.server_user_id, identity.username, identity.token],
        )?;
        Ok(())
    }

    /// The same, for a saved server.
    pub async fn options(&self, id: i64) -> MediaServerResult<ServerInfo> {
        self.get(id)?.client()?.info().await
    }

    pub fn create(&self, kind: &str, name: &str, url: &str, token: &str) -> MediaServerResult<MediaServer> {
        Self::check(kind, name, url)?;
        Self::check_token(token)?;
        let inserted = {
            let conn = self.db.write();
            // Names are unique whatever the case.
            let clash: i64 = conn.query_row(
                "SELECT count(*) FROM media_server WHERE kind = ?1 AND name = ?2 COLLATE NOCASE",
                params![kind, name.trim()],
                |r| r.get(0),
            )?;
            let n = if clash > 0 {
                0
            } else {
                conn.execute(
                    "INSERT INTO media_server (kind, name, url, token, created_at) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(kind, name) DO NOTHING",
                    params![kind, name.trim(), url.trim().trim_end_matches('/'), token.trim(), now()],
                )?
            };
            (n > 0).then(|| conn.last_insert_rowid())
        };
        match inserted {
            Some(id) => self.get(id),
            None => Err(MediaServerError::Invalid(format!(
                "A {} server with that name already exists.",
                if kind == "plex" { "Plex" } else { "Jellyfin" }
            ))),
        }
    }

    /// Change a server. An empty token keeps the saved one only when the server origin has not changed.
    pub fn update(
        &self,
        id: i64,
        name: &str,
        url: &str,
        token: Option<&str>,
        enabled: bool,
    ) -> MediaServerResult<MediaServer> {
        let current = self.get(id)?;
        let url = &ar_db::address::kept(url, &current.url).map_err(|why| MediaServerError::Invalid(why.to_string()))?;
        Self::check(&current.kind, name, url)?;
        let same_origin = {
            let origin = |u: &str| {
                reqwest::Url::parse(u).ok().map(|p| {
                    (
                        p.scheme().to_ascii_lowercase(),
                        p.host_str().unwrap_or_default().to_ascii_lowercase(),
                        p.port_or_known_default(),
                    )
                })
            };
            origin(&current.url).is_some() && origin(&current.url) == origin(url.trim())
        };
        let token = match token.map(str::trim).filter(|t| !t.is_empty()) {
            Some(given) => {
                Self::check_token(given)?;
                given
            }
            None if same_origin => &current.token,
            None => {
                return Err(MediaServerError::Invalid(
                    "Enter the token again when changing the server's address.".into(),
                ));
            }
        };
        self.db.write().execute(
            "UPDATE media_server SET name = ?1, url = ?2, token = ?3, enabled = ?4, last_error = NULL WHERE id = ?5",
            params![name.trim(), url.trim().trim_end_matches('/'), token, enabled, id],
        )?;
        self.get(id)
    }

    pub fn delete(&self, id: i64) -> MediaServerResult<()> {
        self.get(id)?;
        self.db.write().execute("DELETE FROM media_server WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Say which section of the server shows an AlphaReign library. `None` removes the link.
    pub fn link_library(&self, id: i64, library_id: i64, server_key: Option<&str>) -> MediaServerResult<()> {
        self.get(id)?;
        let conn = self.db.write();
        match server_key.map(str::trim).filter(|k| !k.is_empty()) {
            Some(key) => conn.execute(
                "INSERT INTO library_link (media_server_id, library_id, server_key) VALUES (?1, ?2, ?3)
                 ON CONFLICT(media_server_id, library_id) DO UPDATE SET server_key = excluded.server_key",
                params![id, library_id, key],
            )?,
            None => conn.execute(
                "DELETE FROM library_link WHERE media_server_id = ?1 AND library_id = ?2",
                params![id, library_id],
            )?,
        };
        Ok(())
    }

    /// Say which account on the server is an AlphaReign user. `None` removes the link.
    pub fn link_account(&self, id: i64, user_id: i64, account: Option<(&str, &str)>) -> MediaServerResult<()> {
        let server = self.get(id)?;
        if server.kind == "plex"
            && let Some((server_user_id, _)) = account
            && server_user_id != "owner"
        {
            return Err(MediaServerError::Invalid(
                "Only the Plex server owner can be linked here; other Plex users link their own account.".into(),
            ));
        }
        let mut conn = self.db.write();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM linked_account WHERE media_server_id = ?1 AND user_id = ?2", params![id, user_id])?;
        if let Some((server_user_id, server_username)) = account {
            let taken: Option<i64> = tx
                .query_row(
                    "SELECT user_id FROM linked_account WHERE media_server_id = ?1 AND server_user_id = ?2",
                    params![id, server_user_id],
                    |r| r.get(0),
                )
                .optional()?;
            if taken.is_some() {
                return Err(MediaServerError::Invalid(
                    "That account is already linked to another AlphaReign user.".into(),
                ));
            }
            tx.execute(
                "INSERT INTO linked_account (user_id, media_server_id, server_user_id, server_username) VALUES (?1, ?2, ?3, ?4)",
                params![user_id, id, server_user_id, server_username],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    fn set_error(&self, id: i64, error: Option<&str>) {
        let _ = self.db.write().execute("UPDATE media_server SET last_error = ?1 WHERE id = ?2", params![error, id]);
    }

    /// Links that open a title in each media server that shows its library and has it:
    /// (server name, `plex` or `jellyfin`, the link).
    pub async fn play_links(&self, title_id: i64) -> MediaServerResult<Vec<(String, String, String)>> {
        let (library_id, series): (Option<i64>, bool) = self.db.read()?.query_row(
            "SELECT library_id, kind = 'series' FROM title WHERE id = ?1",
            [title_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let Some(library_id) = library_id else { return Ok(vec![]) };
        let ids: Vec<(String, String)> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare(
                "SELECT source, value FROM external_id
                  WHERE title_id = ?1 AND source IN ('tmdb_movie', 'tmdb_tv', 'imdb', 'tvdb')",
            )?;
            stmt.query_map([title_id], |r| {
                let source: String = r.get(0)?;
                Ok((if source.starts_with("tmdb") { "tmdb".to_string() } else { source }, r.get(1)?))
            })?
            .collect::<rusqlite::Result<_>>()?
        };
        let mut links = Vec::new();
        for server in self.list()?.into_iter().filter(|s| s.enabled) {
            let Some(link) = server.links.iter().find(|l| l.library_id == library_id) else { continue };
            // A server that does not answer only means there is no link to it now.
            match server.client()?.play_link(&link.server_key, series, &ids).await {
                Ok(Some(url)) => {
                    // Whoever may watch gets the link: a name and password in it are the admin's.
                    links.push((server.name.clone(), server.kind.clone(), ar_db::address::without_login(&url)))
                }
                Ok(None) => {}
                Err(error) => tracing::debug!(server = %server.name, %error, "no play link from this server"),
            }
        }
        Ok(links)
    }

    /// Tell every server that shows this library to look at it again.
    pub async fn library_changed(&self, library_id: i64) -> MediaServerResult<usize> {
        let mut told = 0;
        for server in self.list()?.into_iter().filter(|s| s.enabled) {
            let Some(link) = server.links.iter().find(|l| l.library_id == library_id) else { continue };
            told += usize::from(self.look_at(&server, &link.server_key).await?);
        }
        Ok(told)
    }

    /// The same for one section of a server, also when no library here has it any more.
    pub async fn section_changed(&self, server_id: i64, key: &str) -> MediaServerResult<bool> {
        match self.list()?.into_iter().find(|server| server.id == server_id && server.enabled) {
            Some(server) => self.look_at(&server, key).await,
            None => Ok(false),
        }
    }

    async fn look_at(&self, server: &MediaServer, key: &str) -> MediaServerResult<bool> {
        let asked = server.client()?.scan(key).await;
        if let Err(error) = &asked {
            tracing::warn!(server = %server.name, %error, "could not start a library scan");
        }
        self.set_error(server.id, asked.as_ref().err().map(|error| error.to_string()).as_deref());
        Ok(asked.is_ok())
    }

    /// The catalogue items of a library that have a file now, by what media servers know them by:
    /// an id source, the id, and for an episode its season and number.
    fn items_on_disk(&self, library_id: i64) -> MediaServerResult<HashMap<ItemKey, i64>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT e.source, e.value, i.season_number, i.episode_number, i.id
             FROM item i JOIN title t ON t.id = i.title_id JOIN external_id e ON e.title_id = t.id
             WHERE t.library_id = ?1 AND i.kind IN ('movie', 'episode') AND i.state IN ('on_disk', 'watched')
               AND e.source IN ('tmdb_movie', 'tmdb_tv', 'imdb', 'tvdb')",
        )?;
        let rows = stmt
            .query_map([library_id], |r| {
                let source: String = r.get(0)?;
                // Both TMDB id kinds are "tmdb" to a media server.
                let source = if source.starts_with("tmdb") { "tmdb".to_string() } else { source };
                let episode = match (r.get::<_, Option<i64>>(2)?, r.get::<_, Option<i64>>(3)?) {
                    (Some(season), Some(number)) => Some((season, number)),
                    _ => None,
                };
                Ok(((source, r.get::<_, String>(1)?, episode), r.get::<_, i64>(4)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// The files that somebody watches now on one of the servers, as it sees them. One that does not answer soon says
    /// nothing.
    pub async fn playing(&self) -> MediaServerResult<Vec<String>> {
        let mut files = Vec::new();
        for server in self.list()?.into_iter().filter(|server| server.enabled) {
            let Some(kind) = Kind::parse(&server.kind) else { continue };
            let client = Client::with_timeout(kind, &server.url, &server.token, std::time::Duration::from_secs(5));
            match client.playing().await {
                Ok(playing) => files.extend(playing),
                Err(error) => tracing::debug!(server = %server.name, %error, "who watches there is not known"),
            }
        }
        Ok(files)
    }

    /// Read played marks from every server and pass changes to the lifecycle rules.
    pub async fn sync_watched(&self) -> MediaServerResult<SyncReport> {
        let mut report = SyncReport::default();
        // An import writes old marks as history. Read here meanwhile, they would count as new.
        let importing: bool = self.db.read()?.query_row(
            "SELECT EXISTS (SELECT 1 FROM takeover_run WHERE state = 'importing')",
            [],
            |r| r.get(0),
        )?;
        if importing {
            return Ok(report);
        }
        for server in self.list()?.into_iter().filter(|s| s.enabled) {
            if server.links.is_empty() || server.accounts.is_empty() {
                continue;
            }
            report.servers += 1;
            match self.sync_server(&server, &mut report).await {
                Ok(()) => self.set_error(server.id, None),
                Err(
                    error @ (MediaServerError::Db(_) | MediaServerError::Sqlite(_) | MediaServerError::Lifecycle(_)),
                ) => {
                    return Err(error);
                }
                Err(error) => {
                    self.set_error(server.id, Some(&error.to_string()));
                    report.errors.push(format!("{}: {error}", server.name));
                }
            }
        }
        Ok(report)
    }

    async fn sync_server(&self, server: &MediaServer, report: &mut SyncReport) -> MediaServerResult<()> {
        let client = server.client()?;
        for link in &server.links {
            let items = self.items_on_disk(link.library_id)?;
            if items.is_empty() {
                continue;
            }
            let item_ids: HashSet<i64> = items.values().copied().collect();
            let series_library: bool = self.db.read()?.query_row(
                "SELECT kind IN ('series', 'anime') FROM library WHERE id = ?1",
                [link.library_id],
                |r| r.get(0),
            )?;
            for account in &server.accounts {
                // A person with their own token is asked for as themself; a failure there
                // (a share that was taken back) must not stop the others.
                let own = account.token.as_deref().map(|token| client.with_token(token));
                let asked = own.as_ref().unwrap_or(&client);
                let answer = if series_library {
                    asked.played_episodes(&link.server_key, &account.server_user_id).await
                } else {
                    asked.played_movies(&link.server_key, &account.server_user_id).await
                };
                let played = match answer {
                    Ok(played) => played,
                    Err(error) if own.is_some() => {
                        report.errors.push(format!(
                            "{} ({}): {error}",
                            server.name,
                            account.server_username.as_deref().unwrap_or("a user")
                        ));
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                let mut played_items: HashMap<i64, i64> = HashMap::new();
                let mut timed: HashSet<i64> = HashSet::new();
                for entry in played {
                    let ids = [("tmdb", entry.tmdb), ("tvdb", entry.tvdb), ("imdb", entry.imdb)];
                    let item = ids
                        .into_iter()
                        .find_map(|(source, id)| items.get(&(source.to_string(), id?, entry.episode)).copied());
                    if let Some(item) = item {
                        if entry.played_at.is_some() {
                            timed.insert(item);
                        }
                        // The same title twice on the server: the newest viewing.
                        let at = entry.played_at.unwrap_or_else(now);
                        played_items.entry(item).and_modify(|known| *known = at.max(*known)).or_insert(at);
                    }
                }
                // What AlphaReign already recorded for this user, with the time, and which of it came
                // from this server.
                let (known, known_here): (HashMap<i64, i64>, HashSet<i64>) = {
                    let conn = self.db.read()?;
                    let mut stmt =
                        conn.prepare("SELECT item_id, played_at, media_server_id FROM watch_state WHERE user_id = ?1")?;
                    let rows = stmt.query_map([account.user_id], |r| {
                        Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, Option<i64>>(2)?))
                    })?;
                    let (mut all, mut here) = (HashMap::new(), HashSet::new());
                    for row in rows {
                        let (item, at, from_server) = row?;
                        if item_ids.contains(&item) {
                            all.insert(item, at);
                            if from_server == Some(server.id) {
                                here.insert(item);
                            }
                        }
                    }
                    (all, here)
                };
                // What the import read already. Without a mark here somebody took it off, and it does not come back.
                let imported: HashMap<i64, i64> = {
                    let conn = self.db.read()?;
                    let mut stmt = conn.prepare(
                        "SELECT item_id, played_at FROM play_elsewhere WHERE user_id = ?1 AND played_at > 0",
                    )?;
                    stmt.query_map([account.user_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                        .collect::<rusqlite::Result<_>>()?
                };
                for (&item, &played_at) in &played_items {
                    match known.get(&item) {
                        None if imported
                            .get(&item)
                            .is_some_and(|&read| played_at <= read || !timed.contains(&item)) => {}
                        // Left alone since the import, and seen before it.
                        None if hands_off::since(&self.db, item)?
                            .is_some_and(|since| played_at < since || !timed.contains(&item)) =>
                        {
                            self.lifecycle.record_history(account.user_id, item, played_at)?;
                            report.newly_watched += 1;
                        }
                        None => {
                            self.lifecycle.record_watched(account.user_id, item, played_at, Some(server.id))?;
                            report.newly_watched += 1;
                        }
                        // Watched once more. A server that gives no time said "now" above, which is
                        // no second viewing.
                        Some(&at) if played_at > at && timed.contains(&item) => {
                            self.lifecycle.record_watched(account.user_id, item, played_at, Some(server.id))?;
                        }
                        Some(_) => {}
                    }
                }
                let mut not_said: HashSet<i64> =
                    known_here.iter().copied().filter(|item| !played_items.contains_key(item)).collect();
                let looked_at = (
                    server.id,
                    link.server_key.clone(),
                    link.library_id,
                    account.user_id,
                    account.server_user_id.clone(),
                );
                {
                    let mut all = self.not_said.lock().unwrap_or_else(|e| e.into_inner());
                    if !must_list(all.get(&looked_at), &not_said, now()) {
                        // One that is named again is asked about anew when it goes missing once more.
                        if let Some(last) = all.get_mut(&looked_at) {
                            last.items = not_said;
                        }
                        continue;
                    }
                }
                let remember = |items: HashSet<i64>, seconds: i64| {
                    let last = NotSaid { items, again_at: now() + seconds };
                    self.not_said.lock().unwrap_or_else(|e| e.into_inner()).insert(looked_at.clone(), last);
                };
                // Not among what was played: marked as not played, or gone from the server, which says nothing
                // about the person. Only the first takes the mark back.
                let there = match asked.items(&link.server_key, series_library, Some(&account.server_user_id)).await {
                    Ok(there) => there,
                    Err(error) => {
                        report.errors.push(format!("{}: {error}", server.name));
                        remember(not_said, LIST_AFTER_ERROR_SECONDS);
                        continue;
                    }
                };
                let not_played: HashSet<i64> = there
                    .into_iter()
                    .filter(|entry| !entry.played)
                    .filter_map(|entry| {
                        [("tmdb", entry.tmdb), ("tvdb", entry.tvdb), ("imdb", entry.imdb)]
                            .into_iter()
                            .find_map(|(source, id)| items.get(&(source.to_string(), id?, entry.episode)).copied())
                    })
                    .collect();
                // A mark from before the files of its title were moved: the server may have the new file without what
                // it knew of the old one, or answer from before. That says nothing about the person.
                let moved_since: HashSet<i64> = {
                    let conn = self.db.read()?;
                    let mut stmt = conn.prepare(
                        "SELECT w.item_id FROM watch_state w JOIN item i ON i.id = w.item_id
                           JOIN takeover_go_title t ON t.title_id = i.title_id
                          WHERE w.user_id = ?1 AND t.state NOT IN ('waits', 'left') AND t.changed_at >= w.played_at",
                    )?;
                    stmt.query_map([account.user_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
                };
                for item in not_said.extract_if(|item| not_played.contains(item) && !moved_since.contains(item)) {
                    self.lifecycle.record_unwatched(account.user_id, item)?;
                    report.no_longer_watched += 1;
                }
                remember(not_said, LIST_AGAIN_SECONDS);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_missing_items_are_asked_about_once_a_day() {
        let set = |ids: &[i64]| ids.iter().copied().collect::<HashSet<i64>>();
        let last = NotSaid { items: set(&[1, 2]), again_at: 1000 };
        assert!(must_list(None, &set(&[1]), 0));
        assert!(!must_list(None, &set(&[]), 0));
        assert!(!must_list(Some(&last), &set(&[1, 2]), 999));
        assert!(must_list(Some(&last), &set(&[1, 2]), 1000));
        // One more is new. One less is no question.
        assert!(must_list(Some(&last), &set(&[1, 2, 3]), 0));
        assert!(!must_list(Some(&last), &set(&[2]), 0));
        assert!(!must_list(Some(&last), &set(&[]), 2000));
    }
}
