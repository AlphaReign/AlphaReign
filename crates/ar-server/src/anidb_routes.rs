//! Searching AniDB by name, and adding an anime that was found there.

use axum::extract::{Path, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::auth::User;
use crate::error::{ApiError, ApiResult};

pub fn routes() -> Router<AppState> {
    Router::new().route("/anidb/search", get(search)).route("/anidb/{aid}/add", post(add))
}

#[derive(Deserialize)]
struct SearchQuery {
    #[serde(default)]
    q: String,
}

/// The anime at AniDB whose names hold the words that were typed. Each says whether it is in
/// the catalogue already.
async fn search(
    State(state): State<AppState>,
    _user: User,
    Query(query): Query<SearchQuery>,
) -> ApiResult<Json<Value>> {
    if query.q.trim().chars().count() < 2 {
        return Ok(Json(json!({"results": []})));
    }
    let titles = state
        .anidb_titles
        .get()
        .await
        .map_err(|error| ApiError::new(axum::http::StatusCode::BAD_GATEWAY, "upstream", format!("{error}.")))?;
    let mut results = Vec::new();
    for found in titles.search(&query.q, 12) {
        let title_id = state.catalog.title_id_for("anidb", &found.aid.to_string())?;
        results.push(json!({"aid": found.aid, "name": found.name, "english": found.english, "titleId": title_id}));
    }
    Ok(Json(json!({"results": results})))
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct AddBody {
    /// The anime library it goes to. Left out: the default one.
    library_id: Option<i64>,
    /// Ask for it as well, for the person who adds it.
    request: bool,
}

/// Add an anime found at AniDB. Reading it can take a minute, so it is a job; the person is
/// told when it is there.
async fn add(
    State(state): State<AppState>,
    user: User,
    Path(aid): Path<i64>,
    Json(body): Json<AddBody>,
) -> ApiResult<Json<Value>> {
    if aid <= 0 {
        return Err(ApiError::bad_request("That is not an anime of AniDB."));
    }
    // Adding without asking for it changes the catalogue, which is the admin's.
    if !body.request && !user.is_admin() {
        return Err(ApiError::bad_request("Request the anime; only an admin adds one without asking for it."));
    }
    let library = match body.library_id {
        Some(id) => state.catalog.library(id)?,
        None => state.catalog.default_library("anime")?.ok_or_else(|| {
            ApiError::bad_request("There is no anime library yet. Make one under Settings, Libraries.")
        })?,
    };
    if library.kind != "anime" {
        return Err(ApiError::bad_request(format!("{} is not an anime library.", library.name)));
    }
    let job = state.jobs.enqueue(
        ar_sources::JOB_ADD_ANIME,
        json!({"aid": aid, "libraryId": library.id, "userId": user.id, "request": body.request}),
        10,
    )?;
    Ok(Json(json!({"jobId": job, "library": library.name})))
}
