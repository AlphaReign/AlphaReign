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
    Router::new()
        .route("/anidb/search", get(search))
        .route("/anidb/{aid}/add", post(add))
        .route("/anidb/added/{job}", get(added))
}

#[derive(Deserialize)]
struct SearchQuery {
    #[serde(default)]
    q: String,
}

/// The anime at AniDB whose names hold the words that were typed. Each says whether it is in
/// the catalogue already.
async fn search(State(state): State<AppState>, user: User, Query(query): Query<SearchQuery>) -> ApiResult<Json<Value>> {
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
        let title_id = match title_id {
            Some(id) if !crate::access::may_see_title(&state.db, &user, id)? => None,
            other => other,
        };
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
        Some(id) => {
            crate::access::ensure_library(&state.db, &user, id)?;
            state.catalog.library(id)?
        }
        None => state.catalog.default_library("anime")?.ok_or_else(|| {
            ApiError::bad_request("There is no anime library yet. Make one under Settings, Libraries.")
        })?,
    };
    crate::access::ensure_library(&state.db, &user, library.id)?;
    // Already in the catalogue, in a library this person does not see.
    if let Some(id) = state.catalog.title_id_for("anidb", &aid.to_string())? {
        crate::access::ensure_title(&state.db, &user, id)?;
    }
    if library.kind != "anime" {
        return Err(ApiError::bad_request(format!("{} is not an anime library.", library.name)));
    }
    // Said now, not after a job that could only fail.
    if let Some(why) = state.anidb.why_no_titles() {
        return Err(ApiError::bad_request(format!("Anime cannot be added from AniDB: {why}.")));
    }
    let job = state.jobs.enqueue(
        ar_sources::JOB_ADD_ANIME,
        json!({"aid": aid, "libraryId": library.id, "userId": user.id, "request": body.request}),
        10,
    )?;
    Ok(Json(json!({"jobId": job, "library": library.name})))
}

/// How an add from AniDB went: still running, added (with the title), or not added and why.
async fn added(State(state): State<AppState>, user: User, Path(job): Path<i64>) -> ApiResult<Json<Value>> {
    use ar_db::rusqlite::OptionalExtension;
    let Some(ar_jobs::JobOutcome { kind, state: job_state, result, error }) = state.jobs.get(job)? else {
        return Err(ApiError::not_found("That add was not found."));
    };
    if kind != ar_sources::JOB_ADD_ANIME {
        return Err(ApiError::not_found("That add was not found."));
    }
    if !user.is_admin() {
        let payload_raw: Option<String> =
            state.db.read()?.query_row("SELECT payload FROM job WHERE id = ?1", [job], |r| r.get(0)).optional()?;
        let payload: Value = payload_raw.and_then(|raw| serde_json::from_str(&raw).ok()).unwrap_or(Value::Null);
        let library_id = payload["libraryId"].as_i64();
        let owner_id = payload["userId"].as_i64();
        if owner_id != Some(user.id)
            && library_id.is_none_or(|lib| crate::access::ensure_library(&state.db, &user, lib).is_err())
        {
            return Err(ApiError::not_found("That add was not found."));
        }
        if let Some(lib) = library_id {
            crate::access::ensure_library(&state.db, &user, lib)?;
        }
    }
    Ok(Json(match job_state.as_str() {
        "queued" | "running" => json!({"state": "adding"}),
        "done" => match result.as_ref().and_then(|r| r["titleId"].as_i64()) {
            Some(title_id) => {
                crate::access::ensure_title(&state.db, &user, title_id)?;
                json!({"state": "added", "titleId": title_id})
            }
            None => {
                json!({"state": "failed", "reason": result.as_ref().and_then(|r| r["reason"].as_str()).unwrap_or("it was not added")})
            }
        },
        _ => json!({"state": "failed", "reason": error.unwrap_or_else(|| "the add stopped".into())}),
    }))
}
