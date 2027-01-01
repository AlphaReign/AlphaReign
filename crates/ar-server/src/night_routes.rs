//! The search of the night: what it did, starting one now, and "good enough" (see docs/nightly-search.md). All of it
//! is for admins.

use axum::extract::{Path, Query, State};
use axum::routing::{get, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::auth::Admin;
use crate::error::{ApiError, ApiResult};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/night-search", get(report).post(begin))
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
