//! Everything a media server has in a library, as one person sees it: for the import (docs/takeover.md), and to
//! tell an item that was marked as not played from one that is gone. Only reads.

use std::collections::HashMap;

use serde_json::Value;

use crate::MediaServerError;
use crate::client::{Client, Kind, encode_segment, jellyfin_episodes, text};

/// A film or an episode on a media server.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ServerItem {
    /// Of the film, or of the series an episode is of.
    pub name: String,
    pub year: Option<i64>,
    pub tmdb: Option<String>,
    pub tvdb: Option<String>,
    pub imdb: Option<String>,
    /// Season and number. `None` for a film.
    pub episode: Option<(i64, i64)>,
    pub added_at: Option<i64>,
    /// Seconds.
    pub duration: Option<f64>,
    /// Where the server sees its files, each with its size when it says one.
    pub files: Vec<(String, Option<u64>)>,
    pub played: bool,
    pub plays: i64,
    /// The last time it was played. Not every mark has one.
    pub played_at: Option<i64>,
    /// Seconds from the start, where the person stopped.
    pub resume: Option<f64>,
}

/// How many are asked for at once.
const PAGE: usize = 1000;

impl Client {
    /// The films of a library, or its episodes, with what the person did with them. `user_id` is asked for by
    /// Jellyfin only; without one nothing is said about anybody.
    pub async fn items(
        &self,
        library_key: &str,
        series: bool,
        user_id: Option<&str>,
    ) -> Result<Vec<ServerItem>, MediaServerError> {
        match self.kind() {
            Kind::Plex => self.plex_items(library_key, series).await,
            Kind::Jellyfin => self.jellyfin_items(library_key, series, user_id).await,
        }
    }

    async fn plex_items(&self, library_key: &str, series: bool) -> Result<Vec<ServerItem>, MediaServerError> {
        let path = format!("/library/sections/{}/all", encode_segment(library_key));
        let mut shows: HashMap<String, ServerItem> = HashMap::new();
        if series {
            for show in self.plex_pages(&path, "2").await? {
                shows.insert(text(&show["ratingKey"]), plex_title(&show));
            }
        }
        let list = self.plex_pages(&path, if series { "4" } else { "1" }).await?;
        Ok(list
            .iter()
            .filter_map(|m| {
                let (title, episode) = if series {
                    let show = shows.get(&text(&m["grandparentRatingKey"]))?;
                    (show.clone(), Some((m["parentIndex"].as_i64()?, m["index"].as_i64()?)))
                } else {
                    (plex_title(m), None)
                };
                let plays = m["viewCount"].as_i64().unwrap_or(0);
                Some(ServerItem {
                    episode,
                    added_at: m["addedAt"].as_i64(),
                    duration: m["duration"].as_f64().map(|ms| ms / 1000.0),
                    files: m["Media"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .flat_map(|media| media["Part"].as_array().into_iter().flatten())
                        .filter_map(|part| Some((part["file"].as_str()?.to_string(), part["size"].as_u64())))
                        .collect(),
                    played: plays > 0,
                    plays,
                    played_at: m["lastViewedAt"].as_i64(),
                    resume: m["viewOffset"].as_f64().map(|ms| ms / 1000.0).filter(|s| *s >= 1.0),
                    ..title
                })
            })
            .collect())
    }

    async fn plex_pages(&self, path: &str, kind: &str) -> Result<Vec<Value>, MediaServerError> {
        let mut all = Vec::new();
        loop {
            let (start, size) = (all.len().to_string(), PAGE.to_string());
            let query = [
                ("type", kind),
                ("includeGuids", "1"),
                ("X-Plex-Container-Start", start.as_str()),
                ("X-Plex-Container-Size", size.as_str()),
            ];
            let answer = self.get(path, &query).await?;
            let container = answer
                .get("MediaContainer")
                .ok_or_else(|| MediaServerError::BadAnswer("the library was not in the answer".into()))?;
            let page = container["Metadata"].as_array().cloned().unwrap_or_default();
            let got = page.len();
            all.extend(page);
            // Exactly a page: there may be more. One that knows no pages gives everything at once.
            if got != PAGE || container["totalSize"].as_u64().is_some_and(|total| all.len() as u64 >= total) {
                return Ok(all);
            }
        }
    }

    async fn jellyfin_items(
        &self,
        library_key: &str,
        series: bool,
        user_id: Option<&str>,
    ) -> Result<Vec<ServerItem>, MediaServerError> {
        let path = match user_id {
            Some(user) => format!("/Users/{}/Items", encode_segment(user)),
            None => "/Items".to_string(),
        };
        let mut shows: HashMap<String, ServerItem> = HashMap::new();
        if series {
            for show in self.jellyfin_pages(&path, library_key, "Series").await? {
                shows.insert(text(&show["Id"]), jellyfin_title(&show));
            }
        }
        let list = self.jellyfin_pages(&path, library_key, if series { "Episode" } else { "Movie" }).await?;
        Ok(list
            .iter()
            .flat_map(|m| {
                if !series {
                    return vec![(m, jellyfin_title(m), None, true)];
                }
                let Some(show) = shows.get(&text(&m["SeriesId"])) else { return Vec::new() };
                let episodes = jellyfin_episodes(m).into_iter().enumerate();
                episodes.map(|(n, episode)| (m, show.clone(), Some(episode), n == 0)).collect()
            })
            .map(|(m, title, episode, first)| {
                let seconds = |ticks: &Value| ticks.as_f64().map(|t| t / 10_000_000.0);
                let user = &m["UserData"];
                ServerItem {
                    episode,
                    added_at: date(&m["DateCreated"]),
                    duration: seconds(&m["RunTimeTicks"]),
                    files: m["Path"].as_str().map(|path| (path.to_string(), None)).into_iter().collect(),
                    played: user["Played"].as_bool().unwrap_or(false),
                    plays: user["PlayCount"].as_i64().unwrap_or(0),
                    played_at: date(&user["LastPlayedDate"]),
                    // One file, one point: it goes with its first episode.
                    resume: seconds(&user["PlaybackPositionTicks"]).filter(|s| first && *s >= 1.0),
                    ..title
                }
            })
            .collect())
    }

    async fn jellyfin_pages(&self, path: &str, library_key: &str, kind: &str) -> Result<Vec<Value>, MediaServerError> {
        let mut all = Vec::new();
        loop {
            let (start, size) = (all.len().to_string(), PAGE.to_string());
            let query = [
                ("ParentId", library_key),
                ("Recursive", "true"),
                ("IncludeItemTypes", kind),
                ("Fields", "ProviderIds,Path,DateCreated"),
                ("EnableUserData", "true"),
                ("SortBy", "DateCreated,SortName"),
                ("StartIndex", start.as_str()),
                ("Limit", size.as_str()),
            ];
            let answer = self.get(path, &query).await?;
            let page = answer["Items"]
                .as_array()
                .cloned()
                .ok_or_else(|| MediaServerError::BadAnswer("the library was not in the answer".into()))?;
            let got = page.len();
            all.extend(page);
            if got != PAGE || answer["TotalRecordCount"].as_u64().is_some_and(|total| all.len() as u64 >= total) {
                return Ok(all);
            }
        }
    }
}

fn date(value: &Value) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(value.as_str()?).ok().map(|d| d.timestamp()).filter(|at| *at > 0)
}

fn plex_title(m: &Value) -> ServerItem {
    let guid = |prefix: &str| {
        m["Guid"]
            .as_array()
            .and_then(|guids| guids.iter().find_map(|g| g["id"].as_str()?.strip_prefix(prefix).map(str::to_string)))
    };
    // A library from before 2020 has one id of its old agent: "com.plexapp.agents.imdb://tt0000001?lang=en".
    let old = |agent: &str| {
        let rest = m["guid"].as_str()?.strip_prefix("com.plexapp.agents.")?.strip_prefix(agent)?.strip_prefix("://")?;
        let id = rest.split(['?', '/']).next()?;
        (!id.is_empty()).then(|| id.to_string())
    };
    ServerItem {
        name: text(&m["title"]),
        year: m["year"].as_i64(),
        tmdb: guid("tmdb://").or_else(|| old("themoviedb")),
        tvdb: guid("tvdb://").or_else(|| old("thetvdb")),
        imdb: guid("imdb://").or_else(|| old("imdb")),
        ..Default::default()
    }
}

fn jellyfin_title(m: &Value) -> ServerItem {
    let id = |name: &str| m["ProviderIds"][name].as_str().filter(|id| !id.is_empty()).map(str::to_string);
    ServerItem {
        name: text(&m["Name"]),
        year: m["ProductionYear"].as_i64(),
        tmdb: id("Tmdb"),
        tvdb: id("Tvdb"),
        imdb: id("Imdb"),
        ..Default::default()
    }
}
