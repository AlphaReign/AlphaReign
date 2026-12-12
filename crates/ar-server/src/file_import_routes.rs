//! Files put in a title's folder by hand: what is there, with a best
//! guess for each, and the import of what the admin chose. See [`ar_import::manual`].

use axum::extract::{Path, State};
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::auth::Admin;
use crate::error::{ApiError, ApiResult};

pub fn routes() -> Router<AppState> {
    Router::new().route("/titles/{id}/import-files", get(scan).post(import))
}

fn importer(state: &AppState) -> ar_import::Importer {
    // Videos are checked with the ffprobe streaming uses: the one its setting names.
    let streaming = state.streaming.clone();
    ar_import::Importer::new(state.db.clone(), state.jobs.clone(), state.catalog.clone(), state.lifecycle.clone())
        .with_video_check(std::sync::Arc::new(move |path: std::path::PathBuf| {
            let ffprobe = streaming.ffprobe();
            Box::pin(async move { ar_import::facts::check_with(&ffprobe, &path).await })
        }))
}

fn import_error(error: ar_import::ImportError) -> ApiError {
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
