//! Client for The Movie Database (TMDB), the source for movie metadata.
//!
//! AlphaReign calls TMDB with the user's own key. Images are fetched once and kept
//! in the cache folder, so browsers only ever talk to AlphaReign.

use std::path::PathBuf;
use std::time::Duration;

use ar_db::Settings;
use serde::{Deserialize, Serialize};

use crate::{CatalogError, CatalogResult};

const API_BASE: &str = "https://api.themoviedb.org/3";
const IMAGE_BASE: &str = "https://image.tmdb.org/t/p";
/// Image widths TMDB serves. Anything else is refused.
const IMAGE_SIZES: &[&str] = &["w92", "w154", "w185", "w342", "w500", "w780", "w1280", "original"];

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all(serialize = "camelCase"))]
pub struct TmdbMovie {
    pub id: i64,
    pub title: String,
    #[serde(default)]
    pub original_title: Option<String>,
    /// The language the movie was made in, as a code such as `en`.
    #[serde(default)]
    pub original_language: Option<String>,
    #[serde(default)]
    pub overview: Option<String>,
    #[serde(default)]
    pub release_date: Option<String>,
    #[serde(default)]
    pub poster_path: Option<String>,
    #[serde(default)]
    pub backdrop_path: Option<String>,
    #[serde(default)]
    pub runtime: Option<i64>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub imdb_id: Option<String>,
    #[serde(default)]
    pub vote_average: Option<f64>,
}

impl TmdbMovie {
    /// The release year, from a date such as `1999-03-31`.
    pub fn year(&self) -> Option<i64> {
        self.release_date.as_deref().and_then(|d| d.get(..4)).and_then(|y| y.parse().ok())
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all(serialize = "camelCase"))]
pub struct TmdbShow {
    pub id: i64,
    pub name: String,
    #[serde(default)]
    pub original_name: Option<String>,
    /// The language the series was made in, as a code such as `ja`.
    #[serde(default)]
    pub original_language: Option<String>,
    #[serde(default)]
    pub overview: Option<String>,
    #[serde(default)]
    pub first_air_date: Option<String>,
    #[serde(default)]
    pub poster_path: Option<String>,
    #[serde(default)]
    pub backdrop_path: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub vote_average: Option<f64>,
    #[serde(default)]
    pub episode_run_time: Vec<i64>,
    /// Only present on a full fetch.
    #[serde(default)]
    pub seasons: Vec<TmdbSeasonSummary>,
    #[serde(default)]
    pub external_ids: Option<TmdbExternalIds>,
    /// Only present on a full fetch.
    #[serde(default)]
    pub alternative_titles: Option<TmdbAlternativeTitles>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct TmdbAlternativeTitles {
    #[serde(default)]
    pub results: Vec<TmdbAlternativeTitle>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct TmdbAlternativeTitle {
    pub title: String,
}

impl TmdbShow {
    /// The other names of the show, in Latin letters (including accented/macron Latin): release names are written in those.
    pub fn aliases(&self) -> Vec<String> {
        let is_latin_name = |name: &str| {
            let has_latin = name.chars().any(|c| matches!(c, 'A'..='Z' | 'a'..='z' | '\u{00C0}'..='\u{024F}'));
            let all_latin_or_common = name.chars().all(|c| {
                c.is_ascii()
                    || ('\u{00A0}'..='\u{024F}').contains(&c)
                    || ('\u{1E00}'..='\u{1EFF}').contains(&c)
                    || ('\u{2000}'..='\u{206F}').contains(&c)
            });
            has_latin && all_latin_or_common
        };
        let mut names: Vec<String> = self
            .alternative_titles
            .iter()
            .flat_map(|list| list.results.iter().map(|entry| entry.title.trim().to_string()))
            .chain(self.original_name.iter().map(|name| name.trim().to_string()))
            .filter(|name| name.chars().count() >= 2 && is_latin_name(name) && *name != self.name)
            .collect();
        names.sort();
        names.dedup();
        names.truncate(30);
        names
    }
}

impl TmdbShow {
    pub fn year(&self) -> Option<i64> {
        self.first_air_date.as_deref().and_then(|d| d.get(..4)).and_then(|y| y.parse().ok())
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct TmdbSeasonSummary {
    pub season_number: i64,
    #[serde(default)]
    pub episode_count: i64,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct TmdbExternalIds {
    #[serde(default)]
    pub imdb_id: Option<String>,
    #[serde(default)]
    pub tvdb_id: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TmdbEpisode {
    pub season_number: i64,
    pub episode_number: i64,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub air_date: Option<String>,
    #[serde(default)]
    pub runtime: Option<i64>,
}

#[derive(Deserialize)]
struct SeasonDetail {
    #[serde(default)]
    episodes: Vec<TmdbEpisode>,
}

#[derive(Deserialize)]
struct ShowPage {
    results: Vec<TmdbShow>,
}

#[derive(Deserialize)]
struct SearchPage {
    results: Vec<TmdbMovie>,
}

/// One page of a list, as TMDB sends it.
#[derive(Debug, Clone, Default)]
pub struct ListPage {
    pub results: Vec<serde_json::Value>,
    /// How many pages there are; TMDB gives none past 500.
    pub pages: u32,
    /// How many titles there are in all of them.
    pub total: u32,
}

/// What Discover asks TMDB to filter: a list, and what its titles must be like.
#[derive(Debug, Clone, Default)]
pub struct Browse {
    pub series: bool,
    pub anime: bool,
    /// `popular`, `upcoming`, `on_the_air`, or `trending` for anime, which TMDB has no list of.
    pub list: String,
    pub genres: Vec<i64>,
    pub years: (Option<i64>, Option<i64>),
    /// At least so much; it counts from [`FEW_VOTES`] votes on.
    pub rating: Option<f64>,
    /// `popular`, `rated` or `newest`. None: the list's own order.
    pub sort: Option<String>,
}

/// With fewer votes a rating says little.
pub const FEW_VOTES: u64 = 10;

/// Answers of TMDB for lists, searches and genres, kept for a while.
type Kept =
    std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, (std::time::Instant, serde_json::Value)>>>;
const KEEP_FOR: Duration = Duration::from_secs(3600);
/// About 25 KB each.
const KEEP_AT_MOST: usize = 400;

#[derive(Clone)]
pub struct Tmdb {
    settings: Settings,
    http: reqwest::Client,
    api_base: String,
    image_base: String,
    image_cache: PathBuf,
    kept: Kept,
}

impl Tmdb {
    /// Uses TMDB's own addresses unless `AR_TMDB_API_BASE` / `AR_TMDB_IMAGE_BASE`
    /// name others, which is how tests and development point AlphaReign at a stand-in.
    pub fn new(settings: Settings, image_cache: PathBuf) -> Self {
        let api = std::env::var("AR_TMDB_API_BASE").unwrap_or_else(|_| API_BASE.to_string());
        let image = std::env::var("AR_TMDB_IMAGE_BASE").unwrap_or_else(|_| IMAGE_BASE.to_string());
        Self::with_bases(settings, image_cache, &api, &image)
    }

    pub fn with_bases(settings: Settings, image_cache: PathBuf, api_base: &str, image_base: &str) -> Self {
        let http = reqwest::Client::builder()
            .user_agent(concat!("AlphaReign/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(20))
            .build()
            .unwrap_or_default();
        Self {
            settings,
            http,
            api_base: api_base.trim_end_matches('/').to_string(),
            image_base: image_base.trim_end_matches('/').to_string(),
            image_cache,
            kept: Kept::default(),
        }
    }

    pub fn is_configured(&self) -> bool {
        !self.settings.get_text("metadata.tmdb_api_key").trim().is_empty()
    }

    /// Ask TMDB whether it takes a key: the one given, or the saved one when none is given.
    pub async fn test(&self, key: Option<&str>) -> CatalogResult<()> {
        let saved = self.settings.get_text("metadata.tmdb_api_key");
        let key = key.map(str::trim).filter(|key| !key.is_empty()).unwrap_or(saved.trim());
        self.get_with::<serde_json::Value>(key, "/configuration", &[]).await.map(|_| ())
    }

    async fn get<T: serde::de::DeserializeOwned>(&self, path: &str, query: &[(&str, &str)]) -> CatalogResult<T> {
        let key = self.settings.get_text("metadata.tmdb_api_key").trim().to_string();
        self.get_with(&key, path, query).await
    }

    async fn get_with<T: serde::de::DeserializeOwned>(
        &self,
        key: &str,
        path: &str,
        query: &[(&str, &str)],
    ) -> CatalogResult<T> {
        if key.is_empty() {
            return Err(CatalogError::NotConfigured("add a TMDB API key in Settings".into()));
        }
        let language = self.settings.get_text("metadata.language");
        let mut request =
            self.http.get(format!("{}{path}", self.api_base)).query(query).query(&[("language", &language)]);
        // A v4 read access token is a long JWT; a v3 key is 32 hex characters.
        request = if key.len() > 64 { request.bearer_auth(key) } else { request.query(&[("api_key", key)]) };

        let response = request.send().await.map_err(|e| CatalogError::Upstream(e.without_url().to_string()))?;
        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED {
            return Err(CatalogError::NotConfigured("TMDB refused the API key".into()));
        }
        if status == reqwest::StatusCode::NOT_FOUND {
            return Err(CatalogError::NotFound("The title at TMDB"));
        }
        if !status.is_success() {
            return Err(CatalogError::Upstream(format!("TMDB answered {status}")));
        }
        response
            .json()
            .await
            .map_err(|e| CatalogError::Upstream(format!("TMDB sent an answer AlphaReign cannot read: {e}")))
    }

    /// The same, from what was asked within the last hour when it is there. For what many presses ask again.
    async fn get_kept(&self, path: &str, query: &[(&str, &str)]) -> CatalogResult<serde_json::Value> {
        let setting = |name| self.settings.get_text(name);
        let name = format!("{path} {query:?} {} {}", setting("metadata.language"), setting("metadata.tmdb_api_key"));
        let kept = || self.kept.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((at, answer)) = kept().get(&name)
            && at.elapsed() < KEEP_FOR
        {
            return Ok(answer.clone());
        }
        let mut answer: serde_json::Value = self.get(path, query).await?;
        slim(&mut answer);
        let mut kept = kept();
        if kept.len() >= KEEP_AT_MOST {
            kept.retain(|_, (at, _)| at.elapsed() < KEEP_FOR);
        }
        if kept.len() >= KEEP_AT_MOST
            && let Some(oldest) = kept.iter().min_by_key(|(_, (at, _))| *at).map(|(name, _)| name.clone())
        {
            kept.remove(&oldest);
        }
        kept.insert(name, (std::time::Instant::now(), answer.clone()));
        Ok(answer)
    }

    pub async fn search_movies(&self, query: &str) -> CatalogResult<Vec<TmdbMovie>> {
        let query = query.trim();
        if query.is_empty() {
            return Ok(vec![]);
        }
        let page: SearchPage = self.get("/search/movie", &[("query", query), ("include_adult", "false")]).await?;
        Ok(page.results)
    }

    /// A list of movies to browse: `trending` (this week), `popular` or `upcoming`.
    pub async fn movie_list(&self, list: &str) -> CatalogResult<Vec<TmdbMovie>> {
        let path = match list {
            "popular" => "/movie/popular",
            "upcoming" => "/movie/upcoming",
            _ => "/trending/movie/week",
        };
        let page: SearchPage = self.get(path, &[]).await?;
        Ok(page.results)
    }

    /// A list of series to browse: `trending` (this week), `popular` or `upcoming` (on the air now).
    /// With `anime` the list holds Japanese animation only.
    pub async fn show_list(&self, list: &str, anime: bool) -> CatalogResult<Vec<TmdbShow>> {
        let page: ShowPage = if anime {
            // TMDB has no anime lists; animation made in Japan, ordered the way the list asks, is the same thing.
            let sort = if list == "popular" { "vote_count.desc" } else { "popularity.desc" };
            let since = if list == "popular" {
                "1960-01-01".to_string()
            } else {
                days_ago(if list == "upcoming" { 14 } else { 120 })
            };
            let field = if list == "upcoming" { "air_date.gte" } else { "first_air_date.gte" };
            self.get(
                "/discover/tv",
                &[
                    ("with_genres", "16"),
                    ("with_original_language", "ja"),
                    ("sort_by", sort),
                    (field, &since),
                    ("include_adult", "false"),
                ],
            )
            .await?
        } else {
            let path = match list {
                "popular" => "/tv/popular",
                "upcoming" => "/tv/on_the_air",
                _ => "/trending/tv/week",
            };
            self.get(path, &[]).await?
        };
        Ok(page.results)
    }

    /// One page of a list to browse, as TMDB sends it, and how many pages there are.
    ///
    /// With no genre it is one of the lists `trending`, `popular` or `upcoming`. With a genre
    /// it is every title of that genre, ordered by `sort`: `popular`, `rated` or `newest`.
    pub async fn browse(
        &self,
        series: bool,
        anime: bool,
        list: &str,
        genre: Option<i64>,
        sort: &str,
        page: u32,
    ) -> CatalogResult<(Vec<serde_json::Value>, u32)> {
        let page_text = page.clamp(1, 500).to_string();
        let mut query: Vec<(&str, String)> = vec![("page", page_text)];
        let kind = if series { "tv" } else { "movie" };
        let path = if genre.is_none() && !anime {
            match (list, series) {
                ("popular", _) => format!("/{kind}/popular"),
                ("upcoming", false) => "/movie/upcoming".to_string(),
                ("upcoming", true) => "/tv/on_the_air".to_string(),
                _ => format!("/trending/{kind}/week"),
            }
        } else {
            let date = if series { "first_air_date" } else { "primary_release_date" };
            let mut genres = Vec::new();
            if anime {
                // TMDB has no anime lists; animation made in Japan is the same thing.
                genres.push("16".to_string());
                query.push(("with_original_language", "ja".into()));
            }
            genres.extend(genre.map(|id| id.to_string()));
            query.push(("with_genres", genres.join(",")));
            query.push(("include_adult", "false".into()));
            if genre.is_some() {
                match sort {
                    "rated" => {
                        query.push(("sort_by", "vote_average.desc".into()));
                        query.push(("vote_count.gte", "200".into()));
                    }
                    "newest" => {
                        query.push(("sort_by", format!("{date}.desc")));
                        query.push((
                            if series { "first_air_date.lte" } else { "primary_release_date.lte" },
                            days_ago(0),
                        ));
                        query.push(("vote_count.gte", "5".into()));
                    }
                    _ => query.push(("sort_by", "popularity.desc".into())),
                }
            } else {
                // The three lists, for anime.
                let (sort, since) = match list {
                    "popular" => ("vote_count.desc", "1960-01-01".to_string()),
                    "upcoming" => ("popularity.desc", days_ago(14)),
                    _ => ("popularity.desc", days_ago(120)),
                };
                query.push(("sort_by", sort.into()));
                query.push((if list == "upcoming" { "air_date.gte" } else { "first_air_date.gte" }, since));
            }
            format!("/discover/{kind}")
        };
        let query: Vec<(&str, &str)> = query.iter().map(|(key, value)| (*key, value.as_str())).collect();
        Ok(page_of(self.get_kept(&path, &query).await?))
    }

    /// One page of what is talked about this week. TMDB filters nothing here.
    pub async fn trending(&self, series: bool, page: u32) -> CatalogResult<ListPage> {
        let path = if series { "/trending/tv/week" } else { "/trending/movie/week" };
        self.get_kept(path, &[("page", &page.clamp(1, 500).to_string())]).await.map(list_page)
    }

    /// One page of a list that TMDB filters itself. Every list but `trending` is made of its search by properties, so
    /// that a filter narrows the very same list.
    pub async fn filtered(&self, ask: &Browse, page: u32) -> CatalogResult<ListPage> {
        let date = if ask.series { "first_air_date" } else { "primary_release_date" };
        let year = |y: Option<i64>, day: &str| y.map(|y| format!("{y:04}-{day}"));
        let (mut from, mut to) = (year(ask.years.0, "01-01"), year(ask.years.1, "12-31"));
        let mut votes = if ask.rating.is_some() { FEW_VOTES } else { 0 };
        let mut query: Vec<(String, String)> = Vec::new();
        let mut set = |name: &str, value: String| query.push((name.to_string(), value));
        let mut since = |day: String| from = Some(from.take().map_or(day.clone(), |f| f.max(day)));
        let mut own = "popularity.desc";
        match ask.list.as_str() {
            "upcoming" => since(days_ago(-1)),
            "on_the_air" => {
                set("air_date.gte", days_ago(7));
                set("air_date.lte", days_ago(-7));
            }
            "trending" => since(days_ago(120)),
            _ if ask.anime => own = "vote_count.desc",
            _ => {}
        }
        let coming = ask.list == "upcoming";
        let sort = match ask.sort.as_deref() {
            None => own.to_string(),
            Some("rated") => {
                votes = if coming { votes } else { 200 };
                "vote_average.desc".into()
            }
            Some("newest") if coming => format!("{date}.asc"),
            Some("newest") => {
                votes = votes.max(5);
                let today = days_ago(0);
                to = Some(to.map_or(today.clone(), |t| t.min(today)));
                format!("{date}.desc")
            }
            Some(_) => "popularity.desc".into(),
        };
        set("sort_by", sort);
        if let Some(day) = from {
            set(&format!("{date}.gte"), day);
        }
        if let Some(day) = to {
            set(&format!("{date}.lte"), day);
        }
        if votes > 0 {
            set("vote_count.gte", votes.to_string());
        }
        if let Some(rating) = ask.rating {
            set("vote_average.gte", rating.to_string());
        }
        // Animation made in Japan is anime here; TMDB has no lists of it.
        let genres = ask.anime.then_some(16).into_iter().chain(ask.genres.iter().copied());
        let genres = genres.map(|g| g.to_string()).collect::<Vec<_>>().join(",");
        if !genres.is_empty() {
            set("with_genres", genres);
        }
        if ask.anime {
            set("with_original_language", "ja".into());
        }
        set("include_adult", "false".into());
        set("page", page.clamp(1, 500).to_string());
        let query: Vec<(&str, &str)> = query.iter().map(|(name, value)| (name.as_str(), value.as_str())).collect();
        self.get_kept(if ask.series { "/discover/tv" } else { "/discover/movie" }, &query).await.map(list_page)
    }

    /// One page of what has these words in its name, the best match first. Of all filters TMDB takes only one year here.
    pub async fn by_words(&self, series: bool, words: &str, year: Option<i64>, page: u32) -> CatalogResult<ListPage> {
        let page = page.clamp(1, 500).to_string();
        let year = year.map(|y| y.to_string());
        let mut query = vec![("query", words.trim()), ("include_adult", "false"), ("page", page.as_str())];
        if let Some(year) = &year {
            query.push((if series { "first_air_date_year" } else { "primary_release_year" }, year));
        }
        self.get_kept(if series { "/search/tv" } else { "/search/movie" }, &query).await.map(list_page)
    }

    /// One page of a search by name, as TMDB sends it, and how many pages there are.
    pub async fn search_page(
        &self,
        series: bool,
        query: &str,
        page: u32,
    ) -> CatalogResult<(Vec<serde_json::Value>, u32)> {
        let query = query.trim();
        if query.is_empty() {
            return Ok((vec![], 0));
        }
        let page = page.clamp(1, 500).to_string();
        let path = if series { "/search/tv" } else { "/search/movie" };
        let query = [("query", query), ("include_adult", "false"), ("page", page.as_str())];
        Ok(page_of(self.get_kept(path, &query).await?))
    }

    /// The genres TMDB sorts movies or series into, as (number, name).
    pub async fn genres(&self, series: bool) -> CatalogResult<Vec<(i64, String)>> {
        let answer = self.get_kept(if series { "/genre/tv/list" } else { "/genre/movie/list" }, &[]).await?;
        Ok(answer["genres"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|g| Some((g["id"].as_i64()?, g["name"].as_str()?.to_string())))
            .collect())
    }

    pub async fn movie(&self, id: i64) -> CatalogResult<TmdbMovie> {
        self.get(&format!("/movie/{id}"), &[]).await
    }

    /// Everything a title page shows about a movie or a series, as TMDB sends it: the title
    /// with its credits, videos, recommendations and where it can be streamed.
    pub async fn details(&self, series: bool, id: i64) -> CatalogResult<serde_json::Value> {
        let path = format!("/{}/{id}", if series { "tv" } else { "movie" });
        self.get(&path, &[("append_to_response", "credits,videos,recommendations,watch/providers,external_ids")]).await
    }

    /// A movie or a series with its people and its age ratings in every country.
    pub async fn ratings_and_people(&self, series: bool, id: i64) -> CatalogResult<serde_json::Value> {
        let (path, more) = if series { ("tv", "credits,content_ratings") } else { ("movie", "credits,release_dates") };
        self.get(&format!("/{path}/{id}"), &[("append_to_response", more)]).await
    }

    /// What TMDB recommends to people who liked a movie or a series, as it sends it.
    pub async fn recommendations(&self, series: bool, id: i64) -> CatalogResult<Vec<serde_json::Value>> {
        let path = format!("/{}/{id}/recommendations", if series { "tv" } else { "movie" });
        Ok(page_of(self.get_kept(&path, &[]).await?).0)
    }

    /// A collection of movies that belong together, such as a trilogy, with its movies.
    pub async fn collection(&self, id: i64) -> CatalogResult<serde_json::Value> {
        self.get(&format!("/collection/{id}"), &[]).await
    }

    /// A person with everything they played in or worked on.
    pub async fn person(&self, id: i64) -> CatalogResult<serde_json::Value> {
        self.get(&format!("/person/{id}"), &[("append_to_response", "combined_credits")]).await
    }

    /// The TMDB ids of the movies and series that another site's id belongs to. `source` is
    /// `tvdb` or `imdb`. Used when another app knows a title by that id only.
    pub async fn find(&self, source: &str, id: &str) -> CatalogResult<(Vec<i64>, Vec<i64>)> {
        let external_source = match source {
            "tvdb" => "tvdb_id",
            "imdb" => "imdb_id",
            other => return Err(CatalogError::Invalid(format!("TMDB cannot look up {other} ids."))),
        };
        let id = id.trim();
        if id.is_empty() {
            return Ok((vec![], vec![]));
        }
        let found: serde_json::Value =
            self.get(&format!("/find/{id}"), &[("external_source", external_source)]).await?;
        let ids = |list: &str| -> Vec<i64> {
            found[list].as_array().into_iter().flatten().filter_map(|r| r["id"].as_i64()).collect()
        };
        Ok((ids("movie_results"), ids("tv_results")))
    }

    pub async fn search_shows(&self, query: &str) -> CatalogResult<Vec<TmdbShow>> {
        let query = query.trim();
        if query.is_empty() {
            return Ok(vec![]);
        }
        let page: ShowPage = self.get("/search/tv", &[("query", query), ("include_adult", "false")]).await?;
        Ok(page.results)
    }

    /// The season and number each episode has in an ordering of the series by seasons, when
    /// TMDB has one that splits the series into more seasons than its own listing does. Each
    /// entry is (season, episode) in TMDB's listing and (season, episode) in the other ordering.
    ///
    /// Many anime are one long season at TMDB while releases count them in seasons. TMDB keeps
    /// such orderings as "episode groups"; only one whose groups are named "Season 1",
    /// "Season 2" and so on is taken, since that is the numbering releases use.
    pub async fn alternate_numbers(
        &self,
        show_id: i64,
        seasons: usize,
    ) -> CatalogResult<Vec<((i64, i64), (i64, i64))>> {
        let list: serde_json::Value = self.get(&format!("/tv/{show_id}/episode_groups"), &[]).await?;
        let mut candidates: Vec<&serde_json::Value> = list["results"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|set| set["group_count"].as_i64().unwrap_or(0) > seasons as i64)
            .collect();
        // The fullest ordering first.
        candidates.sort_by_key(|set| std::cmp::Reverse(set["episode_count"].as_i64().unwrap_or(0)));
        let season_of = |group: &serde_json::Value| -> Option<i64> {
            group["name"].as_str()?.trim().to_lowercase().strip_prefix("season ")?.trim().parse().ok()
        };
        for set in candidates.into_iter().take(4) {
            let Some(id) = set["id"].as_str() else { continue };
            let detail: serde_json::Value = self.get(&format!("/tv/episode_group/{id}"), &[]).await?;
            let groups: Vec<&serde_json::Value> = detail["groups"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|group| !group["name"].as_str().is_some_and(|name| name.to_lowercase().contains("special")))
                .collect();
            if groups.len() <= seasons || !groups.iter().all(|group| season_of(group).is_some()) {
                continue;
            }
            let mut numbers = Vec::new();
            for group in groups {
                let Some(season) = season_of(group) else { continue };
                let mut episodes: Vec<&serde_json::Value> =
                    group["episodes"].as_array().into_iter().flatten().collect();
                episodes.sort_by_key(|episode| episode["order"].as_i64().unwrap_or(0));
                for (place, episode) in episodes.iter().enumerate() {
                    if let (Some(s), Some(e)) = (episode["season_number"].as_i64(), episode["episode_number"].as_i64())
                    {
                        numbers.push(((s, e), (season, place as i64 + 1)));
                    }
                }
            }
            return Ok(numbers);
        }
        Ok(Vec::new())
    }

    /// A series with its ids and every episode of every season.
    pub async fn show(&self, id: i64) -> CatalogResult<(TmdbShow, Vec<TmdbEpisode>)> {
        let show: TmdbShow =
            self.get(&format!("/tv/{id}"), &[("append_to_response", "external_ids,alternative_titles")]).await?;
        let mut episodes = Vec::new();
        // TMDB returns up to 20 extra parts per call, so seasons are fetched in groups.
        let numbers: Vec<i64> = show.seasons.iter().map(|s| s.season_number).collect();
        for group in numbers.chunks(20) {
            let append = group.iter().map(|n| format!("season/{n}")).collect::<Vec<_>>().join(",");
            let answer: serde_json::Value = self.get(&format!("/tv/{id}"), &[("append_to_response", &append)]).await?;
            for number in group {
                if let Some(season) = answer.get(format!("season/{number}")) {
                    let detail: SeasonDetail = serde_json::from_value(season.clone()).map_err(|e| {
                        CatalogError::Upstream(format!("TMDB sent a season AlphaReign cannot read: {e}"))
                    })?;
                    episodes.extend(detail.episodes);
                }
            }
        }
        Ok((show, episodes))
    }

    /// A poster or backdrop, from the cache or fetched and then cached.
    /// `file` is the name TMDB gives, such as `abc123.jpg`.
    pub async fn image(&self, size: &str, file: &str) -> CatalogResult<(Vec<u8>, &'static str)> {
        if !IMAGE_SIZES.contains(&size) {
            return Err(CatalogError::Invalid("That image size is not offered.".into()));
        }
        let (stem, extension) = file.rsplit_once('.').unwrap_or((file, ""));
        let content_type = match extension {
            "jpg" | "jpeg" => "image/jpeg",
            "png" => "image/png",
            "webp" => "image/webp",
            "svg" => "image/svg+xml",
            _ => return Err(CatalogError::Invalid("That is not an image name.".into())),
        };
        // Only plain names reach the file system or the upstream URL.
        if stem.is_empty() || !stem.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
            return Err(CatalogError::Invalid("That is not an image name.".into()));
        }

        let cached = self.image_cache.join(size).join(file);
        if let Ok(bytes) = tokio::fs::read(&cached).await {
            return Ok((bytes, content_type));
        }
        let response = self
            .http
            .get(format!("{}/{size}/{file}", self.image_base))
            .send()
            .await
            .map_err(|e| CatalogError::Upstream(e.without_url().to_string()))?;
        if !response.status().is_success() {
            return Err(CatalogError::NotFound("The image"));
        }
        let bytes = response.bytes().await.map_err(|e| CatalogError::Upstream(e.to_string()))?.to_vec();
        if bytes.len() > 20 * 1024 * 1024 {
            return Err(CatalogError::Upstream("the image is too large".into()));
        }
        if let Some(parent) = cached.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        // Write to a unique temporary name first so concurrent cache misses never race on `.part`.
        static IMG_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let seq = IMG_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let partial = cached.with_file_name(format!(".{file}.{seq}.part"));
        tokio::fs::write(&partial, &bytes).await?;
        if let Err(err) = tokio::fs::rename(&partial, &cached).await {
            let _ = tokio::fs::remove_file(&partial).await;
            return Err(err.into());
        }
        Ok((bytes, content_type))
    }
}

/// The date so many days ago, as `YYYY-MM-DD` in UTC.
/// Of the titles in a list only what is used, as many lists are kept.
fn slim(answer: &mut serde_json::Value) {
    const USED: [&str; 14] = [
        "id",
        "title",
        "name",
        "release_date",
        "first_air_date",
        "overview",
        "poster_path",
        "vote_average",
        "vote_count",
        "popularity",
        "genre_ids",
        "genres",
        "original_language",
        "media_type",
    ];
    for entry in answer["results"].as_array_mut().into_iter().flatten().filter_map(|e| e.as_object_mut()) {
        entry.retain(|name, _| USED.contains(&name.as_str()));
    }
}

fn list_page(answer: serde_json::Value) -> ListPage {
    let total = answer["total_results"].as_u64().unwrap_or(0).min(10_000) as u32;
    let (results, pages) = page_of(answer);
    ListPage { results, pages, total }
}

/// The results of a page and the number of pages, from a list answer of TMDB.
fn page_of(mut answer: serde_json::Value) -> (Vec<serde_json::Value>, u32) {
    let pages = answer["total_pages"].as_u64().unwrap_or(1).min(500) as u32;
    let results = match answer["results"].take() {
        serde_json::Value::Array(results) => results,
        _ => vec![],
    };
    (results, pages)
}

fn days_ago(days: i64) -> String {
    crate::date_at(ar_db::now() - days * 86_400)
}
