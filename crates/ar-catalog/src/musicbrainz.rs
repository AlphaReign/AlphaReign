//! Artists and albums from MusicBrainz, the open music catalogue. No key is needed, but
//! MusicBrainz asks for at most one request a second and a name for the app that asks.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::{CatalogError, CatalogResult};

const API_BASE: &str = "https://musicbrainz.org/ws/2";

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all(serialize = "camelCase"))]
pub struct MbArtist {
    pub id: String,
    pub name: String,
    #[serde(default, rename(deserialize = "sort-name"))]
    pub sort_name: Option<String>,
    /// A few words that tell artists of the same name apart: "UK rock band".
    #[serde(default)]
    pub disambiguation: Option<String>,
    #[serde(default)]
    pub country: Option<String>,
    #[serde(default, rename(deserialize = "type"))]
    pub kind: Option<String>,
    #[serde(default, rename(deserialize = "life-span"))]
    pub life_span: Option<MbLifeSpan>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct MbLifeSpan {
    #[serde(default)]
    pub begin: Option<String>,
    #[serde(default)]
    pub ended: Option<bool>,
}

impl MbArtist {
    /// The year the artist started.
    pub fn year(&self) -> Option<i64> {
        self.life_span.as_ref()?.begin.as_deref()?.get(..4)?.parse().ok()
    }
}

/// An album as MusicBrainz groups it: every pressing and edition of it is one release group.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all(serialize = "camelCase"))]
pub struct MbAlbum {
    pub id: String,
    pub title: String,
    #[serde(default, rename(deserialize = "first-release-date"))]
    pub first_release_date: Option<String>,
    #[serde(default, rename(deserialize = "primary-type"))]
    pub primary_type: Option<String>,
    #[serde(default, rename(deserialize = "secondary-types"))]
    pub secondary_types: Vec<String>,
}

impl MbAlbum {
    pub fn year(&self) -> Option<i64> {
        self.first_release_date.as_deref()?.get(..4)?.parse().ok()
    }

    /// Whether the album is one of the kinds in `kinds` ("album, ep, live"). Its main kind
    /// (album, EP, single) must be named, and so must every other kind it has (live recording,
    /// compilation, soundtrack and the like): "album" alone is the studio albums.
    pub fn is_of(&self, kinds: &[String]) -> bool {
        let named = |kind: &str| kinds.iter().any(|k| k.eq_ignore_ascii_case(kind));
        self.primary_type.as_deref().is_some_and(named) && self.secondary_types.iter().all(|kind| named(kind))
    }
}

#[derive(Deserialize)]
struct ArtistPage {
    #[serde(default)]
    artists: Vec<MbArtist>,
}

#[derive(Deserialize)]
struct AlbumPage {
    #[serde(default, rename = "release-groups")]
    release_groups: Vec<MbAlbum>,
    #[serde(default, rename = "release-group-count")]
    count: usize,
}

#[derive(Clone)]
pub struct MusicBrainz {
    http: reqwest::Client,
    base: String,
    /// When the last request was sent, to keep to one a second.
    last: Arc<Mutex<Option<Instant>>>,
    pace: Duration,
}

impl Default for MusicBrainz {
    fn default() -> Self {
        Self::new()
    }
}

impl MusicBrainz {
    /// Uses musicbrainz.org unless `AR_MUSICBRAINZ_BASE` names a stand-in for tests.
    pub fn new() -> Self {
        match std::env::var("AR_MUSICBRAINZ_BASE") {
            Ok(base) => Self::with_base(&base, Duration::ZERO),
            Err(_) => Self::with_base(API_BASE, Duration::from_millis(1100)),
        }
    }

    pub fn with_base(base: &str, pace: Duration) -> Self {
        let http = reqwest::Client::builder()
            // MusicBrainz wants the app's name, version and where to find its makers.
            .user_agent(concat!(
                "AlphaReign/",
                env!("CARGO_PKG_VERSION"),
                " ( https://github.com/AlphaReign/AlphaReign )"
            ))
            .timeout(Duration::from_secs(20))
            .build()
            .unwrap_or_default();
        Self { http, base: base.trim_end_matches('/').to_string(), last: Arc::default(), pace }
    }

    async fn get<T: serde::de::DeserializeOwned>(&self, path: &str, query: &[(&str, &str)]) -> CatalogResult<T> {
        {
            let mut last = self.last.lock().await;
            if let Some(at) = *last
                && at.elapsed() < self.pace
            {
                tokio::time::sleep(self.pace - at.elapsed()).await;
            }
            *last = Some(Instant::now());
        }
        let response = self
            .http
            .get(format!("{}{path}", self.base))
            .query(query)
            .query(&[("fmt", "json")])
            .send()
            .await
            .map_err(|e| CatalogError::Upstream(e.without_url().to_string()))?;
        let status = response.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Err(CatalogError::NotFound("The artist at MusicBrainz"));
        }
        if !status.is_success() {
            return Err(CatalogError::Upstream(format!("MusicBrainz answered {status}")));
        }
        response
            .json()
            .await
            .map_err(|e| CatalogError::Upstream(format!("MusicBrainz sent an answer AlphaReign cannot read: {e}")))
    }

    pub async fn search_artists(&self, query: &str) -> CatalogResult<Vec<MbArtist>> {
        let query = query.trim();
        if query.is_empty() {
            return Ok(vec![]);
        }
        let page: ArtistPage = self.get("/artist", &[("query", query), ("limit", "20")]).await?;
        Ok(page.artists)
    }

    pub async fn artist(&self, id: &str) -> CatalogResult<MbArtist> {
        self.get(&format!("/artist/{id}"), &[]).await
    }

    /// How many tracks each edition of an album has. An album has several editions: with
    /// extra tracks, without them, on two discs.
    pub async fn track_counts(&self, release_group: &str) -> CatalogResult<Vec<usize>> {
        let page: serde_json::Value =
            self.get("/release", &[("release-group", release_group), ("status", "official"), ("limit", "100")]).await?;
        Ok(page["releases"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|release| {
                release["media"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|medium| medium["track-count"].as_u64())
                    .sum::<u64>() as usize
            })
            .filter(|count| *count > 0)
            .collect())
    }

    /// The artist's albums of the kinds in `kinds` ("album, ep" is the studio albums and EPs), oldest first.
    pub async fn albums(&self, artist_id: &str, kinds: &str) -> CatalogResult<Vec<MbAlbum>> {
        let mut kinds: Vec<String> =
            kinds.split([',', ' ', ';']).map(|k| k.trim().to_lowercase()).filter(|k| !k.is_empty()).collect();
        if kinds.is_empty() {
            kinds = vec!["album".into(), "ep".into()];
        }
        // MusicBrainz is asked for the main kinds; the others are told apart in the answer.
        let main: Vec<&str> = ["album", "ep", "single", "broadcast", "other"]
            .into_iter()
            .filter(|k| kinds.iter().any(|c| c == k))
            .collect();
        let main = if main.is_empty() { "album".to_string() } else { main.join("|") };
        let mut all: Vec<MbAlbum> = Vec::new();
        loop {
            let offset = all.len().to_string();
            let page: AlbumPage = self
                .get(
                    "/release-group",
                    &[
                        ("artist", artist_id),
                        ("type", main.as_str()),
                        // As the MusicBrainz website lists them: no album that exists only as a bootleg or a promo.
                        ("release-group-status", "website-default"),
                        ("limit", "100"),
                        ("offset", &offset),
                    ],
                )
                .await?;
            let got = page.release_groups.len();
            all.extend(page.release_groups);
            if got == 0 || all.len() >= page.count || all.len() >= 1000 {
                break;
            }
        }
        let mut albums: Vec<MbAlbum> = all.into_iter().filter(|album| album.is_of(&kinds)).collect();
        albums.sort_by(|a, b| a.first_release_date.cmp(&b.first_release_date).then(a.title.cmp(&b.title)));
        Ok(albums)
    }
}
