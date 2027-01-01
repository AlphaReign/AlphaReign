//! Usenet servers and the download queue.

use ar_usenet::ServerInput;
use axum::extract::{Path, State};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::auth::Admin;
use crate::error::{ApiError, ApiResult};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/usenet-servers", get(list_servers).post(create_server))
        .route("/usenet-servers/test", post(test_server))
        .route("/usenet-servers/{id}", put(update_server).delete(delete_server))
        .route("/downloads", get(list_downloads))
        .route("/downloads/summary", get(downloads_summary))
        .route("/downloads/{id}/cancel", post(cancel_download))
        .route("/downloads/{id}/next", post(download_next))
        .route("/downloads/pause", post(pause_downloads))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServerBody {
    /// Set when testing a saved server, so its saved password can be used.
    id: Option<i64>,
    name: String,
    host: String,
    port: u16,
    #[serde(default = "yes")]
    tls: bool,
    #[serde(default)]
    username: String,
    /// Empty or absent keeps the saved password.
    #[serde(default)]
    password: Option<String>,
    #[serde(default = "sixteen")]
    connections: usize,
    #[serde(default)]
    priority: i64,
    #[serde(default = "yes")]
    enabled: bool,
}

fn yes() -> bool {
    true
}

fn sixteen() -> usize {
    16
}

impl ServerBody {
    fn input(self) -> (Option<i64>, ServerInput) {
        (
            self.id,
            ServerInput {
                name: self.name,
                host: self.host,
                port: self.port,
                tls: self.tls,
                username: self.username,
                password: self.password.filter(|p| !p.is_empty()),
                connections: self.connections,
                priority: self.priority,
                enabled: self.enabled,
            },
        )
    }
}

async fn list_servers(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"servers": state.usenet.servers()?})))
}

/// Connect and sign in without saving anything.
async fn test_server(
    State(state): State<AppState>,
    _admin: Admin,
    Json(body): Json<ServerBody>,
) -> ApiResult<Json<Value>> {
    let (id, input) = body.input();
    state.usenet.test_server(id, &input).await?;
    Ok(Json(json!({"ok": true})))
}

async fn create_server(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Json(body): Json<ServerBody>,
) -> ApiResult<Json<Value>> {
    let (_, input) = body.input();
    let server = state.usenet.save_server(None, &input)?;
    tracing::info!(server = %server.name, by = %admin.username, "Usenet server added");
    state.publish("usenet-servers", json!({"id": server.id}));
    Ok(Json(json!({"server": server})))
}

async fn update_server(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(body): Json<ServerBody>,
) -> ApiResult<Json<Value>> {
    let (_, input) = body.input();
    let server = state.usenet.save_server(Some(id), &input)?;
    tracing::info!(server = %server.name, by = %admin.username, "Usenet server changed");
    state.publish("usenet-servers", json!({"id": id}));
    Ok(Json(json!({"server": server})))
}

async fn delete_server(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    state.usenet.delete_server(id)?;
    tracing::info!(server = id, by = %admin.username, "Usenet server removed");
    state.publish("usenet-servers", json!({"id": id}));
    Ok(Json(json!({"ok": true})))
}

async fn list_downloads(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"downloads": current(&state)?})))
}

/// The downloads as they stand this second.
pub fn current(state: &AppState) -> ApiResult<Vec<ar_usenet::engine::Download>> {
    let mut downloads = state.usenet.downloads(100)?;
    for download in &mut downloads {
        if download.protocol == "torrent" {
            download.speed = state.torrents.speed_of(download.id);
            // The bytes of this second; the database has them only every few seconds.
            if let Some(done) = state.torrents.progress_of(download.id) {
                download.done_bytes = done.min(i64::MAX as u64) as i64;
            }
        }
    }
    Ok(downloads)
}

/// The line as a whole: how many are at each step, how many wait, and a rough time.
async fn downloads_summary(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"summary": state.usenet.queue_summary()?})))
}

/// Stop a download. Its item goes back to searching for another release.
async fn cancel_download(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    // Its page may be older than what happened: one that is over stays what it is.
    let now: Option<String> = {
        use ar_db::rusqlite::OptionalExtension;
        let db = state.db.read()?;
        db.query_row("SELECT state FROM download WHERE id = ?1", [id], |r| r.get(0)).optional()?
    };
    match now.as_deref() {
        None => return Err(ApiError::not_found("The download was not found.")),
        Some("imported" | "failed" | "cancelled") => {
            return Err(ApiError::bad_request("That download is over already."));
        }
        _ => {}
    }
    if state.protocol_of(id)? == "torrent" {
        state.torrents.cancel(id).await?;
    } else {
        state.usenet.cancel(id)?;
    }
    // A person stopping a download says nothing against its release: the next one is taken,
    // and this one stays allowed for other items.
    state.indexers.download_failed(id, "cancelled by an admin", ar_indexers::Blame::NotTheRelease)?;
    tracing::info!(download = id, by = %admin.username, "download cancelled");
    Ok(Json(json!({"ok": true})))
}

/// Put a waiting download in front of the others that wait.
async fn download_next(State(state): State<AppState>, _admin: Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let moved = state.db.write().execute(
        "UPDATE job SET priority = 90, run_at = ?1
          WHERE state = 'queued' AND kind IN ('download', 'torrent_download')
            AND json_extract(payload, '$.downloadId') = ?2",
        ar_db::rusqlite::params![ar_db::now(), id],
    )?;
    if moved == 0 {
        return Err(ApiError::bad_request("That download is not waiting any more."));
    }
    state.publish("downloads", json!({"id": id}));
    Ok(Json(json!({"ok": true})))
}

/// Job that starts the downloads again after a pause for a set time.
pub const JOB_RESUME: &str = "resume_downloads";

#[derive(serde::Deserialize)]
struct PauseBody {
    paused: bool,
    /// Pause for this many minutes, then go on. Left out, the pause lasts until it is taken away.
    #[serde(default)]
    minutes: Option<i64>,
}

/// Pause every download, for good or for a time, or let them go on.
async fn pause_downloads(
    State(state): State<AppState>,
    _admin: Admin,
    Json(body): Json<PauseBody>,
) -> ApiResult<Json<Value>> {
    // An earlier timed pause is over either way.
    state.db.write().execute("DELETE FROM job WHERE kind = ?1 AND state = 'queued'", [JOB_RESUME])?;
    state.settings.set("downloads.paused", json!(body.paused)).map_err(|e| ApiError::bad_request(e.to_string()))?;
    let until = match body.minutes.filter(|minutes| body.paused && (1..=7 * 24 * 60).contains(minutes)) {
        Some(minutes) => {
            let at = ar_db::now() + minutes * 60;
            state.jobs.enqueue_at(JOB_RESUME, json!({}), 50, at)?;
            Some(at)
        }
        None => None,
    };
    state.publish("settings", json!({}));
    Ok(Json(json!({"paused": body.paused, "until": until})))
}
