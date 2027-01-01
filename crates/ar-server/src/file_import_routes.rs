//! Files put in a title's folder by hand: what is there, with a best guess for each, and the
//! import of what the admin chose (see [`ar_import::manual`]). And renaming a title or a whole
//! library to the current naming, with a preview first (see [`ar_import::rename`]).

use axum::extract::{Path, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::auth::Admin;
use crate::error::{ApiError, ApiResult};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/titles/{id}/import-files", get(scan).post(import))
        .route("/titles/{id}/import-folders", post(make_folders))
        .route("/titles/{id}/rename", get(rename_preview).post(rename_title))
        .route("/libraries/{id}/rename", get(rename_library_preview).post(rename_library))
}

pub(crate) fn importer(state: &AppState) -> ar_import::Importer {
    // Videos are checked and read with the ffmpeg/ffprobe streaming uses: the one its setting names.
    let s1 = state.streaming.clone();
    let s2 = state.streaming.clone();
    ar_import::Importer::new(state.db.clone(), state.jobs.clone(), state.catalog.clone(), state.lifecycle.clone())
        .with_tools(move || s1.ffmpeg(), move || s2.ffprobe())
}

pub(crate) fn import_error(error: ar_import::ImportError) -> ApiError {
    match error {
        ar_import::ImportError::NotFound(what) => ApiError::not_found(format!("{what} was not found.")),
        ar_import::ImportError::Catalog(error) => error.into(),
        other => ApiError::bad_request(other.to_string()),
    }
}

/// The videos in the title's folders that AlphaReign does not know, each with a best guess.
async fn scan(State(state): State<AppState>, _admin: Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let scan = importer(&state).manual_scan(id).await.map_err(import_error)?;
    Ok(Json(json!({"scan": scan})))
}

/// Make the title's folder and its season folders, under the names files get, to put files in.
async fn make_folders(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let (made, folders) = importer(&state).make_title_folders(id, Some(admin.id)).map_err(import_error)?;
    if made > 0 {
        tracing::info!(title = id, made, folder = %folders.path, by = %admin.username, "folders made for files put in by hand");
        state.publish("titles", json!({"id": id}));
    }
    Ok(Json(json!({"made": made, "titleFolders": folders})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImportBody {
    files: Vec<ar_import::manual::ManualChoice>,
    /// Stop the downloads on their way for the episodes these files are for.
    #[serde(default)]
    stop_downloads: bool,
}

/// Import the files as chosen. Each file goes on its own; the answer says how each went.
async fn import(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(body): Json<ImportBody>,
) -> ApiResult<Json<Value>> {
    let outcomes = importer(&state)
        .manual_import(id, &body.files, body.stop_downloads, Some(admin.id))
        .await
        .map_err(import_error)?;
    // The episodes have their files: their downloads are stopped. Not the release's fault.
    for download in outcomes.iter().flat_map(|o| o.stop_downloads.iter().copied()) {
        let stopped = if state.protocol_of(download)? == "torrent" {
            state.torrents.cancel(download).await.map_err(ApiError::from)
        } else {
            state.usenet.cancel(download).map_err(ApiError::from)
        };
        if let Err(error) = stopped {
            tracing::warn!(download, error = %error.message, "a download could not be stopped after an import by hand");
        }
        state.indexers.download_failed(download, "a file was imported by hand", ar_indexers::Blame::NotTheRelease)?;
    }
    let imported = outcomes.iter().filter(|o| o.imported).count();
    tracing::info!(title = id, imported, of = outcomes.len(), by = %admin.username, "files imported by hand");
    state.publish("titles", json!({"id": id}));
    Ok(Json(json!({"outcomes": outcomes})))
}

/// What renaming the title's folder and files to the current naming would do. Nothing moves.
async fn rename_preview(State(state): State<AppState>, _admin: Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"plan": importer(&state).rename_plan(id).map_err(import_error)?})))
}

/// Rename the title's folder and files to the current naming now; what was done and skipped.
async fn rename_title(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let report = importer(&state).rename_apply(id).map_err(import_error)?;
    tracing::info!(title = id, done = report.done.len(), skipped = report.skipped.len(), by = %admin.username, "renamed to the current naming");
    state.publish("titles", json!({"id": id}));
    Ok(Json(json!({"report": report})))
}

/// The titles of a library whose folder or files renaming would change, each with its plan.
async fn rename_library_preview(
    State(state): State<AppState>,
    _admin: Admin,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    state.catalog.library(id)?;
    Ok(Json(json!({"plans": importer(&state).rename_plans_of_library(id).map_err(import_error)?})))
}

/// Rename every title of a library to the current naming, one title after another.
async fn rename_library(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    state.catalog.library(id)?;
    let importer = importer(&state);
    let (mut done, mut skipped) = (Vec::new(), Vec::new());
    for plan in importer.rename_plans_of_library(id).map_err(import_error)? {
        let report = importer.rename_apply(plan.title_id).map_err(import_error)?;
        done.extend(report.done);
        skipped.extend(report.skipped);
    }
    tracing::info!(library = id, done = done.len(), skipped = skipped.len(), by = %admin.username, "a library renamed to the current naming");
    state.publish("titles", json!({}));
    Ok(Json(json!({"report": {"done": done, "skipped": skipped}})))
}
