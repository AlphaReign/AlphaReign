//! What AlphaReign reads from Sonarr, Radarr and Shoko: their titles and ids, and for the move to AlphaReign
//! (docs/takeover.md) which title each of their files is. The files themselves are never read from there.
//! Every call is a GET: nothing in the other app changes.

use std::collections::HashMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::SourceError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppKind {
    Sonarr,
    Radarr,
    Shoko,
}

impl AppKind {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "sonarr" => Some(Self::Sonarr),
            "radarr" => Some(Self::Radarr),
            "shoko" => Some(Self::Shoko),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sonarr => "sonarr",
            Self::Radarr => "radarr",
            Self::Shoko => "shoko",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Sonarr => "Sonarr",
            Self::Radarr => "Radarr",
            Self::Shoko => "Shoko",
        }
    }
}

/// A movie or series another app keeps, with what AlphaReign has a place for.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppTitle {
    pub series: bool,
    pub name: String,
    pub year: Option<i64>,
    pub tmdb: Option<i64>,
    pub tvdb: Option<i64>,
    pub imdb: Option<String>,
    pub anidb: Option<i64>,
    /// Sonarr's "anime" type, or any title from Shoko.
    pub anime: bool,
    /// The app looks out for it: imported as requested, it becomes a request in AlphaReign.
    pub monitored: bool,
    /// For a series: the seasons the app looks out for (season 0 left out).
    pub seasons: Vec<i64>,
    /// For a series: how many seasons above 0 the app lists.
    pub season_count: usize,
    /// The folder the app keeps the title under: it chooses the AlphaReign library.
    pub root_folder: Option<String>,
    /// The name of the app's quality profile, only to show.
    pub profile: Option<String>,
    pub profile_id: Option<i64>,
    /// Ids of the app's tags.
    pub tags: Vec<i64>,
    /// Whether the source app reports at least one file on disk for this title.
    pub has_file: bool,
}

/// A file an app keeps, as the app sees it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppFile {
    pub path: String,
    pub size: Option<u64>,
    pub added_at: Option<i64>,
    /// Season and number of each episode in it. Empty for a movie.
    pub episodes: Vec<(i64, i64)>,
}

#[derive(Clone)]
pub struct AppClient {
    kind: AppKind,
    base: String,
    key: String,
    http: reqwest::Client,
}

impl AppClient {
    pub fn new(kind: AppKind, url: &str, key: &str) -> Self {
        let http = reqwest::Client::builder()
            .user_agent(concat!("AlphaReign/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(60))
            .build()
            .unwrap_or_default();
        Self { kind, base: url.trim().trim_end_matches('/').to_string(), key: key.trim().to_string(), http }
    }

    pub fn kind(&self) -> AppKind {
        self.kind
    }

    pub(crate) async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value, SourceError> {
        let header = match self.kind {
            AppKind::Sonarr | AppKind::Radarr => "X-Api-Key",
            AppKind::Shoko => "apikey",
        };
        let response = self
            .http
            .get(format!("{}{path}", self.base))
            .query(query)
            .header(header, &self.key)
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(|e| SourceError::Unreachable(e.without_url().to_string()))?;
        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err(SourceError::Refused(format!("{} refused the API key", self.kind.label())));
        }
        if !status.is_success() {
            return Err(SourceError::Refused(format!("{} answered {status} to {path}", self.kind.label())));
        }
        response.json().await.map_err(|e| SourceError::BadAnswer(e.without_url().to_string()))
    }

    /// The app's name and version, to show that the address and key work.
    pub async fn check(&self) -> Result<String, SourceError> {
        match self.kind {
            AppKind::Sonarr | AppKind::Radarr => {
                let status = self.get("/api/v3/system/status", &[]).await?;
                let name = status["appName"].as_str().unwrap_or(self.kind.label());
                Ok(format!("{name} {}", status["version"].as_str().unwrap_or("")).trim().to_string())
            }
            AppKind::Shoko => {
                let page = self.get("/api/v3/Series", &[("pageSize", "1"), ("page", "1")]).await?;
                if page.get("Total").is_none() {
                    return Err(SourceError::BadAnswer("this does not look like Shoko".into()));
                }
                Ok("Shoko".into())
            }
        }
    }

    /// Every movie or series the app keeps.
    pub async fn titles(&self) -> Result<Vec<AppTitle>, SourceError> {
        match self.kind {
            AppKind::Sonarr => self.sonarr().await,
            AppKind::Radarr => self.radarr().await,
            AppKind::Shoko => self.shoko().await,
        }
    }

    async fn profiles(&self) -> Result<HashMap<i64, String>, SourceError> {
        let list = self.get("/api/v3/qualityprofile", &[]).await?;
        Ok(list
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| Some((p["id"].as_i64()?, p["name"].as_str()?.to_string())))
            .collect())
    }

    /// Every movie or series of Sonarr or Radarr with its files.
    pub async fn titles_and_files(&self) -> Result<Vec<(AppTitle, Vec<AppFile>)>, SourceError> {
        let profiles = self.profiles().await?;
        let mut all = Vec::new();
        match self.kind {
            AppKind::Radarr => {
                let movies = self.get("/api/v3/movie", &[]).await?;
                for m in list_of(&movies)? {
                    let file = &m["movieFile"];
                    let files = match file["path"].as_str() {
                        Some(path) => vec![app_file(path, file, vec![])],
                        None => vec![],
                    };
                    all.push((radarr_title(m, &profiles), files));
                }
            }
            AppKind::Sonarr => {
                let series = self.get("/api/v3/series", &[]).await?;
                for s in list_of(&series)? {
                    let title = sonarr_title(s, &profiles);
                    let mut files = Vec::new();
                    if title.has_file {
                        let id = text(&s["id"]);
                        let found = self.get("/api/v3/episodefile", &[("seriesId", &id)]).await?;
                        let episodes = self.get("/api/v3/episode", &[("seriesId", &id)]).await?;
                        let mut of_file: HashMap<i64, Vec<(i64, i64)>> = HashMap::new();
                        for e in list_of(&episodes)? {
                            if let (Some(file), Some(season), Some(number)) =
                                (positive(&e["episodeFileId"]), e["seasonNumber"].as_i64(), e["episodeNumber"].as_i64())
                            {
                                of_file.entry(file).or_default().push((season, number));
                            }
                        }
                        for file in list_of(&found)? {
                            let mut episodes =
                                positive(&file["id"]).and_then(|id| of_file.remove(&id)).unwrap_or_default();
                            episodes.sort_unstable();
                            if let Some(path) = file["path"].as_str() {
                                files.push(app_file(path, file, episodes));
                            }
                        }
                    }
                    all.push((title, files));
                }
            }
            AppKind::Shoko => return Err(SourceError::Invalid("Shoko is not asked for its files.".into())),
        }
        Ok(all)
    }

    async fn sonarr(&self) -> Result<Vec<AppTitle>, SourceError> {
        let profiles = self.profiles().await?;
        let series = self.get("/api/v3/series", &[]).await?;
        Ok(series.as_array().into_iter().flatten().map(|s| sonarr_title(s, &profiles)).collect())
    }

    async fn radarr(&self) -> Result<Vec<AppTitle>, SourceError> {
        let profiles = self.profiles().await?;
        let movies = self.get("/api/v3/movie", &[]).await?;
        Ok(movies.as_array().into_iter().flatten().map(|m| radarr_title(m, &profiles)).collect())
    }

    /// Shoko lists its series a page at a time. It has no "monitored": every series counts as
    /// looked out for, so the way of importing alone decides.
    async fn shoko(&self) -> Result<Vec<AppTitle>, SourceError> {
        let mut titles = Vec::new();
        let mut page = 1;
        loop {
            let number = page.to_string();
            let answer = self.get("/api/v3/Series", &[("pageSize", "100"), ("page", &number)]).await?;
            let list = answer["List"].as_array().cloned().unwrap_or_default();
            if list.is_empty() {
                break;
            }
            for s in &list {
                let ids = &s["IDs"];
                let first = |list: &Value| list.as_array().and_then(|l| l.first()).and_then(positive);
                let show = first(&ids["TMDB"]["Show"]);
                let movie = first(&ids["TMDB"]["Movie"]);
                // A series with only a movie link is a movie at TMDB.
                let series = show.is_some() || movie.is_none();
                titles.push(AppTitle {
                    series,
                    name: text(&s["Name"]),
                    tmdb: if series { show } else { movie },
                    tvdb: first(&ids["TvDB"]),
                    imdb: ids["IMDB"].as_array().and_then(|l| l.first()).and_then(|v| v.as_str()).map(str::to_string),
                    anidb: positive(&ids["AniDB"]),
                    anime: true,
                    monitored: true,
                    ..Default::default()
                });
            }
            let total = answer["Total"].as_u64().unwrap_or(0) as usize;
            if titles.len() >= total || page >= 1000 {
                break;
            }
            page += 1;
        }
        Ok(titles)
    }
}

fn sonarr_title(s: &Value, profiles: &HashMap<i64, String>) -> AppTitle {
    let seasons: Vec<&Value> = s["seasons"].as_array().into_iter().flatten().collect();
    AppTitle {
        series: true,
        name: text(&s["title"]),
        year: positive(&s["year"]),
        tmdb: positive(&s["tmdbId"]),
        tvdb: positive(&s["tvdbId"]),
        imdb: s["imdbId"].as_str().filter(|v| !v.is_empty()).map(str::to_string),
        anime: s["seriesType"].as_str() == Some("anime"),
        monitored: s["monitored"].as_bool().unwrap_or(false),
        seasons: seasons
            .iter()
            .filter(|season| season["monitored"].as_bool().unwrap_or(false))
            .filter_map(|season| positive(&season["seasonNumber"]))
            .collect(),
        season_count: seasons.iter().filter(|season| positive(&season["seasonNumber"]).is_some()).count(),
        root_folder: s["rootFolderPath"].as_str().map(str::to_string),
        profile_id: s["qualityProfileId"].as_i64(),
        tags: s["tags"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect(),
        profile: s["qualityProfileId"].as_i64().and_then(|p| profiles.get(&p).cloned()),
        has_file: s["statistics"]["episodeFileCount"].as_i64().unwrap_or(0) > 0,
        ..Default::default()
    }
}

fn radarr_title(m: &Value, profiles: &HashMap<i64, String>) -> AppTitle {
    AppTitle {
        series: false,
        name: text(&m["title"]),
        year: positive(&m["year"]),
        tmdb: positive(&m["tmdbId"]),
        imdb: m["imdbId"].as_str().filter(|v| !v.is_empty()).map(str::to_string),
        monitored: m["monitored"].as_bool().unwrap_or(false),
        root_folder: m["rootFolderPath"].as_str().map(str::to_string),
        profile_id: m["qualityProfileId"].as_i64(),
        tags: m["tags"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect(),
        profile: m["qualityProfileId"].as_i64().and_then(|p| profiles.get(&p).cloned()),
        has_file: m["hasFile"].as_bool().unwrap_or(false),
        ..Default::default()
    }
}

fn app_file(path: &str, file: &Value, episodes: Vec<(i64, i64)>) -> AppFile {
    let added_at = file["dateAdded"]
        .as_str()
        .and_then(|date| chrono::DateTime::parse_from_rfc3339(date).ok())
        .map(|date| date.timestamp())
        .filter(|at| *at > 0);
    AppFile { path: path.to_string(), size: file["size"].as_u64(), added_at, episodes }
}

/// An answer that must be a list. One that is not would look like an app that keeps nothing.
pub(crate) fn list_of(answer: &Value) -> Result<&Vec<Value>, SourceError> {
    answer.as_array().ok_or_else(|| SourceError::BadAnswer("it is not a list".into()))
}

/// A JSON string or number as text.
pub(crate) fn text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

/// A number above 0. The apps send 0 for an id they do not know.
fn positive(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| value.as_str()?.parse().ok()).filter(|n| *n > 0)
}
