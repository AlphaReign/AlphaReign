//! Tells people what happened: sends a short message to Discord, ntfy or any webhook
//! when AlphaReign requests, grabs, imports, deletes or fails something.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use ar_db::rusqlite::{OptionalExtension, params};
use ar_db::{Db, now};
use axum::extract::{Path, State};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::AppState;
use crate::auth::Admin;
use crate::error::{ApiError, ApiResult};

/// Job that sends one event to every notification that wants it.
pub const JOB_NOTIFY: &str = "notify";

/// The services AlphaReign can send a message to.
pub const KINDS: &[&str] = &["discord", "ntfy", "telegram", "gotify", "slack", "webhook"];

/// The events a notification can be sent for, with the words the settings page shows.
pub const EVENTS: &[(&str, &str)] = &[
    ("requested", "A title was requested"),
    ("grabbed", "A release was taken"),
    ("imported", "A file arrived in the library"),
    ("download_failed", "A download failed"),
    ("unavailable", "No release could be found"),
    ("watched", "A title was watched"),
    ("deleted", "A watched file was deleted"),
    ("removed", "A title was removed from the library"),
    ("file_rule", "A file rule met a file, or found another release for it"),
    ("problem", "Somebody reported a problem with a file"),
    ("takeover_done", "The takeover from Sonarr and Radarr is done"),
];

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Notification {
    pub id: i64,
    pub name: String,
    pub kind: String,
    /// The address holds a secret for most services, so only its host is shown.
    pub host: String,
    pub events: Vec<String>,
    pub enabled: bool,
    pub last_error: Option<String>,
}

pub(crate) fn host_of(url: &str) -> String {
    let url = ar_db::address::without_login(url);
    url.split("://").nth(1).and_then(|rest| rest.split(['/', '?']).next()).unwrap_or("").to_string()
}

fn load(db: &Db) -> ApiResult<Vec<(Notification, String)>> {
    let conn = db.read()?;
    let mut stmt =
        conn.prepare("SELECT id, name, kind, url, events, enabled, last_error FROM notification ORDER BY name")?;
    let rows = stmt
        .query_map([], |r| {
            let url: String = r.get(3)?;
            Ok((
                Notification {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    kind: r.get(2)?,
                    host: host_of(&url),
                    events: serde_json::from_str(&r.get::<_, String>(4)?).unwrap_or_default(),
                    enabled: r.get(5)?,
                    last_error: r.get(6)?,
                },
                url,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn http() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(concat!("AlphaReign/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(15))
        .build()
        .unwrap_or_default()
}

pub(crate) fn is_public_ip(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            !v4.is_loopback()
                && !v4.is_unspecified()
                && !v4.is_private()
                && !v4.is_link_local()
                && !v4.is_multicast()
                && !v4.is_broadcast()
                && !v4.is_documentation()
                && o[0] != 0
                && !(o[0] == 100 && (o[1] & 0xC0) == 64)
                && !(o[0] == 192 && o[1] == 0 && o[2] == 0)
                && !(o[0] == 198 && (o[1] & 0xFE) == 18)
                && o[0] < 240
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            !v6.is_loopback()
                && !v6.is_unspecified()
                && !v6.is_multicast()
                && !v6.is_unique_local()
                && !v6.is_unicast_link_local()
                && !(s[0] == 0x2001 && s[1] == 0x0db8)
                && !(s[0] == 0x0064 && s[1] == 0xff9b)
        }
    }
}

/// Verify that a non-admin user's personal webhook URL points strictly to a public internet host
/// and return the resolved socket addresses so the HTTP client can pin them against DNS rebinding.
pub(crate) async fn validate_public_webhook_url(url: &str) -> Result<(reqwest::Url, Vec<SocketAddr>), String> {
    let parsed =
        reqwest::Url::parse(url).map_err(|_| "The address must be a valid https:// or http:// URL.".to_string())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("The address starts with https:// or http://.".into());
    }
    let Some(host) = parsed.host_str() else {
        return Err("The address has no host.".into());
    };
    let port = parsed.port_or_known_default().unwrap_or(443);
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = bare.parse::<IpAddr>() {
        if !is_public_ip(ip) {
            return Err("A personal notification address must point to a public internet host.".into());
        }
        return Ok((parsed, vec![SocketAddr::new(ip, port)]));
    }
    if bare.eq_ignore_ascii_case("localhost") || bare.ends_with(".localhost") || bare.ends_with(".local") {
        return Err("A personal notification address must point to a public internet host.".into());
    }
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((bare, port))
        .await
        .map_err(|_| "That notification host could not be resolved.".to_string())?
        .collect();
    if addrs.is_empty() || addrs.iter().any(|addr| !is_public_ip(addr.ip())) {
        return Err("A personal notification address must point to a public internet host.".into());
    }
    Ok((parsed, addrs))
}

async fn send_with(
    client: &reqwest::Client,
    kind: &str,
    url: &str,
    instance: &str,
    event: &str,
    message: &str,
) -> Result<(), String> {
    let request = match kind {
        "discord" => client.post(url).json(&json!({"username": instance, "content": message})),
        "ntfy" => client.post(url).header("title", instance).header("tags", event).body(message.to_string()),
        // The address of a Telegram bot ends in /sendMessage?chat_id=…; the text goes in the body.
        "telegram" => client.post(url).json(&json!({"text": format!("{instance}: {message}")})),
        "gotify" => client.post(url).json(&json!({"title": instance, "message": message, "priority": 5})),
        "slack" => client.post(url).json(&json!({"text": format!("*{instance}*: {message}")})),
        _ => client.post(url).json(&json!({"source": instance, "event": event, "message": message, "at": now()})),
    };
    let response = request.send().await.map_err(|e| format!("it could not be reached: {}", e.without_url()))?;
    if response.status().is_success() { Ok(()) } else { Err(format!("it answered {}", response.status())) }
}

/// Send one message to one place. The error text never holds the address.
pub(crate) async fn send(kind: &str, url: &str, instance: &str, event: &str, message: &str) -> Result<(), String> {
    send_with(&http(), kind, url, instance, event, message).await
}

/// Send one message to a personal webhook configured by a non-admin user: pins public DNS answers
/// and refuses HTTP redirects so internal/LAN addresses cannot be reached via SSRF or rebinding.
pub(crate) async fn send_public(
    kind: &str,
    url: &str,
    instance: &str,
    event: &str,
    message: &str,
) -> Result<(), String> {
    let (parsed, addrs) = validate_public_webhook_url(url).await?;
    let mut builder = reqwest::Client::builder()
        .user_agent(concat!("AlphaReign/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none());
    if let Some(host) = parsed.host_str() {
        let bare = host.trim_start_matches('[').trim_end_matches(']');
        if bare.parse::<IpAddr>().is_err() {
            builder = builder.resolve_to_addrs(bare, &addrs);
        }
    }
    let client = builder.build().map_err(|_| "could not build HTTP client".to_string())?;
    send_with(&client, kind, url, instance, event, message).await
}

/// Send an event to every notification that is on and wants it. Returns how many were sent.
pub async fn deliver(db: &Db, instance: &str, event: &str, message: &str) -> ApiResult<usize> {
    let mut sent = 0;
    for (notification, url) in load(db)? {
        if !notification.enabled || !(notification.events.is_empty() || notification.events.iter().any(|e| e == event))
        {
            continue;
        }
        let result = send(&notification.kind, &url, instance, event, message).await;
        if result.is_ok() {
            sent += 1;
        }
        db.write()
            .execute("UPDATE notification SET last_error = ?1 WHERE id = ?2", params![result.err(), notification.id])?;
    }
    Ok(sent)
}

/// Send a message to the address one person gave for themselves. `false` when they gave none.
pub async fn deliver_to_user(db: &Db, instance: &str, user_id: i64, event: &str, message: &str) -> ApiResult<bool> {
    let row: Option<(Option<String>, Option<String>, String)> = {
        use ar_db::rusqlite::OptionalExtension;
        db.read()?
            .query_row("SELECT notify_kind, notify_url, role FROM user WHERE id = ?1", [user_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()?
    };
    let Some((Some(kind), Some(url), role)) = row else { return Ok(false) };
    if url.is_empty() {
        return Ok(false);
    }
    let res = if role == "admin" {
        send(&kind, &url, instance, event, message).await
    } else {
        send_public(&kind, &url, instance, event, message).await
    };
    Ok(res.is_ok())
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/notifications", get(list).post(create))
        .route("/notifications/{id}", put(update).delete(remove))
        .route("/notifications/{id}/test", post(test))
}

fn listing(state: &AppState) -> ApiResult<Json<Value>> {
    let notifications: Vec<Notification> = load(&state.db)?.into_iter().map(|(n, _)| n).collect();
    let events: Vec<Value> = EVENTS.iter().map(|(key, label)| json!({"key": key, "label": label})).collect();
    Ok(Json(json!({"notifications": notifications, "events": events})))
}

async fn list(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Value>> {
    listing(&state)
}

#[derive(Deserialize)]
struct Body {
    name: String,
    #[serde(default)]
    kind: String,
    /// Empty on a change keeps the saved address.
    #[serde(default)]
    url: String,
    #[serde(default)]
    events: Vec<String>,
    #[serde(default = "yes")]
    enabled: bool,
}

fn yes() -> bool {
    true
}

fn check(body: &Body, need_url: bool) -> ApiResult<()> {
    if body.name.trim().is_empty() || body.name.chars().count() > 64 {
        return Err(ApiError::bad_request("The name must be 1 to 64 characters."));
    }
    let url = body.url.trim();
    if (need_url || !url.is_empty()) && !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err(ApiError::bad_request("The address starts with https:// or http://."));
    }
    if let Some(unknown) = body.events.iter().find(|e| !EVENTS.iter().any(|(key, _)| key == e)) {
        return Err(ApiError::bad_request(format!("“{unknown}” is not an event.")));
    }
    Ok(())
}

async fn create(State(state): State<AppState>, Admin(admin): Admin, Json(body): Json<Body>) -> ApiResult<Json<Value>> {
    check(&body, true)?;
    if !KINDS.contains(&body.kind.as_str()) {
        return Err(ApiError::bad_request(format!("The kind is one of: {}.", KINDS.join(", "))));
    }
    let inserted = state.db.write().execute(
        "INSERT INTO notification (name, kind, url, events, enabled, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(name) DO NOTHING",
        params![
            body.name.trim(),
            body.kind,
            body.url.trim(),
            serde_json::to_string(&body.events).unwrap_or_else(|_| "[]".into()),
            body.enabled,
            now()
        ],
    )?;
    if inserted == 0 {
        return Err(ApiError::conflict("A notification with that name already exists."));
    }
    tracing::info!(notification = %body.name.trim(), by = %admin.username, "notification added");
    listing(&state)
}

async fn update(
    State(state): State<AppState>,
    _admin: Admin,
    Path(id): Path<i64>,
    Json(body): Json<Body>,
) -> ApiResult<Json<Value>> {
    check(&body, false)?;
    let changed = state.db.write().execute(
        "UPDATE notification SET name = ?1, events = ?2, enabled = ?3, last_error = NULL,
                url = CASE WHEN ?4 = '' THEN url ELSE ?4 END
         WHERE id = ?5",
        params![
            body.name.trim(),
            serde_json::to_string(&body.events).unwrap_or_else(|_| "[]".into()),
            body.enabled,
            body.url.trim(),
            id
        ],
    )?;
    if changed == 0 {
        return Err(ApiError::not_found("The notification was not found."));
    }
    listing(&state)
}

async fn remove(State(state): State<AppState>, _admin: Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    state.db.write().execute("DELETE FROM notification WHERE id = ?1", [id])?;
    listing(&state)
}

/// Send a test message now and say whether it arrived.
async fn test(State(state): State<AppState>, _admin: Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let row: Option<(String, String)> = state
        .db
        .read()?
        .query_row("SELECT kind, url FROM notification WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    let Some((kind, url)) = row else { return Err(ApiError::not_found("The notification was not found.")) };
    let instance = state.settings.get_text("general.instance_name");
    let result = send(&kind, &url, &instance, "test", "This is a test message from AlphaReign.").await;
    state
        .db
        .write()
        .execute("UPDATE notification SET last_error = ?1 WHERE id = ?2", params![result.clone().err(), id])?;
    match result {
        Ok(()) => Ok(Json(json!({"ok": true}))),
        Err(reason) => Err(ApiError::new(
            axum::http::StatusCode::BAD_GATEWAY,
            "upstream",
            format!("The message was not sent: {reason}."),
        )),
    }
}
