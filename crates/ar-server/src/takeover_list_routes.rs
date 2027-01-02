//! Moving over, part 2 (docs/takeover.md): the list of what AlphaReign will do with the files. It is only looked at;
//! nothing here starts anything but the making of a list, which is a job.

use axum::extract::{Path, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use ar_takeover::into::Into;
use ar_takeover::list::{Choices, JOB_LIST, Lists, What};

use crate::AppState;
use crate::auth::Admin;
use crate::error::{ApiError, ApiResult};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/takeover-list", get(overview).post(begin))
        .route("/takeover-list/{id}/stop", post(stop))
        .route("/takeover-list/{id}/titles", get(titles))
        .route("/takeover-list/{id}/titles/{title}", get(files))
        .route("/takeover-list/{id}/titles/{title}/beside", get(beside))
}

/// The list to look at, and the newest one when that is being made or did not get ready.
async fn overview(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Value>> {
    let lists = Lists::new(state.db.clone());
    let all = lists.all()?;
    let list = all.iter().find(|list| list.state == "ready");
    let newest = all.first().filter(|newest| newest.state != "ready");
    let (waits, imported): (bool, bool) = state.db.read()?.query_row(
        "SELECT EXISTS (SELECT 1 FROM hands_off),
                EXISTS (SELECT 1 FROM takeover_run WHERE finished_at > ?1 AND state IN ('done', 'stopped'))",
        [list.map_or(0, |list| list.created_at)],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok(Json(json!({
        "list": list,
        "newest": newest,
        // Something came with the import and waits for its takeover.
        "waits": waits,
        // More came in since the list was made.
        "outdated": list.is_some() && imported,
    })))
}

#[derive(Deserialize)]
struct Begin {
    #[serde(default)]
    choices: Choices,
    /// Old folders, by the id of their library, and the library their files go into. Null: they stay.
    #[serde(default)]
    into: Into,
}

async fn begin(State(state): State<AppState>, Admin(admin): Admin, Json(body): Json<Begin>) -> ApiResult<Json<Value>> {
    let list = Lists::new(state.db.clone()).begin_into(admin.id, &body.choices, &body.into)?;
    state.jobs.enqueue(JOB_LIST, json!({"listId": list.id}), 10)?;
    Ok(Json(json!({"newest": list})))
}

async fn stop(State(state): State<AppState>, _admin: Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"newest": Lists::new(state.db.clone()).stop(id)?})))
}

#[derive(Deserialize)]
struct Page {
    what: Option<String>,
    #[serde(default)]
    after: i64,
    limit: Option<i64>,
}

impl Page {
    fn what(&self) -> ApiResult<Option<What>> {
        let unknown = || ApiError::bad_request("Nothing of the kind becomes of a file.".to_string());
        self.what.as_deref().map(|what| What::parse(what).ok_or_else(unknown)).transpose()
    }
}

async fn titles(
    State(state): State<AppState>,
    _admin: Admin,
    Path(id): Path<i64>,
    Query(page): Query<Page>,
) -> ApiResult<Json<Value>> {
    let limit = page.limit.unwrap_or(100).clamp(1, 500);
    let titles = Lists::new(state.db.clone()).titles(id, page.what()?, page.after, limit)?;
    let next = (titles.len() as i64 == limit).then(|| titles.last().map(|title| title.place)).flatten();
    Ok(Json(json!({"titles": titles, "next": next})))
}

/// What lies beside the files of a title: what goes along, and what stays.
async fn beside(
    State(state): State<AppState>,
    _admin: Admin,
    Path((id, title)): Path<(i64, i64)>,
) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"beside": Lists::new(state.db.clone()).beside(id, title)?})))
}

async fn files(
    State(state): State<AppState>,
    _admin: Admin,
    Path((id, title)): Path<(i64, i64)>,
    Query(page): Query<Page>,
) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"files": Lists::new(state.db.clone()).files(id, title, page.what()?)?})))
}
