//! Moving over from Plex, Jellyfin, Sonarr and Radarr (docs/takeover.md), part 1: the preview, the import and its
//! report. The work is a job; the other apps are only read.

use axum::extract::{Path, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use ar_takeover::{Choice, Filter, JOB_TAKEOVER, Part, Plan, Run, Runs};

use crate::AppState;
use crate::auth::Admin;
use crate::error::{ApiError, ApiResult};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/takeover", get(overview))
        .route("/takeover/preview", post(preview))
        .route("/takeover/{id}", get(run))
        .route("/takeover/{id}/lines", get(lines))
        .route("/takeover/{id}/import", post(import))
        .route("/takeover/{id}/stop", post(stop))
}

/// A run with how many lines came out each way.
fn with_counts(runs: &Runs, run: Run) -> ApiResult<Value> {
    let counts = runs.counts(run.id)?;
    let mut run = serde_json::to_value(run).unwrap_or_default();
    run["counts"] = json!(counts);
    Ok(run)
}

/// What can be read, whose marks it has, and the imports so far. The newest one comes with its numbers.
async fn overview(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Value>> {
    let runs = Runs::new(state.db.clone());
    let apps: Vec<Value> = state
        .import_sources
        .list()?
        .into_iter()
        .filter(|source| matches!(source.kind.as_str(), "sonarr" | "radarr"))
        .map(|source| json!({"id": source.id, "kind": source.kind, "name": source.name}))
        .collect();
    let people: std::collections::HashMap<i64, String> = {
        let conn = state.db.read()?;
        let mut stmt = conn.prepare("SELECT id, username FROM user")?;
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?
    };
    let servers: Vec<Value> = state
        .media_servers
        .list()?
        .into_iter()
        .filter(|server| server.enabled)
        .map(|server| {
            let mut names: Vec<&String> = server.accounts.iter().filter_map(|a| people.get(&a.user_id)).collect();
            names.sort();
            json!({"id": server.id, "kind": server.kind, "name": server.name, "people": names})
        })
        .collect();
    let list = runs.list()?;
    let newest = list.first().cloned().map(|run| with_counts(&runs, run)).transpose()?;
    Ok(Json(json!({
        "apps": apps,
        "servers": servers,
        "mediaFolder": state.catalog.libraries_root().display().to_string(),
        "run": newest,
        "runs": list,
    })))
}

async fn preview(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Json(choice): Json<Choice>,
) -> ApiResult<Json<Value>> {
    let run = Runs::new(state.db.clone()).preview(admin.id, &choice)?;
    state.jobs.enqueue(JOB_TAKEOVER, json!({"runId": run.id}), 10)?;
    tracing::info!(run = run.id, by = %admin.username, "preview of an import of files and watch marks started");
    Ok(Json(json!({"run": run})))
}

async fn run(State(state): State<AppState>, _admin: Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let runs = Runs::new(state.db.clone());
    let run = runs.get(id)?;
    Ok(Json(json!({"run": with_counts(&runs, run)?})))
}

#[derive(Deserialize)]
struct LinesQuery {
    part: Option<String>,
    plan: Option<String>,
    /// Only what was to be done and could not be.
    #[serde(default)]
    failed: bool,
    #[serde(default)]
    after: i64,
    limit: Option<i64>,
}

async fn lines(
    State(state): State<AppState>,
    _admin: Admin,
    Path(id): Path<i64>,
    Query(query): Query<LinesQuery>,
) -> ApiResult<Json<Value>> {
    let unknown = |what: &str| ApiError::bad_request(format!("There is no such {what}."));
    let part = query.part.map(|part| Part::parse(&part).ok_or_else(|| unknown("part"))).transpose()?;
    let plan = query.plan.map(|plan| Plan::parse(&plan).ok_or_else(|| unknown("plan"))).transpose()?;
    let limit = query.limit.unwrap_or(100).clamp(1, 500);
    let filter = Filter { part, plan, failed: query.failed, after: query.after, limit };
    let lines = Runs::new(state.db.clone()).lines(id, &filter)?;
    let next = (lines.len() as i64 == limit).then(|| lines.last().map(|line| line.id)).flatten();
    Ok(Json(json!({"lines": lines, "next": next})))
}

/// Carry out the newest preview, or go on with it.
async fn import(State(state): State<AppState>, Admin(admin): Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let run = Runs::new(state.db.clone()).start(id)?;
    state.jobs.enqueue(JOB_TAKEOVER, json!({"runId": run.id}), 10)?;
    tracing::info!(run = run.id, by = %admin.username, "import of files and watch marks started");
    Ok(Json(json!({"run": run})))
}

async fn stop(State(state): State<AppState>, _admin: Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"run": Runs::new(state.db.clone()).stop(id)?})))
}
