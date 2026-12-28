//! Conversion profiles, who uses them, and the versions they made (see docs/streaming/file-rules.md).
//! All of it is for admins, except the list of versions a person can choose from.

use ar_stream::conversion::ProfileInput;
use axum::extract::{Path, Query, State};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::auth::{Admin, User};
use crate::error::ApiResult;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/conversion-profiles", get(profiles).post(create_profile))
        .route("/conversion-profiles/{id}", put(update_profile).delete(delete_profile))
        .route("/conversion-profiles/{id}/go-on", post(go_on))
        .route("/conversion-profiles/{id}/waiting", delete(cancel_existing))
        .route("/libraries/{id}/versions", get(library).put(set_library).post(convert_library))
        .route("/libraries/{id}/versions/estimate", get(estimate_library))
        .route("/titles/{id}/versions", get(title).put(set_title).post(convert_title))
        .route("/titles/{id}/versions/estimate", get(estimate_title))
        .route("/versions", get(activity))
        .route("/versions/paused", put(pause))
        .route("/versions/{id}", delete(remove))
        .route("/versions/{id}/retry", post(retry))
        .route("/play/items/{id}/versions", get(to_choose_from))
}

/// How many lines of what waits or was made are shown; the counts say how many there are.
const SHOWN: i64 = 50;

fn changed(state: &AppState) {
    state.publish("versions", json!({}));
}

async fn profiles(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"profiles": state.streaming.conversion_profiles()?})))
}

async fn create_profile(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Json(body): Json<ProfileInput>,
) -> ApiResult<Json<Value>> {
    let profile = state.streaming.save_conversion_profile(None, &body)?;
    tracing::info!(profile = %profile.name, by = %admin.username, "conversion profile made");
    changed(&state);
    Ok(Json(json!({"profile": profile})))
}

async fn update_profile(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(body): Json<ProfileInput>,
) -> ApiResult<Json<Value>> {
    let profile = state.streaming.save_conversion_profile(Some(id), &body)?;
    tracing::info!(profile = %profile.name, by = %admin.username, "conversion profile changed");
    changed(&state);
    Ok(Json(json!({"profile": profile})))
}

async fn delete_profile(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    state.streaming.delete_conversion_profile(id)?;
    tracing::info!(profile = id, by = %admin.username, "conversion profile deleted");
    changed(&state);
    Ok(Json(json!({"ok": true})))
}

async fn go_on(State(state): State<AppState>, Admin(admin): Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    state.streaming.versions_go_on(id)?;
    tracing::info!(profile = id, by = %admin.username, "the rest of the versions may be made");
    changed(&state);
    Ok(Json(json!({"ok": true})))
}

async fn cancel_existing(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let cancelled = state.streaming.cancel_existing(id)?;
    tracing::info!(profile = id, cancelled, by = %admin.username, "existing files are not converted any more");
    changed(&state);
    Ok(Json(json!({"cancelled": cancelled})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LibraryProfiles {
    profile_ids: Vec<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TitleProfiles {
    /// Null: as the library does it. An empty list: not converted.
    profile_ids: Option<Vec<i64>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OneProfile {
    profile_id: i64,
}

async fn library(State(state): State<AppState>, _admin: Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"profileIds": state.streaming.library_profiles(id)?})))
}

async fn set_library(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(body): Json<LibraryProfiles>,
) -> ApiResult<Json<Value>> {
    state.streaming.set_library_profiles(id, &body.profile_ids)?;
    tracing::info!(library = id, profiles = ?body.profile_ids, by = %admin.username, "conversion profiles of a library changed");
    changed(&state);
    Ok(Json(json!({"profileIds": state.streaming.library_profiles(id)?})))
}

async fn estimate_library(
    State(state): State<AppState>,
    _admin: Admin,
    Path(id): Path<i64>,
    Query(query): Query<OneProfile>,
) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"estimate": state.streaming.estimate_existing(Some(id), None, query.profile_id).await?})))
}

async fn convert_library(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(body): Json<OneProfile>,
) -> ApiResult<Json<Value>> {
    let files = state.streaming.make_existing(Some(id), None, body.profile_id)?;
    tracing::info!(library = id, profile = body.profile_id, files, by = %admin.username, "existing files get versions");
    changed(&state);
    Ok(Json(json!({"files": files})))
}

async fn title(State(state): State<AppState>, _admin: Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let chosen = state.streaming.title_profiles(id)?;
    let versions = state.streaming.version_rows(Some(id), None, 2000)?;
    Ok(Json(json!({"own": chosen.own, "profileIds": chosen.profile_ids, "versions": versions})))
}

async fn set_title(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(body): Json<TitleProfiles>,
) -> ApiResult<Json<Value>> {
    state.streaming.set_title_profiles(id, body.profile_ids.as_deref())?;
    tracing::info!(title = id, profiles = ?body.profile_ids, by = %admin.username, "conversion profiles of a title changed");
    changed(&state);
    let chosen = state.streaming.title_profiles(id)?;
    Ok(Json(json!({"own": chosen.own, "profileIds": chosen.profile_ids})))
}

async fn estimate_title(
    State(state): State<AppState>,
    _admin: Admin,
    Path(id): Path<i64>,
    Query(query): Query<OneProfile>,
) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"estimate": state.streaming.estimate_existing(None, Some(id), query.profile_id).await?})))
}

async fn convert_title(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(body): Json<OneProfile>,
) -> ApiResult<Json<Value>> {
    let files = state.streaming.make_existing(None, Some(id), body.profile_id)?;
    tracing::info!(title = id, profile = body.profile_id, files, by = %admin.username, "existing files get versions");
    changed(&state);
    Ok(Json(json!({"files": files})))
}

/// What is made, what waits and why, and what came of the last ones.
async fn activity(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Value>> {
    let streaming = &state.streaming;
    let rows = |state: &str| streaming.version_rows(None, Some(state), SHOWN);
    let counts: serde_json::Map<String, Value> = streaming
        .version_counts()?
        .into_iter()
        .map(|(state, files, bytes)| (state, json!({"files": files, "bytes": bytes})))
        .collect();
    let to_look_at: Vec<Value> = streaming
        .profiles_to_look_at()?
        .into_iter()
        .map(|(id, name, waiting)| json!({"profileId": id, "name": name, "waiting": waiting}))
        .collect();
    let waits_for = streaming.versions_wait_for().or_else(|| streaming.versions_need_room().then_some("space"));
    Ok(Json(json!({
        "paused": state.settings.get_bool("streaming.versions_paused"),
        "waitsFor": waits_for,
        "making": rows("making")?.first(),
        "progress": streaming.making(),
        "waiting": rows("waiting")?,
        "ready": rows("ready")?,
        "left": rows("left")?,
        "failed": rows("failed")?,
        "counts": counts,
        "toLookAt": to_look_at,
    })))
}

#[derive(Deserialize)]
struct Pause {
    paused: bool,
}

async fn pause(State(state): State<AppState>, Admin(admin): Admin, Json(body): Json<Pause>) -> ApiResult<Json<Value>> {
    state
        .settings
        .set("streaming.versions_paused", json!(body.paused))
        .map_err(|e| crate::error::ApiError::bad_request(e.to_string()))?;
    tracing::info!(paused = body.paused, by = %admin.username, "making versions");
    changed(&state);
    Ok(Json(json!({"paused": body.paused})))
}

async fn remove(State(state): State<AppState>, Admin(admin): Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    state.streaming.remove_version(id)?;
    tracing::info!(version = id, by = %admin.username, "a version was removed; the original stays");
    changed(&state);
    Ok(Json(json!({"ok": true})))
}

async fn retry(State(state): State<AppState>, _admin: Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    state.streaming.retry_version(id)?;
    changed(&state);
    Ok(Json(json!({"ok": true})))
}

async fn to_choose_from(State(state): State<AppState>, user: User, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    crate::access::ensure_item(&state.db, &user, id)?;
    Ok(Json(json!({"versions": state.streaming.versions_of_item(id).await?})))
}
