//! The search of the night: what it did, starting one now, "good enough", and putting a replaced file back (see docs/nightly-search.md). All of it
//! is for admins.

use axum::extract::{Path, Query, State};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::auth::Admin;
use crate::error::{ApiError, ApiResult};
use crate::file_import_routes::{import_error, importer};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/night-search", get(report).post(begin))
        .route("/night-search/put-back", post(put_back))
        .route("/items/{id}/good-enough", put(good_enough).delete(not_good_enough))
}

#[derive(Deserialize)]
struct Which {
    /// The night to show. Left out: the latest.
    run: Option<i64>,
}

async fn report(State(state): State<AppState>, _admin: Admin, Query(which): Query<Which>) -> ApiResult<Json<Value>> {
    let nights = state.file_rules.nights()?;
    let shown = match which.run {
        Some(id) => Some(nights.iter().find(|n| n.id == id).ok_or_else(|| ApiError::not_found("No such night."))?),
        None => nights.first(),
    };
    let items = shown.map(|night| state.file_rules.night_items(night.id)).transpose()?.unwrap_or_default();
    Ok(Json(json!({
        "enabled": state.settings.get_bool("nightly.enabled"),
        "hour": state.settings.get_int("nightly.hour"),
        "run": shown.map(|night| night.id),
        "items": items,
        "kept": importer(&state).kept_files(None).map_err(import_error)?,
        "nights": nights,
    })))
}

/// Begin one now. `started` is false when one is going on already.
async fn begin(State(state): State<AppState>, Admin(admin): Admin) -> ApiResult<Json<Value>> {
    let started = state.file_rules.begin_now()?;
    if started {
        tracing::info!(by = %admin.username, "the search of the night was started by hand");
        state.publish("night_search", json!({}));
    }
    Ok(Json(json!({"started": started})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PutBack {
    /// Every kept old file of a title,
    title_id: i64,
    /// or only that of one of its items, which also takes it back.
    item_id: Option<i64>,
}

/// Put the kept old files of a title back. Nothing better is looked for then.
async fn put_back(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Json(which): Json<PutBack>,
) -> ApiResult<Json<Value>> {
    let importer = importer(&state);
    let mut files: Vec<(i64, i64)> = Vec::new();
    let mut failed: Vec<Value> = Vec::new();
    let mut undone = false;
    let kept = importer.kept_files(Some(which.title_id)).map_err(import_error)?;
    for file in kept.iter().filter(|file| which.item_id.map_or(!file.newer, |item| item == file.item_id)) {
        // It came back with another episode, whose file it is too.
        if files.iter().any(|(_, item)| *item == file.item_id) {
            continue;
        }
        match importer.put_back_kept(file.media_file_id) {
            Ok(back) => {
                undone = file.newer;
                files.extend(back);
            }
            Err(error) => failed.push(json!({"itemId": file.item_id, "why": why_not(error)})),
        }
    }
    if files.is_empty() {
        let why = failed.first().and_then(|f| f["why"].as_str()).unwrap_or("No old file is kept any more.");
        return Err(ApiError::bad_request(why));
    }
    state.file_rules.is_put_back(&files, which.item_id.is_none().then_some(which.title_id), undone)?;
    tracing::info!(title = which.title_id, files = files.len(), failed = failed.len(), by = %admin.username, "replaced files were put back");
    state.publish("titles", json!({"id": which.title_id}));
    state.publish("night_search", json!({}));
    Ok(Json(json!({"putBack": files.len(), "failed": failed, "undone": undone})))
}

fn why_not(error: ar_import::ImportError) -> String {
    match error {
        ar_import::ImportError::Watched => "Somebody is watching the file that is there. Try again later.".into(),
        other => other.to_string(),
    }
}

async fn good_enough(State(state): State<AppState>, _admin: Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    state.file_rules.set_good_enough(id, true)?;
    state.publish("night_search", json!({}));
    Ok(Json(json!({"goodEnough": true})))
}

async fn not_good_enough(State(state): State<AppState>, _admin: Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    state.file_rules.set_good_enough(id, false)?;
    state.publish("night_search", json!({}));
    Ok(Json(json!({"goodEnough": false})))
}
