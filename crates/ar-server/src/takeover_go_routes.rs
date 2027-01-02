//! Moving over, parts 3 and 4 (docs/takeover.md): the Go, and when it is done. The work is a job; here it is begun,
//! paused, stopped and taken back, and looked at.

use std::collections::BTreeMap;

use axum::extract::{Path, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use ar_takeover::done::Done;
use ar_takeover::go::{Go, Goes, JOB_GO, Only, Pressed};
use ar_takeover::list::Services;

use crate::AppState;
use crate::auth::Admin;
use crate::error::ApiResult;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/takeover-go", get(overview).post(begin))
        .route("/takeover-go/check", get(check))
        .route("/takeover-go/players", get(players))
        .route("/takeover-go/{id}/titles", get(titles))
        .route("/takeover-go/{id}/pause", post(pause))
        .route("/takeover-go/{id}/resume", post(resume))
        .route("/takeover-go/{id}/stop", post(stop))
        .route("/takeover-go/{id}/undo", post(undo))
        .route("/takeover-done", get(done))
        .route("/takeover-done/may-stay", post(may_stay))
}

/// The server's own services, as the takeover uses them.
pub fn services(state: &AppState) -> Services {
    Services {
        db: state.db.clone(),
        jobs: state.jobs.clone(),
        settings: state.settings.clone(),
        catalog: state.catalog.clone(),
        lifecycle: state.lifecycle.clone(),
        importer: crate::file_import_routes::importer(state),
        indexers: state.indexers.clone(),
        rules: state.file_rules.clone(),
    }
}

fn goes(state: &AppState) -> Goes {
    Goes::new(state.db.clone())
}

fn work(state: &AppState) -> ApiResult<()> {
    state.jobs.enqueue_unique(JOB_GO, json!({}), 10)?;
    Ok(())
}

#[derive(Serialize)]
struct Waiting {
    id: i64,
    name: String,
    titles: i64,
}

/// Every Go, and how many titles of the list wait, by library.
async fn overview(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Value>> {
    let waiting: Vec<Waiting> = {
        let conn = state.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT l.id, l.name, count(*) FROM title t JOIN library l ON l.id = t.library_id
              WHERE EXISTS (SELECT 1 FROM hands_off_title h WHERE h.title_id = t.id)
                 OR EXISTS (SELECT 1 FROM hands_off_item h JOIN item i ON i.id = h.item_id WHERE i.title_id = t.id)
              GROUP BY l.id ORDER BY lower(l.name)",
        )?;
        stmt.query_map([], |r| Ok(Waiting { id: r.get(0)?, name: r.get(1)?, titles: r.get(2)? }))?
            .collect::<Result<_, _>>()?
    };
    Ok(Json(json!({"goes": goes(&state).all()?, "waiting": waiting})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Begin {
    list_id: i64,
    library_id: Option<i64>,
    title_id: Option<i64>,
    /// Apps that do not answer, and that are switched off as the person says.
    #[serde(default)]
    off: Vec<i64>,
    /// Made by the app. The same id again gives the first answer and begins nothing.
    press_id: Option<String>,
}

fn only(library: Option<i64>, title: Option<i64>) -> Only {
    match (title, library) {
        (Some(title), _) => Only::Title(title),
        (None, Some(library)) => Only::Library(library),
        (None, None) => Only::Everything,
    }
}

async fn begin(State(state): State<AppState>, Admin(admin): Admin, Json(body): Json<Begin>) -> ApiResult<Json<Value>> {
    let only = only(body.library_id, body.title_id);
    let pressed =
        Go::new(services(&state)).begin_once(body.press_id.as_deref(), admin.id, body.list_id, only, &body.off).await?;
    if let Pressed::Begun { .. } = pressed {
        work(&state)?;
    }
    Ok(Json(json!(pressed)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Check {
    list_id: i64,
    library_id: Option<i64>,
    title_id: Option<i64>,
}

/// What a Go for these titles would take and delete, and the old apps that still look after them, asked now.
async fn check(State(state): State<AppState>, _admin: Admin, Query(query): Query<Check>) -> ApiResult<Json<Value>> {
    let only = only(query.library_id, query.title_id);
    let go = Go::new(services(&state));
    Ok(Json(json!({
        "ahead": go.ahead(query.list_id, only)?,
        "apps": go.in_the_way_of(query.list_id, only, &[]).await?,
    })))
}

/// Which folder a library of Plex or Jellyfin must have, so that it finds the files again.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Folder {
    /// The library in AlphaReign and its folder.
    library: String,
    folder: String,
    /// The library there, and the folders it reads, as the server sees them. None: no library there shows it.
    theirs: Option<String>,
    reads: Vec<String>,
    /// It reads the folder already.
    fits: bool,
}

fn same_end(theirs: &str, folder: &str) -> bool {
    let parts = |path: &str| -> Vec<String> {
        path.split(['/', '\\']).filter(|part| !part.is_empty()).map(str::to_lowercase).collect()
    };
    let (theirs, ours) = (parts(theirs), parts(folder));
    !ours.is_empty() && theirs.ends_with(&ours)
}

/// For each media server, which folders it must have. The servers are asked now.
async fn players(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Value>> {
    let libraries: BTreeMap<i64, ar_catalog::Library> = {
        let taken: Vec<i64> = {
            let conn = state.db.read()?;
            // Those of the old folders, and those their files go into.
            let mut stmt = conn.prepare(
                "SELECT library_id FROM hands_off_library
                 UNION SELECT into_library FROM takeover_go_title WHERE into_library IS NOT NULL
                 UNION SELECT into_library FROM takeover_list_title WHERE into_library IS NOT NULL
                    AND list_id = (SELECT max(id) FROM takeover_list WHERE state = 'ready')",
            )?;
            stmt.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?
        };
        state.catalog.libraries()?.into_iter().filter(|l| taken.contains(&l.id)).map(|l| (l.id, l)).collect()
    };
    let mut out = Vec::new();
    for server in state.media_servers.list()?.into_iter().filter(|server| server.enabled) {
        let info = match state.media_servers.options(server.id).await {
            Ok(info) => info,
            Err(error) => {
                out.push(json!({"id": server.id, "kind": server.kind, "name": server.name, "error": error.to_string(), "folders": []}));
                continue;
            }
        };
        let folders: Vec<Folder> = libraries
            .values()
            .map(|library| {
                let linked = server.links.iter().find(|link| link.library_id == library.id);
                let theirs = info
                    .libraries
                    .iter()
                    .find(|theirs| linked.is_some_and(|link| link.server_key == theirs.key))
                    .or_else(|| {
                        info.libraries.iter().find(|theirs| theirs.folders.iter().any(|f| same_end(f, &library.folder)))
                    });
                Folder {
                    library: library.name.clone(),
                    folder: library.folder.clone(),
                    fits: theirs.is_some_and(|theirs| theirs.folders.iter().any(|f| same_end(f, &library.folder))),
                    theirs: theirs.map(|theirs| theirs.name.clone()),
                    reads: theirs.map(|theirs| theirs.folders.clone()).unwrap_or_default(),
                }
            })
            .collect();
        out.push(json!({"id": server.id, "kind": server.kind, "name": server.name, "error": null, "folders": folders}));
    }
    Ok(Json(json!({"players": out})))
}

#[derive(Deserialize)]
struct Page {
    state: Option<String>,
    #[serde(default)]
    after: i64,
    limit: Option<i64>,
}

async fn titles(
    State(state): State<AppState>,
    _admin: Admin,
    Path(id): Path<i64>,
    Query(page): Query<Page>,
) -> ApiResult<Json<Value>> {
    let limit = page.limit.unwrap_or(100).clamp(1, 500);
    let titles = goes(&state).titles(id, page.state.as_deref(), page.after, limit)?;
    let next = (titles.len() as i64 == limit).then(|| titles.last().map(|title| title.id)).flatten();
    Ok(Json(json!({"titles": titles, "next": next})))
}

async fn pause(State(state): State<AppState>, Admin(admin): Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let go = goes(&state).pause(id)?;
    tracing::info!(go = id, by = %admin.username, "the takeover is paused");
    Ok(Json(json!({"go": go})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Resume {
    #[serde(default)]
    off: Vec<i64>,
    press_id: Option<String>,
}

async fn resume(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(body): Json<Resume>,
) -> ApiResult<Json<Value>> {
    let pressed = Go::new(services(&state)).resume_once(body.press_id.as_deref(), id, &body.off).await?;
    if let Pressed::Begun { .. } = pressed {
        work(&state)?;
        tracing::info!(go = id, by = %admin.username, "the takeover goes on");
    }
    Ok(Json(json!(pressed)))
}

async fn stop(State(state): State<AppState>, Admin(admin): Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let go = goes(&state).stop(id)?;
    // What has moved already is still asked for.
    work(&state)?;
    tracing::info!(go = id, by = %admin.username, "the takeover is stopped");
    Ok(Json(json!({"go": go})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Undo {
    /// None: every title of this Go.
    title_id: Option<i64>,
}

async fn undo(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(body): Json<Undo>,
) -> ApiResult<Json<Value>> {
    let titles = goes(&state).undo(id, body.title_id)?;
    work(&state)?;
    tracing::info!(go = id, titles, by = %admin.username, "moves and renames of a takeover are undone");
    Ok(Json(json!({"titles": titles})))
}

async fn done(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Value>> {
    let services = services(&state);
    let (status, room) = tokio::task::spawn_blocking(move || {
        let room = services.importer.conversions_wait_for_room();
        (Done::new(services).status(), room)
    })
    .await
    .map_err(|error| crate::error::ApiError::bad_request(format!("It could not be looked up: {error}")))?;
    let mut out = json!(status?);
    out["waitsForRoom"] = json!(room.map_err(|error| crate::error::ApiError::internal(error.to_string()))?);
    Ok(Json(out))
}

/// What could not come in may stay as it is. Then it may be done.
#[derive(Default, Deserialize)]
struct MayStay {
    /// Only these kinds of `left`. All of them when it is left out.
    kinds: Option<Vec<String>>,
}

async fn may_stay(
    State(state): State<AppState>,
    Admin(admin): Admin,
    body: Option<Json<MayStay>>,
) -> ApiResult<Json<Value>> {
    let Json(MayStay { kinds }) = body.unwrap_or_default();
    Done::new(services(&state)).may_stay(kinds.as_deref())?;
    work(&state)?;
    tracing::info!(by = %admin.username, "what the import could not bring in may stay as it is");
    done(State(state), Admin(admin)).await
}
