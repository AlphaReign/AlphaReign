//! What AlphaReign asks of a media server, for Plex and for Jellyfin.

use std::time::Duration;

use serde::Serialize;
use serde_json::Value;

use crate::MediaServerError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Plex,
    Jellyfin,
}

impl Kind {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "plex" => Some(Self::Plex),
            "jellyfin" => Some(Self::Jellyfin),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Plex => "plex",
            Self::Jellyfin => "jellyfin",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerLibrary {
    pub key: String,
    pub name: String,
    /// `movie`, `series`, `music` or `other`.
    pub kind: String,
    /// The folders it shows, as the server sees them.
    #[serde(skip)]
    pub folders: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerUser {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerInfo {
    pub name: String,
    pub version: String,
    pub libraries: Vec<ServerLibrary>,
    pub users: Vec<ServerUser>,
}

/// A movie or episode a user has played, with the ids that tie it to the catalogue.
/// For an episode the ids are those of its series.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Played {
    pub tmdb: Option<String>,
    pub imdb: Option<String>,
    pub tvdb: Option<String>,
    /// Season and episode number. `None` for a movie.
    pub episode: Option<(i64, i64)>,
    pub played_at: Option<i64>,
}

#[derive(Clone)]
pub struct Client {
    kind: Kind,
    base: String,
    token: String,
    http: reqwest::Client,
}

/// Follow a redirect only on the same host, as from http to https: the token goes along in a
/// header of Plex's own, which is not taken off for another server.
pub(crate) fn same_host_only() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        let from = attempt.previous().last().and_then(|url| url.host_str()).map(str::to_string);
        if attempt.previous().len() > 5 {
            attempt.error("too many redirects")
        } else if attempt.url().host_str().map(str::to_string) == from {
            attempt.follow()
        } else {
            attempt.stop()
        }
    })
}

impl Client {
    pub fn new(kind: Kind, url: &str, token: &str) -> Self {
        Self::with_timeout(kind, url, token, Duration::from_secs(30))
    }

    pub fn with_timeout(kind: Kind, url: &str, token: &str, timeout: Duration) -> Self {
        let http = reqwest::Client::builder()
            .user_agent(concat!("AlphaReign/", env!("CARGO_PKG_VERSION")))
            .timeout(timeout)
            .referer(false)
            .redirect(same_host_only())
            .build()
            .unwrap_or_default();
        Self { kind, base: url.trim().trim_end_matches('/').to_string(), token: token.trim().to_string(), http }
    }

    /// The same server, asked with another token: that of one person.
    pub fn with_token(&self, token: &str) -> Self {
        Self { token: token.trim().to_string(), ..self.clone() }
    }

    /// A link that opens a movie or a series in the server's own app, when the server has it
    /// in the library `library_key`. `ids` are what the title is known by: ("tmdb", "603").
    pub async fn play_link(
        &self,
        library_key: &str,
        series: bool,
        ids: &[(String, String)],
    ) -> Result<Option<String>, MediaServerError> {
        match self.kind {
            Kind::Plex => {
                let path = format!("/library/sections/{}/all", encode_segment(library_key));
                let kind = if series { "2" } else { "1" };
                let list = self.get(&path, &[("type", kind), ("includeGuids", "1")]).await?;
                let found = list["MediaContainer"]["Metadata"].as_array().into_iter().flatten().find(|entry| {
                    entry["Guid"].as_array().into_iter().flatten().filter_map(|g| g["id"].as_str()).any(|guid| {
                        ids.iter().any(|(source, id)| guid.strip_prefix(&format!("{source}://")) == Some(id.as_str()))
                    })
                });
                let Some(key) = found.map(|entry| text(&entry["ratingKey"])).filter(|key| !key.is_empty()) else {
                    return Ok(None);
                };
                let machine = self.plex_machine_id().await?;
                // Plex's own web app finds the server by its identifier, from inside or outside the house.
                Ok(Some(format!(
                    "https://app.plex.tv/desktop/#!/server/{}/details?key=%2Flibrary%2Fmetadata%2F{}",
                    encode_segment(&machine),
                    encode_segment(&key)
                )))
            }
            Kind::Jellyfin => {
                let kind = if series { "Series" } else { "Movie" };
                let mut found = None;
                for (source, id) in ids {
                    let wanted = format!("{source}.{id}");
                    let list = self
                        .get(
                            "/Items",
                            &[
                                ("ParentId", library_key),
                                ("Recursive", "true"),
                                ("IncludeItemTypes", kind),
                                ("AnyProviderIdEquals", &wanted),
                                ("Limit", "1"),
                            ],
                        )
                        .await?;
                    if let Some(item) = list["Items"].as_array().and_then(|items| items.first()) {
                        found = Some((text(&item["Id"]), text(&item["ServerId"])));
                        break;
                    }
                }
                let Some((id, server)) = found.filter(|(id, _)| !id.is_empty()) else { return Ok(None) };
                Ok(Some(format!(
                    "{}/web/index.html#!/details?id={}&serverId={}",
                    self.base,
                    encode_segment(&id),
                    encode_segment(&server)
                )))
            }
        }
    }

    /// The identifier plex.tv knows a Plex server by.
    pub async fn plex_machine_id(&self) -> Result<String, MediaServerError> {
        let answer = self.get("/identity", &[]).await?;
        answer["MediaContainer"]["machineIdentifier"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| MediaServerError::BadAnswer("the server gave no identifier".into()))
    }

    /// Check a Jellyfin user name and password. Returns the user's id and name on the server.
    /// The session Jellyfin opens for the check is closed again at once.
    pub async fn jellyfin_authenticate(
        &self,
        username: &str,
        password: &str,
    ) -> Result<(String, String), MediaServerError> {
        let identity = format!(
            "MediaBrowser Client=\"AlphaReign\", Device=\"AlphaReign sign-in\", DeviceId=\"alphareign-sign-in\", Version=\"{}\"",
            env!("CARGO_PKG_VERSION")
        );
        let response = self
            .http
            .post(format!("{}/Users/AuthenticateByName", self.base))
            .header("accept", "application/json")
            .header("authorization", &identity)
            .json(&serde_json::json!({"Username": username.trim(), "Pw": password}))
            .send()
            .await
            .map_err(|e| MediaServerError::Unreachable(e.without_url().to_string()))?;
        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err(MediaServerError::Refused("the user name or password is wrong".into()));
        }
        if !status.is_success() {
            return Err(MediaServerError::Unreachable(format!("the server answered {status}")));
        }
        let answer: Value =
            response.json().await.map_err(|e| MediaServerError::BadAnswer(e.without_url().to_string()))?;
        let id = answer["User"]["Id"].as_str().unwrap_or_default().to_string();
        let name = answer["User"]["Name"].as_str().unwrap_or(username).to_string();
        if id.is_empty() {
            return Err(MediaServerError::BadAnswer("the server gave no user".into()));
        }
        if let Some(token) = answer["AccessToken"].as_str() {
            let safe_token: String = token.chars().filter(|c| !c.is_control() && *c != '"').collect();
            let _ = self
                .http
                .post(format!("{}/Sessions/Logout", self.base))
                .header("authorization", format!("{identity}, Token=\"{safe_token}\""))
                .send()
                .await;
        }
        Ok((id, name))
    }

    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let request = self.http.request(method, format!("{}{path}", self.base)).header("accept", "application/json");
        match self.kind {
            Kind::Plex => request
                .header("x-plex-token", &self.token)
                .header("x-plex-client-identifier", "alphareign")
                .header("x-plex-product", "AlphaReign"),
            // Jellyfin 12 no longer reads X-Emby-Token; this form works on 10.x too.
            Kind::Jellyfin => request.header(
                "authorization",
                format!(
                    "MediaBrowser Client=\"AlphaReign\", Device=\"AlphaReign\", DeviceId=\"alphareign\", Version=\"{}\", Token=\"{}\"",
                    env!("CARGO_PKG_VERSION"),
                    self.token
                ),
            ),
        }
    }

    async fn send(&self, request: reqwest::RequestBuilder) -> Result<reqwest::Response, MediaServerError> {
        let response = request.send().await.map_err(|e| MediaServerError::Unreachable(e.without_url().to_string()))?;
        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err(MediaServerError::Refused("the server refused the token".into()));
        }
        if !status.is_success() {
            return Err(MediaServerError::Unreachable(format!("the server answered {status}")));
        }
        Ok(response)
    }

    pub(crate) fn kind(&self) -> Kind {
        self.kind
    }

    pub(crate) async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value, MediaServerError> {
        let response = self.send(self.request(reqwest::Method::GET, path).query(query)).await?;
        response.json().await.map_err(|e| MediaServerError::BadAnswer(e.without_url().to_string()))
    }

    /// The server's name and version, its libraries and its users.
    pub async fn info(&self) -> Result<ServerInfo, MediaServerError> {
        match self.kind {
            Kind::Plex => {
                let root = self.get("/", &[]).await?;
                let container = &root["MediaContainer"];
                let sections = self.get("/library/sections", &[]).await?;
                let libraries = sections["MediaContainer"]["Directory"]
                    .as_array()
                    .map(|list| {
                        list.iter()
                            .map(|d| ServerLibrary {
                                key: text(&d["key"]),
                                name: text(&d["title"]),
                                kind: match d["type"].as_str() {
                                    Some("movie") => "movie",
                                    Some("show") => "series",
                                    Some("artist") => "music",
                                    _ => "other",
                                }
                                .into(),
                                folders: d["Location"]
                                    .as_array()
                                    .into_iter()
                                    .flatten()
                                    .filter_map(|l| l["path"].as_str().map(str::to_string))
                                    .collect(),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Ok(ServerInfo {
                    name: text(&container["friendlyName"]),
                    version: text(&container["version"]),
                    libraries,
                    // With a server token AlphaReign sees the owner's viewing only.
                    users: vec![ServerUser { id: "owner".into(), name: "Server owner".into() }],
                })
            }
            Kind::Jellyfin => {
                let system = self.get("/System/Info", &[]).await?;
                let folders = self.get("/Library/VirtualFolders", &[]).await?;
                let libraries = folders
                    .as_array()
                    .map(|list| {
                        list.iter()
                            .map(|f| ServerLibrary {
                                key: text(&f["ItemId"]),
                                name: text(&f["Name"]),
                                kind: match f["CollectionType"].as_str() {
                                    Some("movies") => "movie",
                                    Some("tvshows") => "series",
                                    Some("music") => "music",
                                    _ => "other",
                                }
                                .into(),
                                folders: f["Locations"]
                                    .as_array()
                                    .into_iter()
                                    .flatten()
                                    .filter_map(|l| l.as_str().map(str::to_string))
                                    .collect(),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let users = self.get("/Users", &[]).await?;
                let users = users
                    .as_array()
                    .map(|list| {
                        list.iter().map(|u| ServerUser { id: text(&u["Id"]), name: text(&u["Name"]) }).collect()
                    })
                    .unwrap_or_default();
                Ok(ServerInfo {
                    name: text(&system["ServerName"]),
                    version: text(&system["Version"]),
                    libraries,
                    users,
                })
            }
        }
    }

    /// The movies in a library that `user_id` has played.
    pub async fn played_movies(&self, library_key: &str, user_id: &str) -> Result<Vec<Played>, MediaServerError> {
        match self.kind {
            Kind::Plex => {
                let path = format!("/library/sections/{}/all", encode_segment(library_key));
                let answer = self.get(&path, &[("type", "1"), ("unwatched", "0"), ("includeGuids", "1")]).await?;
                Ok(answer["MediaContainer"]["Metadata"]
                    .as_array()
                    .map(|list| {
                        list.iter()
                            .filter(|m| m["viewCount"].as_i64().unwrap_or(0) > 0)
                            .map(|m| {
                                let guid = |prefix: &str| {
                                    m["Guid"].as_array().and_then(|guids| {
                                        guids
                                            .iter()
                                            .find_map(|g| g["id"].as_str()?.strip_prefix(prefix).map(str::to_string))
                                    })
                                };
                                Played {
                                    tmdb: guid("tmdb://"),
                                    imdb: guid("imdb://"),
                                    played_at: m["lastViewedAt"].as_i64(),
                                    ..Default::default()
                                }
                            })
                            .collect()
                    })
                    .unwrap_or_default())
            }
            Kind::Jellyfin => {
                let path = format!("/Users/{}/Items", encode_segment(user_id));
                let answer = self
                    .get(
                        &path,
                        &[
                            ("ParentId", library_key),
                            ("Recursive", "true"),
                            ("IncludeItemTypes", "Movie"),
                            ("Filters", "IsPlayed"),
                            ("Fields", "ProviderIds"),
                            ("EnableUserData", "true"),
                        ],
                    )
                    .await?;
                Ok(answer["Items"]
                    .as_array()
                    .map(|list| {
                        list.iter()
                            .filter(|m| m["UserData"]["Played"].as_bool().unwrap_or(false))
                            .map(|m| Played {
                                tmdb: m["ProviderIds"]["Tmdb"].as_str().map(str::to_string),
                                imdb: m["ProviderIds"]["Imdb"].as_str().map(str::to_string),
                                played_at: m["UserData"]["LastPlayedDate"]
                                    .as_str()
                                    .and_then(|d| chrono::DateTime::parse_from_rfc3339(d).ok())
                                    .map(|d| d.timestamp()),
                                ..Default::default()
                            })
                            .collect()
                    })
                    .unwrap_or_default())
            }
        }
    }

    /// The episodes in a library that `user_id` has played, each with the ids of its series.
    pub async fn played_episodes(&self, library_key: &str, user_id: &str) -> Result<Vec<Played>, MediaServerError> {
        match self.kind {
            Kind::Plex => {
                // Episodes carry episode ids only, so the series ids come from the list of shows.
                let path = format!("/library/sections/{}/all", encode_segment(library_key));
                let shows = self.get(&path, &[("type", "2"), ("includeGuids", "1")]).await?;
                let mut by_show: std::collections::HashMap<String, Played> = std::collections::HashMap::new();
                for show in shows["MediaContainer"]["Metadata"].as_array().into_iter().flatten() {
                    let guid = |prefix: &str| {
                        show["Guid"].as_array().and_then(|guids| {
                            guids.iter().find_map(|g| g["id"].as_str()?.strip_prefix(prefix).map(str::to_string))
                        })
                    };
                    by_show.insert(
                        text(&show["ratingKey"]),
                        Played {
                            tmdb: guid("tmdb://"),
                            imdb: guid("imdb://"),
                            tvdb: guid("tvdb://"),
                            ..Default::default()
                        },
                    );
                }
                let episodes = self.get(&path, &[("type", "4"), ("unwatched", "0")]).await?;
                Ok(episodes["MediaContainer"]["Metadata"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|e| e["viewCount"].as_i64().unwrap_or(0) > 0)
                    .filter_map(|e| {
                        let show = by_show.get(&text(&e["grandparentRatingKey"]))?;
                        Some(Played {
                            episode: Some((e["parentIndex"].as_i64()?, e["index"].as_i64()?)),
                            played_at: e["lastViewedAt"].as_i64(),
                            ..show.clone()
                        })
                    })
                    .collect())
            }
            Kind::Jellyfin => {
                let path = format!("/Users/{}/Items", encode_segment(user_id));
                let series = self
                    .get(
                        &path,
                        &[
                            ("ParentId", library_key),
                            ("Recursive", "true"),
                            ("IncludeItemTypes", "Series"),
                            ("Fields", "ProviderIds"),
                        ],
                    )
                    .await?;
                let mut by_series: std::collections::HashMap<String, Played> = std::collections::HashMap::new();
                for show in series["Items"].as_array().into_iter().flatten() {
                    let id = |name: &str| show["ProviderIds"][name].as_str().map(str::to_string);
                    by_series.insert(
                        text(&show["Id"]),
                        Played { tmdb: id("Tmdb"), imdb: id("Imdb"), tvdb: id("Tvdb"), ..Default::default() },
                    );
                }
                let episodes = self
                    .get(
                        &path,
                        &[
                            ("ParentId", library_key),
                            ("Recursive", "true"),
                            ("IncludeItemTypes", "Episode"),
                            ("Filters", "IsPlayed"),
                            ("EnableUserData", "true"),
                        ],
                    )
                    .await?;
                Ok(episodes["Items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|e| e["UserData"]["Played"].as_bool().unwrap_or(false))
                    .filter_map(|e| Some((by_series.get(&text(&e["SeriesId"]))?, e)))
                    .flat_map(|(show, e)| jellyfin_episodes(e).into_iter().map(move |episode| (show, e, episode)))
                    .map(|(show, e, episode)| Played {
                        episode: Some(episode),
                        played_at: e["UserData"]["LastPlayedDate"]
                            .as_str()
                            .and_then(|d| chrono::DateTime::parse_from_rfc3339(d).ok())
                            .map(|d| d.timestamp()),
                        ..show.clone()
                    })
                    .collect())
            }
        }
    }

    /// The files that somebody watches there now, as the server sees them. Only reads.
    pub async fn playing(&self) -> Result<Vec<String>, MediaServerError> {
        Ok(match self.kind {
            Kind::Plex => self.get("/status/sessions", &[]).await?["MediaContainer"]["Metadata"]
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|item| item["Media"].as_array().into_iter().flatten())
                .flat_map(|media| media["Part"].as_array().into_iter().flatten())
                .filter_map(|part| part["file"].as_str().map(str::to_string))
                .collect(),
            Kind::Jellyfin => self
                .get("/Sessions", &[])
                .await?
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|session| session["NowPlayingItem"]["Path"].as_str().map(str::to_string))
                .collect(),
        })
    }

    /// Ask the server to look at a library again, after a file was added or removed.
    pub async fn scan(&self, library_key: &str) -> Result<(), MediaServerError> {
        match self.kind {
            Kind::Plex => {
                self.send(self.request(
                    reqwest::Method::GET,
                    &format!("/library/sections/{}/refresh", encode_segment(library_key)),
                ))
                .await?;
            }
            // Jellyfin scans all libraries with one call; it skips what did not change.
            Kind::Jellyfin => {
                self.send(self.request(reqwest::Method::POST, "/Library/Refresh")).await?;
            }
        }
        Ok(())
    }
}

/// The episodes of an item of Jellyfin, each as season and number. A file that holds several is one item there.
pub(crate) fn jellyfin_episodes(item: &Value) -> Vec<(i64, i64)> {
    let (Some(season), Some(first)) = (item["ParentIndexNumber"].as_i64(), item["IndexNumber"].as_i64()) else {
        return Vec::new();
    };
    // A number that cannot be is not followed.
    let last = item["IndexNumberEnd"].as_i64().filter(|last| (first..first + 50).contains(last)).unwrap_or(first);
    (first..=last).map(|number| (season, number)).collect()
}

pub(crate) fn encode_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A JSON string or number as text. Plex sends some keys as either.
pub(crate) fn text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}
