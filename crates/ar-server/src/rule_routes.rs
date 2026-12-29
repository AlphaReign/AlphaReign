//! Rules for files that are not wanted, and what became of the files they met (see
//! docs/streaming/file-rules.md). All of it is for admins.

use ar_rules::{RuleError, RuleInput};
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
        .route("/file-rules", get(rules).post(create))
        .route("/file-rules/found", get(found))
        .route("/file-rules/cases", get(cases))
        .route("/file-rules/{id}", put(update).delete(remove))
        .route("/file-rules/{id}/existing", post(start_existing))
        .route("/media-files/{id}/keep", post(keep).delete(do_not_keep))
        .route("/media-files/{id}/search-another", post(search_again))
        .route("/media-files/{id}/take-shorter", post(take_shorter))
        .route("/titles/{id}/file-rules", get(title).put(set_title))
}

impl From<RuleError> for ApiError {
    fn from(e: RuleError) -> Self {
        match e {
            RuleError::Db(inner) => inner.into(),
            RuleError::Sqlite(inner) => inner.into(),
            RuleError::Indexer(inner) => inner.into(),
            RuleError::Lifecycle(inner) => inner.into(),
            RuleError::Stream(inner) => inner.into(),
            RuleError::Invalid(message) => Self::bad_request(message),
            RuleError::NotFound(what) => Self::not_found(format!("{what} was not found.")),
        }
    }
}

/// How many cases are listed.
const SHOWN: i64 = 200;

fn changed(state: &AppState) {
    state.publish("file_rules", json!({}));
}

async fn rules(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"rules": state.file_rules.rules()?})))
}

async fn create(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Json(body): Json<RuleInput>,
) -> ApiResult<Json<Value>> {
    let rule = state.file_rules.save(None, &body).await?;
    tracing::info!(rule = %rule.name, enabled = rule.enabled, by = %admin.username, "file rule made");
    changed(&state);
    Ok(Json(json!({"rule": rule})))
}

async fn update(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(body): Json<RuleInput>,
) -> ApiResult<Json<Value>> {
    let rule = state.file_rules.save(Some(id), &body).await?;
    tracing::info!(rule = %rule.name, enabled = rule.enabled, action = %rule.action, by = %admin.username, "file rule changed");
    changed(&state);
    Ok(Json(json!({"rule": rule})))
}

async fn remove(State(state): State<AppState>, Admin(admin): Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    state.file_rules.delete(id)?;
    tracing::info!(rule = id, by = %admin.username, "file rule deleted");
    changed(&state);
    Ok(Json(json!({"ok": true})))
}

/// The files that are there and that each rule would meet. Reads what is known of every file, so it does
/// not hold up the other requests.
async fn found(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Value>> {
    let rules = state.file_rules.clone();
    let found = tokio::task::spawn_blocking(move || rules.count())
        .await
        .map_err(|_| ApiError::conflict("The files could not be counted. Try again."))??;
    Ok(Json(json!({"found": found})))
}

async fn start_existing(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let rules = state.file_rules.clone();
    let started = tokio::task::spawn_blocking(move || rules.start_existing(id))
        .await
        .map_err(|_| ApiError::conflict("The files could not be taken up. Try again."))??;
    tracing::info!(rule = id, started, by = %admin.username, "a file rule takes up the files that are there");
    changed(&state);
    Ok(Json(json!({"started": started})))
}

async fn cases(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"cases": state.file_rules.cases(None, SHOWN)?})))
}

async fn title(State(state): State<AppState>, _admin: Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let on = state.file_rules.title_has_rules(id)?;
    Ok(Json(json!({"on": on, "cases": state.file_rules.cases(Some(id), 2000)?})))
}

#[derive(Deserialize)]
struct Switch {
    on: bool,
}

async fn set_title(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(body): Json<Switch>,
) -> ApiResult<Json<Value>> {
    state.file_rules.set_title_rules(id, body.on)?;
    tracing::info!(title = id, on = body.on, by = %admin.username, "the file rules of a title were switched");
    changed(&state);
    title(State(state), Admin(admin), Path(id)).await
}

async fn keep(State(state): State<AppState>, Admin(admin): Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    state.file_rules.keep(id)?;
    tracing::info!(file = id, by = %admin.username, "a file is kept whatever the rules say");
    changed(&state);
    Ok(Json(json!({"ok": true})))
}

async fn do_not_keep(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    state.file_rules.do_not_keep(id)?;
    tracing::info!(file = id, by = %admin.username, "the rules hold for a file again");
    changed(&state);
    Ok(Json(json!({"ok": true})))
}

async fn take_shorter(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let episodes = state.file_rules.take_shorter(id)?;
    tracing::info!(file = id, episodes, by = %admin.username, "a shorter release is taken by hand");
    changed(&state);
    Ok(Json(json!({"files": episodes})))
}

async fn search_again(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    state.file_rules.search_again(id)?;
    tracing::info!(file = id, by = %admin.username, "another release is searched for again");
    changed(&state);
    Ok(Json(json!({"ok": true})))
}
