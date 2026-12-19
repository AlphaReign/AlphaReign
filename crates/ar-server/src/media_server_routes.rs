//! Plex and Jellyfin connections: add, link libraries and accounts, sync now.

use axum::extract::{Path, State};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::auth::Admin;
use crate::error::ApiResult;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/media-servers", get(list).post(create))
        .route("/media-servers/test", post(test))
        .route("/titles/{id}/play", get(play_links))
        .route("/media-servers/sync", post(sync_now))
        .route("/media-servers/webhook", get(webhook_address))
        .route("/webhooks/played/{token}", post(played_webhook))
        .route("/media-servers/plex/sign-in", post(plex_start))
        .route("/media-servers/plex/sign-in/{pin}", get(plex_servers).post(plex_add))
        .route("/media-servers/{id}", put(update).delete(remove))
        .route("/media-servers/{id}/options", get(options))
        .route("/media-servers/{id}/links", put(set_links))
}

async fn list(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"mediaServers": state.media_servers.list()?})))
}

#[derive(Deserialize)]
struct ServerBody {
    #[serde(default)]
    kind: String,
    #[serde(default)]
    name: String,
    url: String,
    #[serde(default)]
    token: String,
    #[serde(default = "yes")]
    enabled: bool,
}

fn yes() -> bool {
    true
}

/// Ask a server for its name, libraries and users without saving it.
async fn test(State(state): State<AppState>, _admin: Admin, Json(body): Json<ServerBody>) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"server": state.media_servers.probe(&body.kind, &body.url, &body.token).await?})))
}

async fn create(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Json(body): Json<ServerBody>,
) -> ApiResult<Json<Value>> {
    // Refuse a server that does not answer, so a typing mistake is caught here and not at the first sync.
    state.media_servers.probe(&body.kind, &body.url, &body.token).await?;
    let server = state.media_servers.create(&body.kind, &body.name, &body.url, &body.token)?;
    tracing::info!(server = %server.name, kind = %server.kind, by = %admin.username, "media server added");
    state.publish("media-servers", json!({"id": server.id}));
    Ok(Json(json!({"mediaServer": server})))
}

async fn update(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(body): Json<ServerBody>,
) -> ApiResult<Json<Value>> {
    let server = state.media_servers.update(id, &body.name, &body.url, Some(&body.token), body.enabled)?;
    tracing::info!(server = %server.name, by = %admin.username, "media server changed");
    state.publish("media-servers", json!({"id": id}));
    Ok(Json(json!({"mediaServer": server})))
}

async fn remove(State(state): State<AppState>, Admin(admin): Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    state.media_servers.delete(id)?;
    tracing::info!(server = id, by = %admin.username, "media server removed");
    state.publish("media-servers", json!({"id": id}));
    Ok(Json(json!({"ok": true})))
}

/// The secret in the webhook address. Made at the first use, then kept.
fn webhook_token(state: &AppState) -> ApiResult<String> {
    internal_token(state, "internal.webhook_token")
}

/// A secret AlphaReign makes for itself and keeps under `KEY`: the key in an address that something
/// without a sign-in has to call.
pub(crate) fn internal_token(state: &AppState, #[allow(non_snake_case)] KEY: &str) -> ApiResult<String> {
    use ar_db::rusqlite::OptionalExtension;
    let existing: Option<String> =
        state.db.read()?.query_row("SELECT value FROM setting WHERE key = ?1", [KEY], |r| r.get(0)).optional()?;
    if let Some(token) = existing.and_then(|raw| serde_json::from_str::<String>(&raw).ok()) {
        return Ok(token);
    }
    let conn = state.db.write();
    let saved: Option<String> =
        conn.query_row("SELECT value FROM setting WHERE key = ?1", [KEY], |r| r.get(0)).optional()?;
    if let Some(token) = saved.and_then(|raw| serde_json::from_str::<String>(&raw).ok()) {
        return Ok(token);
    }
    let token = crate::auth::random_token();
    conn.execute(
        "INSERT INTO setting (key, value, updated_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
        ar_db::rusqlite::params![KEY, Value::String(token.clone()).to_string(), ar_db::now()],
    )?;
    Ok(token)
}

/// The path a media server calls when something was played, for the admin to copy.
async fn webhook_address(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"path": format!("/api/v1/webhooks/played/{}", webhook_token(&state)?)})))
}

/// A media server says that something was played or marked. AlphaReign does not read what it sent:
/// it asks the servers what was watched right away, in place of waiting for the next minute.
async fn played_webhook(State(state): State<AppState>, Path(token): Path<String>) -> ApiResult<Json<Value>> {
    if !crate::auth::constant_time_eq(&token, &webhook_token(&state)?) {
        return Err(crate::error::ApiError::unauthorized());
    }
    state.jobs.enqueue(ar_mediaservers::JOB_WATCH_SYNC, json!({"from": "webhook"}), 20)?;
    Ok(Json(json!({"ok": true})))
}

/// Start a sign-in with a Plex account. The browser opens the page in the answer.
async fn plex_start(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"signIn": state.media_servers.plex_start().await?})))
}

/// Has the person approved the sign-in yet? If so, the account's servers. No token leaves AlphaReign.
async fn plex_servers(State(state): State<AppState>, _admin: Admin, Path(pin): Path<i64>) -> ApiResult<Json<Value>> {
    let servers = state.media_servers.plex_servers(pin).await?;
    Ok(Json(json!({"approved": servers.is_some(), "servers": servers.unwrap_or_default()})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlexChoice {
    server_id: String,
    #[serde(default)]
    name: String,
}

async fn plex_add(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(pin): Path<i64>,
    Json(body): Json<PlexChoice>,
) -> ApiResult<Json<Value>> {
    let server = state.media_servers.plex_add(pin, &body.server_id, &body.name).await?;
    tracing::info!(server = %server.name, by = %admin.username, "plex server added by account sign-in");
    state.publish("media-servers", json!({"id": server.id}));
    Ok(Json(json!({"mediaServer": server})))
}

/// The libraries and users a saved server has now, to choose links from.
async fn options(State(state): State<AppState>, _admin: Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"server": state.media_servers.options(id).await?})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LibraryChoice {
    library_id: i64,
    /// Absent or empty removes the link.
    server_key: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountChoice {
    /// Absent or empty removes the link.
    server_user_id: Option<String>,
    #[serde(default)]
    server_username: String,
}

#[derive(Deserialize)]
struct LinksBody {
    #[serde(default)]
    libraries: Vec<LibraryChoice>,
    /// Which account on the server is the admin who is making this change.
    account: Option<AccountChoice>,
}

async fn set_links(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(body): Json<LinksBody>,
) -> ApiResult<Json<Value>> {
    // A link must name a library the server has now. A page that shows an old list cannot save a wrong one.
    if body.libraries.iter().any(|c| c.server_key.as_deref().is_some_and(|k| !k.is_empty())) {
        let known = state.media_servers.options(id).await?.libraries;
        for choice in &body.libraries {
            if let Some(key) = choice.server_key.as_deref().filter(|k| !k.is_empty())
                && !known.iter().any(|l| l.key == key)
            {
                return Err(crate::error::ApiError::bad_request(
                    "That library is not on this server. Reload the page and choose again.",
                ));
            }
        }
    }
    for choice in &body.libraries {
        state.catalog.library(choice.library_id)?;
        state.media_servers.link_library(id, choice.library_id, choice.server_key.as_deref())?;
    }
    if let Some(account) = &body.account {
        let chosen = account.server_user_id.as_deref().filter(|u| !u.is_empty());
        state.media_servers.link_account(id, admin.id, chosen.map(|u| (u, account.server_username.as_str())))?;
    }
    state.publish("media-servers", json!({"id": id}));
    Ok(Json(json!({"mediaServer": state.media_servers.get(id)?})))
}

/// Read played marks from every server right now.
async fn sync_now(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Value>> {
    let report = state.media_servers.sync_watched().await?;
    state.publish("titles", json!({}));
    Ok(Json(json!({"report": report})))
}

/// Where a title can be played: a link into each media server that has it.
async fn play_links(
    State(state): State<AppState>,
    user: crate::auth::User,
    axum::extract::Path(id): axum::extract::Path<i64>,
) -> ApiResult<Json<Value>> {
    crate::access::ensure_title(&state.db, &user, id)?;
    let links: Vec<Value> = state
        .media_servers
        .play_links(id)
        .await?
        .into_iter()
        .map(|(name, kind, url)| json!({"server": name, "kind": kind, "url": url}))
        .collect();
    Ok(Json(json!({"links": links})))
}
