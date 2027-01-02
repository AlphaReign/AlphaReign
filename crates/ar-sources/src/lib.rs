//! Bringing in what other apps already have: the titles Sonarr, Radarr and Shoko keep, with
//! their ids. Only metadata comes in; their files are never read. The titles come in as
//! requested (what the app looks out for is asked for), as watched (seen, nothing fetched), or
//! only added (in the catalogue, nothing more).
//!
//! Titles are matched by their ids (TMDB, then TVDB and IMDb through TMDB), never by name.
//! Before a request is made the library folders are looked through, so that a file that is
//! there already is not fetched again. The other apps are only read from. Running an import
//! again changes nothing that is already in.

pub mod anidb_series;
pub mod app_rules;
pub mod apps;
pub mod theintrodb;

use ar_catalog::{Catalog, CatalogError, CatalogResult, Found, Library};
use ar_db::rusqlite::{self, OptionalExtension, params};
use ar_db::{Db, DbError, hands_off, now};
use ar_import::Importer;
use ar_lifecycle::{Lifecycle, LifecycleError, RequestScope};
use serde::Serialize;

pub use app_rules::{AppCondition, AppFormat, AppNames, AppProfile, AppRules, AppSize};
pub use apps::{AppClient, AppFile, AppKind, AppTitle};

/// Job that imports from one Sonarr, Radarr or Shoko. Payload: `sourceId`, `userId`.
pub const JOB_IMPORT_APP: &str = "import_app";
/// Job that adds one anime found at AniDB. Payload: `aid`, `libraryId`, `userId`, `request`.
pub const JOB_ADD_ANIME: &str = "anidb_add";

/// The most lines a report lists of what was not taken.
const MAX_SKIPPED: usize = 200;

#[derive(Debug, thiserror::Error)]
pub enum SourceError {
    #[error(transparent)]
    Db(#[from] DbError),
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Catalog(#[from] CatalogError),
    #[error(transparent)]
    Lifecycle(#[from] LifecycleError),
    #[error("{0}")]
    Invalid(String),
    #[error("{0} was not found")]
    NotFound(&'static str),
    #[error("the app could not be reached: {0}")]
    Unreachable(String),
    #[error("{0}")]
    Refused(String),
    #[error("the app sent an answer AlphaReign cannot read: {0}")]
    BadAnswer(String),
}

pub type SourceResult<T> = Result<T, SourceError>;

/// A saved Sonarr, Radarr or Shoko.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    pub id: i64,
    pub kind: String,
    pub name: String,
    #[serde(serialize_with = "ar_db::address::serialize")]
    pub url: String,
    #[serde(skip)]
    api_key: String,
}

impl Source {
    pub fn client(&self) -> SourceResult<AppClient> {
        let kind = AppKind::parse(&self.kind).ok_or_else(|| SourceError::Invalid("Unknown kind of app.".into()))?;
        Ok(AppClient::new(kind, &self.url, &self.api_key))
    }
}

const KEY_AGAIN: &str = "Enter the API key again when changing the app's address.";

/// Whether both addresses lead to the same server: scheme, name and port. What is no address is never the same.
fn same_origin(a: &str, b: &str) -> bool {
    let origin = |text: &str| {
        let url = reqwest::Url::parse(text.trim()).ok()?;
        Some((url.scheme().to_string(), url.host_str()?.to_lowercase(), url.port_or_known_default()))
    };
    origin(a).is_some_and(|a| Some(a) == origin(b))
}

/// The saved connections to other apps. Needs only the database.
#[derive(Clone)]
pub struct Connections {
    db: Db,
}

impl Connections {
    pub fn new(db: Db) -> Self {
        Self { db }
    }

    pub fn list(&self) -> SourceResult<Vec<Source>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare("SELECT id, kind, name, url, api_key FROM import_source ORDER BY kind, name")?;
        let list = stmt
            .query_map([], |r| {
                Ok(Source { id: r.get(0)?, kind: r.get(1)?, name: r.get(2)?, url: r.get(3)?, api_key: r.get(4)? })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(list)
    }

    pub fn get(&self, id: i64) -> SourceResult<Source> {
        self.list()?.into_iter().find(|s| s.id == id).ok_or(SourceError::NotFound("The app"))
    }

    /// Check that the app answers with this address and key. Returns its name and version.
    pub async fn check(&self, kind: &str, url: &str, api_key: &str) -> SourceResult<String> {
        let kind =
            AppKind::parse(kind).ok_or_else(|| SourceError::Invalid("Choose Sonarr, Radarr or Shoko.".into()))?;
        let url = url.trim();
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err(SourceError::Invalid("The address must start with http:// or https://.".into()));
        }
        if api_key.trim().is_empty() {
            return Err(SourceError::Invalid("Enter the API key.".into()));
        }
        AppClient::new(kind, url, api_key).check().await
    }

    /// The same for a change of an app that is saved. A key left empty is the saved one, which goes only to the address it was given
    /// for.
    pub async fn check_change(&self, id: i64, url: &str, api_key: &str) -> SourceResult<String> {
        let saved = self.get(id)?;
        let url = self.whole_address(Some(id), url)?;
        if !api_key.trim().is_empty() {
            return self.check(&saved.kind, &url, api_key).await;
        }
        if !same_origin(&saved.url, &url) {
            return Err(SourceError::Invalid(KEY_AGAIN.into()));
        }
        self.check(&saved.kind, &url, &saved.api_key).await
    }

    /// The address from a form, with the password that is saved for this app where the form shows it hidden.
    pub fn whole_address(&self, id: Option<i64>, url: &str) -> SourceResult<String> {
        let saved = id.map(|id| self.get(id)).transpose()?.map(|source| source.url).unwrap_or_default();
        ar_db::address::kept(url, &saved).map_err(|why| SourceError::Invalid(why.to_string()))
    }

    /// Save a connection. A key left empty keeps the one saved before, when there is one.
    pub fn save(&self, id: Option<i64>, kind: &str, name: &str, url: &str, api_key: &str) -> SourceResult<Source> {
        let kind =
            AppKind::parse(kind).ok_or_else(|| SourceError::Invalid("Choose Sonarr, Radarr or Shoko.".into()))?;
        let name = name.trim();
        let name = if name.is_empty() { kind.label() } else { name };
        let url = self.whole_address(id, url)?;
        let url = url.trim_end_matches('/');
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err(SourceError::Invalid("The address must start with http:// or https://.".into()));
        }
        let conn = self.db.write();
        let result = match id {
            Some(id) => {
                let key = api_key.trim();
                if key.is_empty() {
                    let old_url: Option<String> =
                        conn.query_row("SELECT url FROM import_source WHERE id = ?1", [id], |r| r.get(0)).optional()?;
                    if !old_url.is_some_and(|old| same_origin(&old, url)) {
                        return Err(SourceError::Invalid(KEY_AGAIN.into()));
                    }
                }
                conn.execute(
                    "UPDATE import_source SET name = ?1, url = ?2, api_key = CASE WHEN ?3 = '' THEN api_key ELSE ?3 END
                     WHERE id = ?4",
                    params![name, url, key, id],
                )
                .map(|_| id)
            }
            None => {
                if api_key.trim().is_empty() {
                    return Err(SourceError::Invalid("Enter the API key.".into()));
                }
                conn.execute(
                    "INSERT INTO import_source (kind, name, url, api_key, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![kind.as_str(), name, url, api_key.trim(), now()],
                )
                .map(|_| conn.last_insert_rowid())
            }
        };
        drop(conn);
        match result {
            Ok(id) => self.get(id),
            Err(rusqlite::Error::SqliteFailure(e, _)) if e.code == rusqlite::ErrorCode::ConstraintViolation => {
                Err(SourceError::Invalid(format!("There is already a {} named {name}.", kind.label())))
            }
            Err(e) => Err(e.into()),
        }
    }

    pub fn delete(&self, id: i64) -> SourceResult<()> {
        self.db.write().execute("DELETE FROM import_source WHERE id = ?1", [id])?;
        Ok(())
    }
}

/// How the titles of a Sonarr, Radarr or Shoko come in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImportMode {
    /// What the app looks out for is asked for: AlphaReign fetches what is not on disk.
    Requested,
    /// Everything is marked as seen by the person who imports. Nothing is fetched.
    Watched,
    /// The titles are put in the catalogue and nothing more: no request, no mark.
    Added,
}

impl ImportMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "requested" => Some(Self::Requested),
            "watched" => Some(Self::Watched),
            "added" => Some(Self::Added),
            _ => None,
        }
    }
}

/// What one import did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    /// "Sonarr (Sonarr)", "Plex (Den)".
    pub source: String,
    /// How the titles came in. `None` for a media server.
    pub mode: Option<ImportMode>,
    /// Titles the source has.
    pub titles: usize,
    /// Titles that were new to AlphaReign.
    pub added: usize,
    /// Titles AlphaReign had already.
    pub known: usize,
    /// Requests made for what the source looks out for.
    pub requested: usize,
    /// Titles marked as seen.
    pub watched: usize,
    /// Files the source has.
    pub files: usize,
    /// Files recorded now.
    pub files_added: usize,
    /// Files AlphaReign had already.
    pub files_known: usize,
    /// Titles and files that were not taken, with why. At most 200 are listed.
    pub skipped: Vec<(String, String)>,
    /// How many were not taken in all.
    pub skipped_count: usize,
    /// Advisory shown when the source app reports existing files on disk that were not found in AlphaReign's library folders.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

impl ImportReport {
    fn skip(&mut self, what: impl Into<String>, why: impl Into<String>) {
        self.skipped_count += 1;
        if self.skipped.len() < MAX_SKIPPED {
            self.skipped.push((what.into(), why.into()));
        }
    }
}

/// The ids a title is known by in another app.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Ids {
    pub series: bool,
    pub tmdb: Option<i64>,
    pub tvdb: Option<i64>,
    pub imdb: Option<String>,
}

impl Ids {
    /// The ids as the catalogue keeps them, the best first.
    pub fn known(&self) -> Vec<(&'static str, String)> {
        let mut known = vec![];
        if let Some(tmdb) = self.tmdb {
            known.push((if self.series { "tmdb_tv" } else { "tmdb_movie" }, tmdb.to_string()));
        }
        if let Some(tvdb) = self.tvdb.filter(|_| self.series) {
            known.push(("tvdb", tvdb.to_string()));
        }
        if let Some(imdb) = &self.imdb {
            known.push(("imdb", imdb.clone()));
        }
        known
    }
}

/// The title of the catalogue that a set of ids is. Nobody is asked.
pub fn title_here(catalog: &Catalog, ids: &Ids) -> CatalogResult<Option<i64>> {
    for (source, value) in ids.known() {
        if let Some(id) = catalog.title_id_for(source, &value)?
            && (catalog.title(id)?.kind == "series") == ids.series
        {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

/// Why a title that another app looks out for is not asked for; none when it may be. The app has it and AlphaReign
/// does not see it: most likely the folders differ, and asking for it would download a whole library again.
pub fn why_not_requested(db: &Db, title_id: i64, from: &AppTitle, app: &str) -> SourceResult<Option<String>> {
    if let Some(why) = hands_off::whole_title(db, title_id)? {
        return Ok(Some(format!("it was not requested: {why}")));
    }
    let has_any_file: bool = db.read()?.query_row(
        "SELECT EXISTS(SELECT 1 FROM media_file f JOIN item i ON i.id = f.item_id
                        WHERE i.title_id = ?1 AND f.deleted_at IS NULL)",
        [title_id],
        |r| r.get(0),
    )?;
    Ok((from.has_file && !has_any_file).then(|| {
        format!(
            "it was not requested: {app} has files of it, and none are in AlphaReign's library folder. Request it by hand if it should be downloaded"
        )
    }))
}

/// Ask for a title as the other app looks out for it: for a series, the seasons it looks out
/// for. Returns whether a request was made now.
pub fn request_from(
    db: &Db,
    lifecycle: &Lifecycle,
    title_id: i64,
    from: &AppTitle,
    by_user: i64,
) -> SourceResult<bool> {
    let open: bool = db.read()?.query_row(
        "SELECT EXISTS(SELECT 1 FROM request WHERE user_id = ?1 AND title_id = ?2 AND state IN ('active', 'pending'))",
        params![by_user, title_id],
        |r| r.get(0),
    )?;
    if open {
        return Ok(false);
    }
    let scope = from.series.then(|| {
        if from.seasons.is_empty() {
            RequestScope { only_new: true, ..Default::default() }
        } else if from.seasons.len() >= from.season_count {
            // Every season, and the ones still to come.
            RequestScope::default()
        } else {
            RequestScope { seasons: Some(from.seasons.clone()), ..Default::default() }
        }
    });
    lifecycle.request_title_scoped(by_user, true, title_id, scope.as_ref())?;
    Ok(true)
}

/// Which title a set of ids is, in the catalogue or else at TMDB. Nothing is added, and never by name.
/// `None` when nobody knows them.
pub async fn find_title(catalog: &Catalog, ids: &Ids) -> CatalogResult<Option<Found>> {
    if let Some(id) = title_here(catalog, ids)? {
        return Ok(Some(Found::Here(id)));
    }
    if let Some(tmdb) = ids.tmdb {
        return Ok(Some(Found::AtTmdb(tmdb)));
    }
    for (source, value) in ids.known() {
        let (movies, shows) = catalog.tmdb().find(source, &value).await?;
        if let Some(tmdb) = if ids.series { shows.first() } else { movies.first() } {
            let here = catalog.title_id_for(if ids.series { "tmdb_tv" } else { "tmdb_movie" }, &tmdb.to_string())?;
            return Ok(Some(here.map_or(Found::AtTmdb(*tmdb), Found::Here)));
        }
    }
    Ok(None)
}

/// Does the imports.
#[derive(Clone)]
pub struct Sources {
    db: Db,
    catalog: Catalog,
    lifecycle: Lifecycle,
    importer: Importer,
    connections: Connections,
    /// Where the list that ties AniDB anime to TVDB series is kept. Without it the list is not used.
    cache_dir: Option<std::path::PathBuf>,
    /// AniDB, for an anime that TVDB and TMDB do not have.
    anidb: Option<ar_anidb::AniDb>,
    /// The list itself, when it was given. For tests.
    anime_list: Option<std::sync::Arc<ar_anidb::mapping::AnimeList>>,
}

impl Sources {
    pub fn new(db: Db, catalog: Catalog, lifecycle: Lifecycle, importer: Importer) -> Self {
        let connections = Connections::new(db.clone());
        Self { db, catalog, lifecycle, importer, connections, cache_dir: None, anidb: None, anime_list: None }
    }

    /// Keep the list that ties AniDB anime to TVDB series in this folder, and use it for what
    /// Shoko knows by its AniDB id alone.
    pub fn with_cache_dir(mut self, cache_dir: std::path::PathBuf) -> Self {
        self.cache_dir = Some(cache_dir);
        self
    }

    /// Read an anime that no other source has from AniDB itself.
    pub fn with_anidb(mut self, anidb: ar_anidb::AniDb) -> Self {
        self.anidb = Some(anidb);
        self
    }

    /// The catalogue title of an anime that is known by its AniDB id alone, read from AniDB
    /// when it is new. Only an anime library takes one.
    async fn anidb_title(&self, aid: i64, library: &Library) -> Result<(i64, bool), String> {
        if let Some(id) = self.catalog.title_id_for("anidb", &aid.to_string()).map_err(|e| e.to_string())? {
            return Ok((id, false));
        }
        if library.kind != "anime" {
            return Err(format!(
                "it is known by its AniDB id alone ({aid}), and only an anime library takes such a title"
            ));
        }
        let Some(anidb) = self.anidb.as_ref() else {
            return Err(format!("it is known by its AniDB id alone ({aid}), and AniDB is not set up"));
        };
        if let Some(why) = anidb.why_no_titles() {
            return Err(format!("it is known by its AniDB id alone ({aid}), and it cannot be read from AniDB: {why}"));
        }
        let series = anidb_series::fetch(anidb, aid)
            .await
            .map_err(|e| format!("AniDB could not be asked about anime {aid}: {e}"))?
            .ok_or_else(|| format!("AniDB does not know anime {aid}"))?;
        self.catalog.upsert_anidb_series(&series, library.id).map_err(|e| e.to_string())
    }

    /// Put an anime found at AniDB in an anime library. The series it is part of at TVDB is
    /// taken from TMDB when both know it; else it is read from AniDB itself. Returns the title
    /// and whether it is new.
    pub async fn add_anime(&self, aid: i64, library_id: i64) -> Result<(i64, bool), String> {
        let library = self.catalog.library(library_id).map_err(|e| e.to_string())?;
        if library.kind != "anime" {
            return Err(format!("{} is not an anime library", library.name));
        }
        if let Some(id) = self.catalog.title_id_for("anidb", &aid.to_string()).map_err(|e| e.to_string())? {
            return Ok((id, false));
        }
        let mut one = [AppTitle { series: true, anime: true, anidb: Some(aid), ..Default::default() }];
        self.tie_anidb_to_tvdb(&mut one).await;
        // Why the TVDB way did not give the title, said if AniDB cannot give it either.
        let tvdb_why = match one[0].tvdb {
            None => format!("the anime list ties AniDB anime {aid} to no TVDB series"),
            Some(tvdb) => {
                let ids = Ids { series: true, tmdb: None, tvdb: Some(tvdb), imdb: None };
                match self.title_for(&ids, library.id).await {
                    Ok(found) => {
                        self.db
                            .write()
                            .execute(
                                "INSERT OR IGNORE INTO external_id (title_id, source, value) VALUES (?1, 'anidb', ?2)",
                                params![found.0, aid.to_string()],
                            )
                            .map_err(|e| e.to_string())?;
                        return Ok(found);
                    }
                    Err(why) => format!("TVDB series {tvdb} could not be added through TMDB: {why}"),
                }
            }
        };
        self.anidb_title(aid, &library).await.map_err(|why| format!("{tvdb_why}; {why}"))
    }

    /// Use this list and fetch none. For tests.
    pub fn with_anime_list(mut self, list: ar_anidb::mapping::AnimeList) -> Self {
        self.anime_list = Some(std::sync::Arc::new(list));
        self
    }

    /// Shoko knows an anime by its AniDB id, and often by nothing else. The anime list says
    /// which TVDB series each AniDB anime is part of; several anime (seasons) can be one series.
    async fn tie_anidb_to_tvdb(&self, titles: &mut [AppTitle]) {
        let bare = |t: &AppTitle| t.tmdb.is_none() && t.tvdb.is_none() && t.imdb.is_none() && t.anidb.is_some();
        if !titles.iter().any(bare) {
            return;
        }
        let loaded;
        let list = match (&self.anime_list, &self.cache_dir) {
            (Some(list), _) => list.as_ref(),
            (None, Some(cache_dir)) => match ar_anidb::mapping::AnimeList::load(cache_dir).await {
                Ok(list) => {
                    loaded = list;
                    &loaded
                }
                Err(error) => {
                    tracing::warn!(%error, "the anime list could not be read; titles with only an AniDB id are not taken");
                    return;
                }
            },
            (None, None) => return,
        };
        for title in titles.iter_mut().filter(|t| bare(t)) {
            let tvdb = title.anidb.and_then(|aid| list.place(aid)).and_then(|place| place.tvdb_id.parse::<i64>().ok());
            if let Some(tvdb) = tvdb {
                title.tvdb = Some(tvdb);
                title.series = true;
            }
        }
    }

    /// Bring in the titles of a Sonarr, Radarr or Shoko: their metadata only, never their files.
    ///
    /// `Requested`: what the app looks out for becomes a request by `by_user`. Before any request
    /// is made the library folders are looked through, so that nothing that is already on disk
    /// is downloaded again. When that cannot be done, no request is made. `Watched`: every title
    /// is marked as seen by `by_user`, and nothing is fetched. `Added`: nothing more is done.
    pub async fn import_app(&self, source_id: i64, by_user: i64, mode: ImportMode) -> SourceResult<ImportReport> {
        let source = self.connections.get(source_id)?;
        let kind = AppKind::parse(&source.kind).ok_or_else(|| SourceError::Invalid("Unknown kind of app.".into()))?;
        let mut titles = source.client()?.titles().await?;
        self.library_for_app(kind)?;
        if kind == AppKind::Shoko {
            self.tie_anidb_to_tvdb(&mut titles).await;
        }
        let mut report = ImportReport {
            source: format!("{} ({})", kind.label(), source.name),
            mode: Some(mode),
            titles: titles.len(),
            ..Default::default()
        };
        // First the titles, so that the files of the media servers find them.
        let mut brought: Vec<(i64, &AppTitle)> = Vec::new();
        for title in &titles {
            if let Some(id) = self.import_app_title(title, &mut report).await? {
                brought.push((id, title));
            }
        }
        match mode {
            ImportMode::Added => {}
            ImportMode::Watched => {
                for (title_id, _) in &brought {
                    if self.mark_seen(*title_id, by_user)? {
                        report.watched += 1;
                    }
                }
            }
            ImportMode::Requested => {
                let wanted: Vec<&(i64, &AppTitle)> = brought.iter().filter(|(_, t)| t.monitored).collect();
                if !wanted.is_empty() {
                    match self.files_first(&mut report).await {
                        Ok(()) => {
                            let source_has_files = wanted.iter().any(|(_, t)| t.has_file);
                            let found_any_files = report.files_added > 0
                                || report.files_known > 0
                                || self
                                    .db
                                    .read()
                                    .ok()
                                    .and_then(|conn| {
                                        conn.query_row(
                                            "SELECT EXISTS(SELECT 1 FROM media_file WHERE deleted_at IS NULL)",
                                            [],
                                            |r| r.get::<_, bool>(0),
                                        )
                                        .ok()
                                    })
                                    .unwrap_or(false);
                            if source_has_files && !found_any_files {
                                report.warning = Some(format!(
                                    "{} reports existing files on disk, yet none were found in AlphaReign's library folders. Point your AlphaReign library at the same media folder and run Find files so existing titles are not downloaded again.",
                                    kind.label()
                                ));
                            }
                            for (title_id, from) in wanted {
                                if let Some(why) = why_not_requested(&self.db, *title_id, from, kind.label())? {
                                    report.skip(from.name.clone(), why);
                                    continue;
                                }
                                if request_from(&self.db, &self.lifecycle, *title_id, from, by_user)? {
                                    report.requested += 1;
                                }
                            }
                        }
                        Err(why) => report.skip(
                            "Requests",
                            format!(
                                "none were made: {why}. Without a look through the library folders, AlphaReign \
                                 would download again what is already there. Import again when the folder can be read"
                            ),
                        ),
                    }
                }
            }
        }
        self.finish(&report, by_user)?;
        Ok(report)
    }

    /// Put one title of another app in the catalogue. Returns its id, or `None` when it was not taken.
    async fn import_app_title(&self, from: &AppTitle, report: &mut ImportReport) -> SourceResult<Option<i64>> {
        let label = match from.year {
            Some(year) => format!("{} ({year})", from.name),
            None => from.name.clone(),
        };
        let kind = match (from.series, from.anime) {
            (false, _) => "movie",
            (true, false) => "series",
            (true, true) => "anime",
        };
        let Some(library) = self.library_for(kind, from.root_folder.as_deref())? else {
            report
                .skip(label, format!("AlphaReign has no {} library", if kind == "movie" { "movie" } else { "series" }));
            return Ok(None);
        };
        let ids = Ids { series: from.series, tmdb: from.tmdb, tvdb: from.tvdb, imdb: from.imdb.clone() };
        let anidb_alone = from.anidb.filter(|_| ids.tmdb.is_none() && ids.tvdb.is_none() && ids.imdb.is_none());
        let found = match anidb_alone {
            Some(aid) => self.anidb_title(aid, &library).await,
            None => self.title_for(&ids, library.id).await,
        };
        // What TVDB or TMDB does not have after all is read from AniDB, when AniDB knows it.
        let found = match (found, from.anidb) {
            (Err(why), Some(aid)) if anidb_alone.is_none() && library.kind == "anime" => {
                self.anidb_title(aid, &library).await.map_err(|_| why)
            }
            (found, _) => found,
        };
        let (title_id, is_new) = match found {
            Ok(found) => found,
            Err(why) => {
                report.skip(label, why);
                return Ok(None);
            }
        };
        if is_new {
            report.added += 1;
        } else {
            report.known += 1;
        }
        if let Some(anidb) = from.anidb {
            self.db.write().execute(
                "INSERT OR IGNORE INTO external_id (title_id, source, value) VALUES (?1, 'anidb', ?2)",
                params![title_id, anidb.to_string()],
            )?;
        }
        if is_new && library.retention == "jit" {
            // What another app kept is kept here too, until someone says otherwise on the title page.
            self.catalog.set_title_retention(title_id, Some("keep"))?;
        }
        Ok(Some(title_id))
    }

    /// Look through the folders of the movie, series and anime libraries before requests are
    /// made, so that a file that is there already is known and not fetched again. The error
    /// says why it could not be done.
    async fn files_first(&self, report: &mut ImportReport) -> Result<(), String> {
        let libraries = self.catalog.libraries().map_err(|e| e.to_string())?;
        for library in libraries.iter().filter(|l| matches!(l.kind.as_str(), "movie" | "series" | "anime")) {
            let scan =
                self.importer.scan_library(library.id).await.map_err(|e| {
                    format!("the folder of the library {} could not be looked through ({e})", library.name)
                })?;
            report.files += scan.files;
            report.files_added += scan.added;
            report.files_known += scan.known;
            for (file, why) in scan.unmatched {
                report.skip(format!("{}/{file}", library.folder), why);
            }
        }
        Ok(())
    }

    /// Mark everything of a title that has come out as seen by `user_id`, as a person can on the
    /// title page. Nothing is fetched for it. Returns whether anything was newly marked.
    fn mark_seen(&self, title_id: i64, user_id: i64) -> SourceResult<bool> {
        let title = self.catalog.title(title_id)?;
        let today = ar_catalog::today();
        let items: Vec<i64> = title
            .items
            .iter()
            .filter(|i| i.season_number.unwrap_or(1) > 0 && i.has_aired(&today))
            .map(|i| i.id)
            .collect();
        Ok(self.lifecycle.mark_watched_many(user_id, title_id, &items, true)? > 0)
    }

    fn finish(&self, report: &ImportReport, by_user: i64) -> SourceResult<()> {
        self.lifecycle.record(
            "imported",
            None,
            None,
            Some(by_user),
            &format!(
                "Imported from {}: {} new titles, {} requested, {} files",
                report.source, report.added, report.requested, report.files_added
            ),
        )?;
        Ok(())
    }

    /// Each app has a library its titles go to: Radarr a movie library, Sonarr a series library,
    /// Shoko an anime library. When there is none of that kind, one is made: Movies, Series or
    /// Anime, keeping its files, with the quality of a library that is there.
    fn library_for_app(&self, kind: AppKind) -> SourceResult<()> {
        let (library_kind, name) = match kind {
            AppKind::Radarr => ("movie", "Movies"),
            AppKind::Sonarr => ("series", "Series"),
            AppKind::Shoko => ("anime", "Anime"),
        };
        let libraries = self.catalog.libraries()?;
        if libraries.iter().any(|l| l.kind == library_kind) {
            return Ok(());
        }
        // The quality of the nearest library: a series library for anime, else any, else the first there is.
        let near = libraries
            .iter()
            .find(|l| l.kind == "series" && l.is_default && library_kind == "anime")
            .or(libraries.iter().find(|l| l.kind != "music"));
        let quality = match near {
            Some(library) => library.quality_profile_id,
            None => self.catalog.quality_profiles()?.first().map(|p| p.id).unwrap_or(1),
        };
        // A name that is taken by a library of another kind gets a number.
        let name = (1..)
            .map(|n| if n == 1 { name.to_string() } else { format!("{name} {n}") })
            .find(|name| {
                !libraries.iter().any(|l| l.name.eq_ignore_ascii_case(name) || l.folder.eq_ignore_ascii_case(name))
            })
            .unwrap_or_else(|| name.to_string());
        self.catalog.create_library(&name, library_kind, "keep", quality)?;
        Ok(())
    }

    /// The library a title of this kind goes to: the one whose folder has the name of the other
    /// app's root folder, else the default one. An anime goes to an anime library when there is one.
    fn library_for(&self, kind: &str, root_folder: Option<&str>) -> SourceResult<Option<Library>> {
        let libraries = self.catalog.libraries()?;
        let kinds: &[&str] = match kind {
            "anime" => &["anime", "series"],
            "series" => &["series"],
            _ => &["movie"],
        };
        let root_name = root_folder
            .map(|root| root.replace('\\', "/"))
            .and_then(|root| root.trim_end_matches('/').rsplit('/').next().map(str::to_lowercase))
            .filter(|name| !name.is_empty());
        for kind in kinds {
            let of_kind: Vec<&Library> = libraries.iter().filter(|l| l.kind == *kind).collect();
            if let Some(name) = &root_name
                && let Some(library) = of_kind.iter().find(|l| l.folder.to_lowercase() == *name)
            {
                return Ok(Some((*library).clone()));
            }
            if let Some(library) = of_kind.iter().find(|l| l.is_default).or(of_kind.first()) {
                return Ok(Some((*library).clone()));
            }
        }
        Ok(None)
    }

    /// The catalogue title for a set of ids, added from TMDB when it is new. Never by name.
    async fn title_for(&self, ids: &Ids, library_id: i64) -> Result<(i64, bool), String> {
        if ids.known().is_empty() {
            return Err("it has no TMDB, TVDB or IMDb id".into());
        }
        let tmdb = match find_title(&self.catalog, ids).await {
            Ok(Some(Found::Here(id))) => return Ok((id, false)),
            Ok(Some(Found::AtTmdb(tmdb))) => tmdb,
            Ok(None) => return Err("TMDB does not know its TVDB or IMDb id".into()),
            Err(e) => return Err(format!("TMDB could not be asked: {e}")),
        };
        let added = if ids.series {
            self.catalog.add_series(tmdb, library_id).await
        } else {
            self.catalog.add_movie(tmdb, library_id).await
        }
        .map_err(|e| format!("the title could not be added from TMDB: {e}"))?;
        Ok((added.id, true))
    }
}
