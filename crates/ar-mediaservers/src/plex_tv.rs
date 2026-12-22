//! Sign in with a Plex account and find the account's servers.
//!
//! The flow is the one Plex gives to apps: AlphaReign asks plex.tv for a PIN, the person opens a
//! plex.tv page and approves it, and plex.tv then hands AlphaReign an account token. With that
//! token plex.tv lists the account's servers, each with its own token and the addresses
//! ("connections") it can be reached at. AlphaReign keeps only the server's token.

use std::time::Duration;

use serde::Serialize;
use serde_json::Value;

use crate::MediaServerError;
use crate::client::{Client, Kind};

const PRODUCT: &str = "AlphaReign";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pin {
    pub id: i64,
    /// The page the person opens to approve the sign-in.
    pub auth_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Connection {
    pub uri: String,
    pub local: bool,
    pub relay: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlexServer {
    /// The server's own identifier at plex.tv.
    pub id: String,
    pub name: String,
    pub owned: bool,
    #[serde(skip)]
    pub access_token: String,
    pub connections: Vec<Connection>,
}

#[derive(Clone)]
pub struct PlexTv {
    base: String,
    app_base: String,
    client_id: String,
    http: reqwest::Client,
}

impl PlexTv {
    /// `client_id` names this AlphaReign install to Plex and must stay the same between runs.
    pub fn new(client_id: &str) -> Self {
        let base = std::env::var("AR_PLEX_TV_BASE").unwrap_or_else(|_| "https://plex.tv".into());
        let http = reqwest::Client::builder()
            .user_agent(concat!("AlphaReign/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(20))
            .referer(false)
            .redirect(crate::client::same_host_only())
            .build()
            .unwrap_or_default();
        Self {
            base: base.trim_end_matches('/').to_string(),
            app_base: "https://app.plex.tv".into(),
            client_id: client_id.to_string(),
            http,
        }
    }

    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.base))
            .header("accept", "application/json")
            .header("x-plex-product", PRODUCT)
            .header("x-plex-client-identifier", &self.client_id)
    }

    async fn json(&self, request: reqwest::RequestBuilder) -> Result<Value, MediaServerError> {
        let response = request
            .send()
            .await
            .map_err(|e| MediaServerError::Unreachable(format!("plex.tv did not answer ({})", e.without_url())))?;
        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED {
            return Err(MediaServerError::Refused("plex.tv refused the sign-in; sign in again".into()));
        }
        if status == reqwest::StatusCode::NOT_FOUND {
            return Err(MediaServerError::Refused("the Plex sign-in ran out of time; start it again".into()));
        }
        if !status.is_success() {
            return Err(MediaServerError::Unreachable(format!("plex.tv answered {status}")));
        }
        response.json().await.map_err(|e| MediaServerError::BadAnswer(e.without_url().to_string()))
    }

    /// Start a sign-in. The person opens `auth_url`; then `check_pin` says when they are done.
    pub async fn create_pin(&self) -> Result<Pin, MediaServerError> {
        let answer =
            self.json(self.request(reqwest::Method::POST, "/api/v2/pins").query(&[("strong", "true")])).await?;
        let (Some(id), Some(code)) = (answer["id"].as_i64(), answer["code"].as_str()) else {
            return Err(MediaServerError::BadAnswer("plex.tv sent no PIN".into()));
        };
        let auth_url = format!(
            "{}/auth#?clientID={}&code={}&context%5Bdevice%5D%5Bproduct%5D={PRODUCT}",
            self.app_base,
            encode(&self.client_id),
            encode(code)
        );
        Ok(Pin { id, auth_url })
    }

    /// The account token once the person has approved the PIN, `None` before that.
    pub async fn check_pin(&self, id: i64) -> Result<Option<String>, MediaServerError> {
        let answer = self.json(self.request(reqwest::Method::GET, &format!("/api/v2/pins/{id}"))).await?;
        Ok(answer["authToken"].as_str().filter(|t| !t.is_empty()).map(str::to_string))
    }

    /// The id and the name of the account a token belongs to.
    pub async fn account(&self, account_token: &str) -> Result<(String, String), MediaServerError> {
        let answer =
            self.json(self.request(reqwest::Method::GET, "/api/v2/user").header("x-plex-token", account_token)).await?;
        let id = match &answer["id"] {
            Value::Number(n) => n.to_string(),
            Value::String(s) => s.clone(),
            _ => return Err(MediaServerError::BadAnswer("plex.tv gave no account".into())),
        };
        let name = ["friendlyName", "username", "title", "email"]
            .iter()
            .find_map(|key| answer[*key].as_str().filter(|v| !v.is_empty()))
            .unwrap_or("Plex user")
            .to_string();
        Ok((id, name))
    }

    /// The Plex Media Servers the account can use.
    pub async fn servers(&self, account_token: &str) -> Result<Vec<PlexServer>, MediaServerError> {
        let answer = self
            .json(
                self.request(reqwest::Method::GET, "/api/v2/resources")
                    .header("x-plex-token", account_token)
                    .query(&[("includeHttps", "1"), ("includeRelay", "1")]),
            )
            .await?;
        let list = answer.as_array().cloned().unwrap_or_default();
        Ok(list
            .iter()
            .filter(|r| r["provides"].as_str().is_some_and(|p| p.split(',').any(|part| part.trim() == "server")))
            .filter_map(|r| {
                let connections = r["connections"]
                    .as_array()
                    .map(|c| {
                        c.iter()
                            .filter_map(|c| {
                                Some(Connection {
                                    uri: c["uri"].as_str()?.to_string(),
                                    local: c["local"].as_bool().unwrap_or(false),
                                    relay: c["relay"].as_bool().unwrap_or(false),
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Some(PlexServer {
                    id: r["clientIdentifier"].as_str()?.to_string(),
                    name: r["name"].as_str().unwrap_or("Plex").to_string(),
                    owned: r["owned"].as_bool().unwrap_or(false),
                    access_token: r["accessToken"].as_str()?.to_string(),
                    connections,
                })
            })
            .collect())
    }
}

/// The order AlphaReign tries a server's addresses in: on the same network first, a relay last.
pub fn ordered(connections: &[Connection]) -> Vec<Connection> {
    let rank = |c: &Connection| match (c.relay, c.local) {
        (false, true) => 0,
        (false, false) => 1,
        (true, _) => 2,
    };
    let mut sorted = connections.to_vec();
    sorted.sort_by_key(rank);
    sorted
}

/// The first address of the server that answers with the server's token.
pub async fn working_connection(server: &PlexServer) -> Result<String, MediaServerError> {
    let mut last = MediaServerError::Unreachable(format!("plex.tv lists no address for {}", server.name));
    for connection in ordered(&server.connections) {
        let client = Client::with_timeout(Kind::Plex, &connection.uri, &server.access_token, Duration::from_secs(6));
        match client.info().await {
            Ok(_) => return Ok(connection.uri),
            Err(error) => {
                tracing::debug!(server = %server.name, uri = %connection.uri, %error, "plex connection did not answer");
                last = error;
            }
        }
    }
    Err(last)
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            other => format!("%{other:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_addresses_come_first_and_relays_last() {
        let c = |uri: &str, local, relay| Connection { uri: uri.into(), local, relay };
        let sorted = ordered(&[c("relay", false, true), c("remote", false, false), c("lan", true, false)]);
        assert_eq!(sorted.iter().map(|c| c.uri.as_str()).collect::<Vec<_>>(), ["lan", "remote", "relay"]);
    }

    #[test]
    fn encode_keeps_safe_characters() {
        assert_eq!(encode("alphareign-1_2.3~"), "alphareign-1_2.3~");
        assert_eq!(encode("a b/c"), "a%20b%2Fc");
    }
}
