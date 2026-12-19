//! What AlphaReign tells one person, and the problems people report with a file.

use ar_db::rusqlite::{OptionalExtension, params};
use axum::extract::{Path, State};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::auth::{Admin, User};
use crate::error::{ApiError, ApiResult};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/notices", get(notices))
        .route("/notices/read", post(read_notices))
        .route("/account/notify", get(own_address).put(set_address))
        .route("/account/notify/test", post(test_address))
        .route("/watchlist", get(watchlist).post(save_for_later))
        .route("/watchlist/{kind}/{tmdb_id}", axum::routing::delete(forget_saved))
        .route("/problems", get(problems).post(report))
        .route("/problems/{id}/resolve", put(resolve))
}

async fn notices(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    let (mut notices, mut unread) = state.lifecycle.notices(user.id)?;
    if !user.is_admin() {
        let mut allowed_notices = Vec::with_capacity(notices.len());
        for n in notices.drain(..) {
            let visible = match n.title_id {
                Some(tid) => crate::access::may_see_title(&state.db, &user, tid)?,
                None => true,
            };
            if visible {
                allowed_notices.push(n);
            }
        }
        notices = allowed_notices;
        let unread_titles: Vec<Option<i64>> = {
            let conn = state.db.read()?;
            let mut stmt = conn.prepare("SELECT title_id FROM notice WHERE user_id = ?1 AND read_at IS NULL")?;
            stmt.query_map([user.id], |r| r.get(0))?.collect::<Result<Vec<_>, _>>()?
        };
        let mut count = 0i64;
        for tid in unread_titles {
            let visible = match tid {
                Some(tid) => crate::access::may_see_title(&state.db, &user, tid)?,
                None => true,
            };
            if visible {
                count += 1;
            }
        }
        unread = count;
    }
    Ok(Json(json!({"notices": notices, "unread": unread})))
}

async fn read_notices(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    state.lifecycle.read_notices(user.id)?;
    Ok(Json(json!({"ok": true})))
}

fn address_of(state: &AppState, user_id: i64) -> ApiResult<Option<(String, String)>> {
    let row: Option<(Option<String>, Option<String>)> = state
        .db
        .read()?
        .query_row("SELECT notify_kind, notify_url FROM user WHERE id = ?1", [user_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    Ok(match row {
        Some((Some(kind), Some(url))) if !url.is_empty() => Some((kind, url)),
        _ => None,
    })
}

/// Where a person's messages are sent as well. The address can hold a secret, so only its host is shown.
async fn own_address(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    let address = address_of(&state, user.id)?;
    Ok(Json(json!({
        "kind": address.as_ref().map(|(kind, _)| kind),
        "host": address.as_ref().map(|(_, url)| crate::notify::host_of(url)),
    })))
}

#[derive(Deserialize)]
struct AddressBody {
    #[serde(default)]
    kind: String,
    /// Empty takes the address away.
    #[serde(default)]
    url: String,
}

async fn set_address(
    State(state): State<AppState>,
    user: User,
    Json(body): Json<AddressBody>,
) -> ApiResult<Json<Value>> {
    let url = body.url.trim();
    if url.is_empty() {
        state.db.write().execute("UPDATE user SET notify_kind = NULL, notify_url = NULL WHERE id = ?1", [user.id])?;
    } else {
        if !crate::notify::KINDS.contains(&body.kind.as_str()) {
            return Err(ApiError::bad_request(format!("The kind is one of: {}.", crate::notify::KINDS.join(", "))));
        }
        if !(url.starts_with("https://") || url.starts_with("http://")) || url.len() > 500 {
            return Err(ApiError::bad_request("The address starts with https:// or http://."));
        }
        if !user.is_admin() {
            crate::notify::validate_public_webhook_url(url).await.map_err(ApiError::bad_request)?;
        }
        state.db.write().execute(
            "UPDATE user SET notify_kind = ?1, notify_url = ?2 WHERE id = ?3",
            params![body.kind, url, user.id],
        )?;
    }
    own_address(State(state), user).await
}

async fn test_address(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    let Some((kind, url)) = address_of(&state, user.id)? else {
        return Err(ApiError::bad_request("Save an address first."));
    };
    let instance = state.settings.get_text("general.instance_name");
    let res = if user.is_admin() {
        crate::notify::send(&kind, &url, &instance, "test", "This is a test message for you from AlphaReign.").await
    } else {
        crate::notify::send_public(&kind, &url, &instance, "test", "This is a test message for you from AlphaReign.")
            .await
    };
    res.map_err(ApiError::bad_request)?;
    Ok(Json(json!({"ok": true})))
}

/// An admin sees every open report, anybody else their own (on titles they may still see).
async fn problems(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    let mut list = state.lifecycle.problems((!user.is_admin()).then_some(user.id), user.is_admin())?;
    if !user.is_admin() {
        let mut visible = Vec::with_capacity(list.len());
        for p in list.drain(..) {
            if crate::access::may_see_title(&state.db, &user, p.title_id)? {
                visible.push(p);
            }
        }
        list = visible;
    }
    Ok(Json(json!({"problems": list})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReportBody {
    item_id: i64,
    kind: String,
    #[serde(default)]
    note: String,
}

async fn report(State(state): State<AppState>, user: User, Json(body): Json<ReportBody>) -> ApiResult<Json<Value>> {
    crate::access::ensure_item(&state.db, &user, body.item_id)?;
    let problem = state.lifecycle.report_problem(user.id, body.item_id, &body.kind, &body.note)?;
    Ok(Json(json!({"problem": problem})))
}

#[derive(Deserialize)]
struct ResolveBody {
    action: String,
}

async fn resolve(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(body): Json<ResolveBody>,
) -> ApiResult<Json<Value>> {
    // "Find subtitles" for a report means the ones that are there are wrong: they go first.
    if body.action == "subtitles"
        && let Some(open) = state.lifecycle.problems(None, true)?.into_iter().find(|p| p.id == id)
    {
        let _ = state.subtitles.block_subtitles(open.item_id);
    }
    let problem = state.lifecycle.resolve_problem(id, admin.id, &body.action)?;
    Ok(Json(json!({"problem": problem})))
}

/// The titles the person saved for later, newest first, with what the catalogue knows of each.
async fn watchlist(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    // (kind, TMDB id, name, year, poster)
    type Row = (String, i64, String, Option<i64>, Option<String>);
    let rows: Vec<Row> = {
        let conn = state.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT kind, tmdb_id, name, year, poster_path FROM watchlist WHERE user_id = ?1 ORDER BY added_at DESC, id DESC",
        )?;
        stmt.query_map([user.id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
            .collect::<ar_db::rusqlite::Result<_>>()?
    };
    let titles = state.catalog.titles(None)?;
    let mut saved = Vec::with_capacity(rows.len());
    for (kind, tmdb_id, name, year, poster_path) in rows {
        let source = if kind == "movie" { "tmdb_movie" } else { "tmdb_tv" };
        let title_id = state.catalog.title_id_for(source, &tmdb_id.to_string())?;
        let title_id = match title_id {
            Some(id) if !crate::access::may_see_title(&state.db, &user, id)? => None,
            other => other,
        };
        let item_state = title_id.and_then(|id| titles.iter().find(|t| t.id == id)).and_then(|t| t.state.clone());
        saved.push(json!({
            "kind": kind, "tmdbId": tmdb_id, "name": name, "year": year, "posterPath": poster_path,
            "overview": null, "rating": null, "titleId": title_id, "state": item_state,
        }));
    }
    Ok(Json(json!({"saved": saved})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaveBody {
    kind: String,
    tmdb_id: i64,
    name: String,
    #[serde(default)]
    year: Option<i64>,
    #[serde(default)]
    poster_path: Option<String>,
}

async fn save_for_later(
    State(state): State<AppState>,
    user: User,
    Json(body): Json<SaveBody>,
) -> ApiResult<Json<Value>> {
    if !matches!(body.kind.as_str(), "movie" | "series" | "anime") || body.tmdb_id <= 0 {
        return Err(ApiError::bad_request("Only a movie, a series or an anime can be saved."));
    }
    let name: String = body.name.trim().chars().take(200).collect();
    if name.is_empty() {
        return Err(ApiError::bad_request("The title has no name."));
    }
    // A poster is a file name at TMDB and nothing else.
    let poster = body.poster_path.filter(|path| path.len() < 100 && path.starts_with('/') && !path.contains(".."));
    state.db.write().execute(
        "INSERT INTO watchlist (user_id, kind, tmdb_id, name, year, poster_path, added_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(user_id, kind, tmdb_id) DO NOTHING",
        params![user.id, body.kind, body.tmdb_id, name, body.year, poster, ar_db::now()],
    )?;
    Ok(Json(json!({"ok": true})))
}

async fn forget_saved(
    State(state): State<AppState>,
    user: User,
    Path((kind, tmdb_id)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    // A series saved as anime and one saved as series are the same title.
    let kinds: &[&str] = if kind == "movie" { &["movie"] } else { &["series", "anime"] };
    for kind in kinds {
        state.db.write().execute(
            "DELETE FROM watchlist WHERE user_id = ?1 AND kind = ?2 AND tmdb_id = ?3",
            params![user.id, kind, tmdb_id],
        )?;
    }
    Ok(Json(json!({"ok": true})))
}
