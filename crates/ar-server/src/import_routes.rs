//! Import from other apps: Sonarr, Radarr and Shoko connections, and starting an import from
//! them. The work is a job; its result is the report.

use std::collections::HashSet;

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
        .route("/import/sources", get(list).post(create))
        .route("/import/sources/test", post(test))
        .route("/import/sources/{id}", put(update).delete(remove))
        .route("/import/sources/{id}/run", post(run_app))
        .route("/import/runs", get(runs))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SourceBody {
    /// To test one that is saved: its key is used when the field is empty.
    id: Option<i64>,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    name: String,
    url: String,
    #[serde(default)]
    api_key: String,
}

async fn list(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"sources": state.import_sources.list()?})))
}

async fn test(State(state): State<AppState>, _admin: Admin, Json(body): Json<SourceBody>) -> ApiResult<Json<Value>> {
    let version = match body.id {
        Some(id) => state.import_sources.check_change(id, &body.url, &body.api_key).await?,
        None => state.import_sources.check(&body.kind, &body.url, &body.api_key).await?,
    };
    Ok(Json(json!({"version": version})))
}

/// Save a connection once the app has answered with that address and key.
async fn create(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Json(body): Json<SourceBody>,
) -> ApiResult<Json<Value>> {
    let version = state.import_sources.check(&body.kind, &body.url, &body.api_key).await?;
    let source = state.import_sources.save(None, &body.kind, &body.name, &body.url, &body.api_key)?;
    tracing::info!(kind = %source.kind, name = %source.name, %version, by = %admin.username, "import source added");
    Ok(Json(json!({"source": source, "version": version})))
}

/// Change a connection. An empty key keeps the saved one; a new key is checked first.
async fn update(
    State(state): State<AppState>,
    _admin: Admin,
    Path(id): Path<i64>,
    Json(body): Json<SourceBody>,
) -> ApiResult<Json<Value>> {
    let saved = state.import_sources.get(id)?;
    if !body.api_key.trim().is_empty() {
        let url = state.import_sources.whole_address(Some(id), &body.url)?;
        state.import_sources.check(&saved.kind, &url, &body.api_key).await?;
    }
    let source = state.import_sources.save(Some(id), &saved.kind, &body.name, &body.url, &body.api_key)?;
    Ok(Json(json!({"source": source})))
}

async fn remove(State(state): State<AppState>, _admin: Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    state.import_sources.delete(id)?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
struct RunBody {
    /// `requested`, `watched` or `added`.
    mode: String,
}

/// Import the titles of an app: as requested (what it looks out for is fetched), as watched
/// (marked as seen by the admin; nothing is fetched) or only added (nothing more is done).
async fn run_app(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(body): Json<RunBody>,
) -> ApiResult<Json<Value>> {
    let source = state.import_sources.get(id)?;
    let mode = ar_sources::ImportMode::parse(&body.mode).ok_or_else(|| {
        crate::error::ApiError::bad_request("Choose how the titles come in: as requested, as watched or only added.")
    })?;
    let job = state.jobs.enqueue(
        ar_sources::JOB_IMPORT_APP,
        json!({"sourceId": id, "userId": admin.id, "mode": body.mode}),
        5,
    )?;
    tracing::info!(?mode, "import mode");
    tracing::info!(name = %source.name, by = %admin.username, "import from an app started");
    Ok(Json(json!({"jobId": job})))
}

/// The last import of each app: its state and report.
async fn runs(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Value>> {
    type Row = (String, String, Option<String>, Option<String>, Option<i64>);
    let rows: Vec<Row> = {
        let conn = state.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT payload, state, result, error, finished_at FROM job WHERE kind = ?1 ORDER BY id DESC LIMIT 500",
        )?;
        stmt.query_map([ar_sources::JOB_IMPORT_APP], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
            .collect::<Result<_, _>>()?
    };
    let mut seen = HashSet::new();
    let mut apps = serde_json::Map::new();
    for (payload, job_state, result, error, finished_at) in rows {
        let payload: Value = serde_json::from_str(&payload).unwrap_or_default();
        let Some(key) = payload["sourceId"].as_i64() else { continue };
        if !seen.insert(key) {
            continue;
        }
        apps.insert(
            key.to_string(),
            json!({
                "state": job_state,
                "report": result.and_then(|raw| serde_json::from_str::<Value>(&raw).ok()),
                "error": error,
                "finishedAt": finished_at,
            }),
        );
    }
    Ok(Json(json!({"apps": apps})))
}
