//! Files put in a title's folder by hand, or sent from the browser: what is there, with a best
//! guess for each, and the import of what the admin chose. See [`ar_import::manual`].

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::routing::{get, put};
use axum::{Json, Router};
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use crate::AppState;
use crate::auth::Admin;
use crate::error::{ApiError, ApiResult};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/titles/{id}/import-files", get(scan).post(import))
        // A video is many gigabytes: the upload has no body limit of its own; the setting is the limit.
        .route("/titles/{id}/upload", put(upload).layer(DefaultBodyLimit::disable()))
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
    Ok(Json(json!({"scan": scan, "uploadMaxGb": state.settings.get_int("import.upload_max_gb")})))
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

#[derive(Deserialize)]
struct UploadQuery {
    name: String,
}

/// Endings a file sent from the browser may have: videos and their subtitles.
const UPLOAD_ENDINGS: &[&str] = &[
    "mkv", "mp4", "m4v", "avi", "mov", "wmv", "ts", "m2ts", "webm", "mpg", "mpeg", "srt", "ass", "ssa", "sub", "idx",
    "vtt",
];

/// Receive one file from the browser into the title's folder, under its own name, a piece at a
/// time straight to disk. It arrives as "name.part" and takes its name once it is whole; a
/// broken-off upload leaves no file behind. The import itself is then done as for a copied file.
async fn upload(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Query(query): Query<UploadQuery>,
    body: Body,
) -> ApiResult<Json<Value>> {
    let name = std::path::Path::new(query.name.trim())
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.starts_with('.'))
        .ok_or_else(|| ApiError::bad_request("The file has no name."))?;
    let ending = name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default();
    if !UPLOAD_ENDINGS.contains(&ending.as_str()) {
        return Err(ApiError::bad_request(format!("{name} is not a video or a subtitle file.")));
    }
    let title = state.catalog.title(id)?;
    let library =
        state.catalog.library(title.library_id.ok_or_else(|| ApiError::bad_request("The title is in no library."))?)?;
    let folder = state.catalog.library_path(&library).join(ar_import::folder_name(&title.name, title.year));
    let target = folder.join(&name);
    if target.exists() {
        return Err(ApiError::conflict(format!("{name} is in the title's folder already.")));
    }
    let limit = state.settings.get_int("import.upload_max_gb").max(0) as u64 * 1024 * 1024 * 1024;
    tokio::fs::create_dir_all(&folder)
        .await
        .map_err(|e| ApiError::bad_request(format!("The folder {} cannot be made: {e}", folder.display())))?;
    let partial = folder.join(format!("{name}.part"));
    let mut out = tokio::fs::File::create(&partial)
        .await
        .map_err(|e| ApiError::bad_request(format!("{} cannot be written: {e}", partial.display())))?;
    let mut stream = body.into_data_stream();
    let mut written: u64 = 0;
    let outcome: Result<(), ApiError> = async {
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| ApiError::bad_request(format!("The upload broke off: {e}")))?;
            written += chunk.len() as u64;
            if limit > 0 && written > limit {
                return Err(ApiError::new(
                    axum::http::StatusCode::PAYLOAD_TOO_LARGE,
                    "too_large",
                    format!("The file is larger than the {} GB an upload may be (Settings, Import).", limit >> 30),
                ));
            }
            out.write_all(&chunk)
                .await
                .map_err(|e| ApiError::bad_request(format!("The file cannot be written: {e}")))?;
        }
        out.flush().await.map_err(|e| ApiError::bad_request(format!("The file cannot be written: {e}")))?;
        Ok(())
    }
    .await;
    drop(out);
    if let Err(error) = outcome {
        // Only the piece this upload wrote goes.
        let _ = tokio::fs::remove_file(&partial).await;
        return Err(error);
    }
    if tokio::fs::try_exists(&target).await.unwrap_or(true) {
        let _ = tokio::fs::remove_file(&partial).await;
        return Err(ApiError::conflict(format!("{name} is in the title's folder already.")));
    }
    tokio::fs::rename(&partial, &target)
        .await
        .map_err(|e| ApiError::bad_request(format!("The file cannot be named: {e}")))?;
    tracing::info!(title = id, file = %name, bytes = written, by = %admin.username, "a file was uploaded for import");
    Ok(Json(json!({"name": name, "sizeBytes": written})))
}
