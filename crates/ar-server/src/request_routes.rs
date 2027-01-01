//! Requests, history and the Home summary.

use axum::extract::{Path, Query, State};
use axum::routing::{delete, get};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::auth::{Admin, User};
use crate::error::{ApiError, ApiResult};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/requests", get(list_requests).post(create_request))
        .route("/requests/{id}", delete(cancel_request).put(set_keep_ahead))
        .route("/requests/{id}/scope", axum::routing::put(set_scope))
        .route("/titles/{id}/requests", delete(cancel_title_requests))
        .route("/titles/{id}/follow", get(follow_state).put(set_follow))
        .route("/titles/{id}/watched", get(watched_items).put(mark_watched_many))
        .route("/items/{id}/watched", axum::routing::post(mark_watched).delete(mark_unwatched))
        .route("/history", get(history))
        .route("/requests/pending", get(pending_requests))
        .route("/requests/{id}/approve", axum::routing::post(approve_request))
        .route("/requests/{id}/decline", axum::routing::post(decline_request))
        .route("/home", get(home))
        .route("/calendar", get(calendar))
        .route("/calendar/feed", get(calendar_feed_address))
        .route("/calendar/feed/{token}", get(calendar_feed))
        .route("/missing", get(missing))
        .route("/items/{id}/subtitles", axum::routing::post(find_subtitles))
        .route("/items/{id}/subtitles/wrong", axum::routing::post(wrong_subtitles))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NewRequest {
    /// A title already in the catalogue.
    title_id: Option<i64>,
    /// Or a movie or series at TMDB, which is added to the catalogue first.
    tmdb_id: Option<i64>,
    /// `movie` (the default) or `series`, for `tmdb_id`.
    kind: Option<String>,
    library_id: Option<i64>,
    /// For an artist: the albums that are asked for. For a series: only these episodes.
    #[serde(default)]
    item_ids: Vec<i64>,
    /// For a series: only some seasons, only new episodes, or the specials as well.
    #[serde(default)]
    scope: Option<ar_lifecycle::RequestScope>,
}

async fn create_request(
    State(state): State<AppState>,
    user: User,
    Json(body): Json<NewRequest>,
) -> ApiResult<Json<Value>> {
    let title_id = match (body.title_id, body.tmdb_id) {
        (Some(id), _) => {
            crate::access::ensure_title(&state.db, &user, id)?;
            id
        }
        (None, Some(tmdb_id)) => {
            crate::catalog_routes::add_from_tmdb(&state, &user, tmdb_id, body.kind.as_deref(), body.library_id).await?
        }
        (None, None) => return Err(ApiError::bad_request("Say which title to request.")),
    };
    let kind = state.catalog.title(title_id)?.kind;
    let request = if kind == "artist" {
        state.lifecycle.request_albums(user.id, user.is_admin(), title_id, &body.item_ids)?
    } else if kind == "series" && !body.item_ids.is_empty() {
        state.lifecycle.request_episodes(user.id, user.is_admin(), title_id, &body.item_ids)?
    } else {
        state.lifecycle.request_title_scoped(user.id, user.is_admin(), title_id, body.scope.as_ref())?
    };
    tracing::info!(title = %request.title_name, by = %user.username, "title requested");
    state.publish("titles", json!({"id": title_id}));
    state.publish("requests", json!({"id": request.id}));
    Ok(Json(json!({"request": request})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KeepAheadBody {
    /// Absent or null goes back to the library's number.
    keep_ahead: Option<i64>,
}

/// The items of a title the person has watched.
async fn watched_items(State(state): State<AppState>, user: User, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    crate::access::ensure_title(&state.db, &user, id)?;
    Ok(Json(json!({"itemIds": state.lifecycle.watched_items(user.id, id)?})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WatchedBody {
    item_ids: Vec<i64>,
    watched: bool,
}

/// Mark many items of a title as watched or as not watched by the person, in one go.
async fn mark_watched_many(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<i64>,
    Json(body): Json<WatchedBody>,
) -> ApiResult<Json<Value>> {
    crate::access::ensure_title(&state.db, &user, id)?;
    let changed = state.lifecycle.mark_watched_many(user.id, id, &body.item_ids, body.watched)?;
    state.publish("titles", json!({"id": id}));
    Ok(Json(json!({"changed": changed, "itemIds": state.lifecycle.watched_items(user.id, id)?})))
}

/// Whether an artist is followed, and by whom.
async fn follow_state(State(state): State<AppState>, user: User, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    crate::access::ensure_title(&state.db, &user, id)?;
    let follower = state.lifecycle.follower(id)?;
    Ok(Json(json!({
        "following": follower.as_ref().is_some_and(|(who, _)| *who == user.id),
        "by": follower.map(|(_, name)| name),
    })))
}

#[derive(Deserialize)]
struct FollowBody {
    follow: bool,
}

/// Follow an artist, or stop following: new albums are then requested for the person.
async fn set_follow(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<i64>,
    Json(body): Json<FollowBody>,
) -> ApiResult<Json<Value>> {
    crate::access::ensure_title(&state.db, &user, id)?;
    // Somebody else's following is theirs to stop, or the admin's.
    if let Some((who, name)) = state.lifecycle.follower(id)?
        && who != user.id
        && !user.is_admin()
    {
        return Err(ApiError::bad_request(format!("{name} follows this artist already.")));
    }
    state.lifecycle.set_follow(user.id, id, body.follow)?;
    follow_state(State(state), user, Path(id)).await
}

/// Change what a series request asks for.
async fn set_scope(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<i64>,
    Json(body): Json<ar_lifecycle::RequestScope>,
) -> ApiResult<Json<Value>> {
    crate::access::ensure_title(&state.db, &user, state.lifecycle.request(id)?.title_id)?;
    let request = state.lifecycle.set_scope(user.id, user.is_admin(), id, &body)?;
    state.publish("requests", json!({"id": id}));
    state.publish("titles", json!({}));
    Ok(Json(json!({"request": request})))
}

/// Change how many episodes a series request keeps ahead.
async fn set_keep_ahead(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<i64>,
    Json(body): Json<KeepAheadBody>,
) -> ApiResult<Json<Value>> {
    crate::access::ensure_title(&state.db, &user, state.lifecycle.request(id)?.title_id)?;
    state.lifecycle.set_keep_ahead(user.id, user.is_admin(), id, body.keep_ahead)?;
    state.publish("requests", json!({"id": id}));
    state.publish("titles", json!({}));
    Ok(Json(json!({"request": state.lifecycle.request(id)?})))
}

#[derive(Deserialize)]
struct ListQuery {
    #[serde(default)]
    all: bool,
}

/// The caller's active requests. An admin can ask for everyone's with `?all=true`.
async fn list_requests(
    State(state): State<AppState>,
    user: User,
    Query(query): Query<ListQuery>,
) -> ApiResult<Json<Value>> {
    use ar_db::rusqlite::OptionalExtension;
    let scope = if query.all && user.is_admin() { None } else { Some(user.id) };
    let mut requests = state.lifecycle.requests(scope)?;
    if !user.is_admin() {
        let mut visible = Vec::with_capacity(requests.len());
        for r in requests.drain(..) {
            if crate::access::may_see_title(&state.db, &user, r.title_id)? {
                visible.push(r);
            }
        }
        requests = visible;
    }
    let own_limit: Option<i64> = state
        .db
        .read()?
        .query_row("SELECT title_limit FROM user WHERE id = ?1", [user.id], |r| r.get(0))
        .optional()?
        .flatten();
    let active_title_limit = own_limit.unwrap_or_else(|| state.settings.get_int("requests.active_title_limit"));
    Ok(Json(json!({
        "requests": requests,
        "activeJitTitles": state.lifecycle.active_jit_titles(user.id)?,
        "activeTitleLimit": active_title_limit,
    })))
}

async fn cancel_request(State(state): State<AppState>, user: User, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    state.lifecycle.cancel_request(user.id, user.is_admin(), id)?;
    state.publish("requests", json!({"id": id}));
    state.publish("titles", json!({}));
    Ok(Json(json!({"ok": true})))
}

/// Take back the open requests on a title: an admin's call takes back everyone's, anyone
/// else's only their own. Files that are there stay.
async fn cancel_title_requests(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    crate::access::ensure_title(&state.db, &user, id)?;
    let cancelled = state.lifecycle.cancel_title_requests(user.id, user.is_admin(), id)?;
    if cancelled > 0 {
        state.publish("requests", json!({"titleId": id}));
        state.publish("titles", json!({}));
    }
    Ok(Json(json!({"cancelled": cancelled})))
}

/// Mark an item as watched by the caller, as if a media server had reported it.
/// For viewing that happened somewhere AlphaReign cannot see.
async fn mark_watched(State(state): State<AppState>, user: User, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    crate::access::ensure_item(&state.db, &user, id)?;
    state.lifecycle.record_watched(user.id, id, ar_db::now(), None)?;
    state.publish("titles", json!({}));
    Ok(Json(json!({"ok": true})))
}

async fn mark_unwatched(State(state): State<AppState>, user: User, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    crate::access::ensure_item(&state.db, &user, id)?;
    state.lifecycle.record_unwatched(user.id, id)?;
    state.publish("titles", json!({}));
    Ok(Json(json!({"ok": true})))
}

async fn history(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"history": state.lifecycle.history(200)?})))
}

/// What the caller asked for, split by where it stands.
/// The requests that wait for an admin: all of them for an admin, a user's own otherwise.
async fn pending_requests(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    let list = state.lifecycle.pending_requests(if user.is_admin() { None } else { Some(user.id) })?;
    // The poster and the year make the list readable without opening each title.
    let mut requests = Vec::with_capacity(list.len());
    for request in list {
        if !user.is_admin() && !crate::access::may_see_title(&state.db, &user, request.title_id)? {
            continue;
        }
        let title = state.catalog.title(request.title_id)?;
        // Which episodes, when it is not for the whole series.
        let episodes: Option<Vec<String>> = request.only_items.then(|| {
            let asked = title.items.iter().filter(|i| request.item_ids.contains(&i.id));
            asked
                .map(|i| format!("S{:02}E{:02}", i.season_number.unwrap_or(0), i.episode_number.unwrap_or(0)))
                .collect()
        });
        requests.push(json!({
            "episodes": episodes,
            "id": request.id,
            "userId": request.user_id,
            "username": request.username,
            "titleId": title.id,
            "titleName": title.name,
            "year": title.year,
            "kind": title.kind,
            "posterPath": title.poster_path,
            "createdAt": request.created_at,
        }));
    }
    Ok(Json(json!({"requests": requests})))
}

async fn approve_request(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let request = state.lifecycle.approve_request(id, admin.id)?;
    tracing::info!(title = %request.title_name, of = %request.username, by = %admin.username, "request allowed");
    state.publish("requests", json!({"id": id}));
    state.publish("titles", json!({"id": request.title_id}));
    Ok(Json(json!({"request": request})))
}

async fn decline_request(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    state.lifecycle.decline_request(id, admin.id)?;
    tracing::info!(request = id, by = %admin.username, "request turned down");
    state.publish("requests", json!({"id": id}));
    Ok(Json(json!({"ok": true})))
}

/// The path of the calendar as a feed that a phone or desktop calendar can follow, with a
/// person's own key: their id and a hash of it with the server's key, so
/// the feed knows whose libraries to show.
fn feed_key(state: &AppState, user_id: i64) -> ApiResult<String> {
    use sha2::{Digest, Sha256};
    let secret = crate::media_server_routes::internal_token(state, "internal.calendar_token")?;
    let hash = hex::encode(Sha256::digest(format!("{secret}:{user_id}").as_bytes()));
    Ok(format!("{user_id}-{}", &hash[..32]))
}

async fn calendar_feed_address(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    let token = feed_key(&state, user.id)?;
    Ok(Json(json!({"path": format!("/api/v1/calendar/feed/{token}")})))
}

/// The requested titles' episodes and movies, a month back and three ahead, in the iCalendar
/// form. A calendar app cannot sign in, so the address itself holds a key: a person's own (only
/// their libraries), or the server's older shared one (all libraries, for addresses given out
/// before).
async fn calendar_feed(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> ApiResult<axum::response::Response> {
    use axum::response::IntoResponse;
    let token = token.trim_end_matches(".ics");
    let shared = crate::media_server_routes::internal_token(&state, "internal.calendar_token")?;
    let allowed = if crate::auth::constant_time_eq(token, &shared) {
        None
    } else {
        let user_id: i64 = token.split('-').next().and_then(|id| id.parse().ok()).ok_or_else(ApiError::unauthorized)?;
        if !crate::auth::constant_time_eq(token, &feed_key(&state, user_id)?) {
            return Err(ApiError::unauthorized());
        }
        let user = crate::auth::user_by_id(&state.db, user_id)?.ok_or_else(ApiError::unauthorized)?;
        crate::access::libraries_of(&state.db, &user)?
    };
    let (from, to) = (ar_catalog::date_at(ar_db::now() - 30 * 86_400), ar_catalog::date_at(ar_db::now() + 90 * 86_400));
    // (day, item id, title, season, episode, episode name)
    type Row = (String, i64, String, Option<i64>, Option<i64>, Option<String>);
    let rows: Vec<Row> = {
        let conn = state.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT i.air_date, i.id, t.name, i.season_number, i.episode_number, i.name, t.library_id
               FROM item i JOIN title t ON t.id = i.title_id
              WHERE i.kind = 'episode' AND i.season_number > 0 AND i.air_date BETWEEN ?1 AND ?2
                AND EXISTS(SELECT 1 FROM request r WHERE r.title_id = t.id AND r.state = 'active')
             UNION ALL
             SELECT substr(t.release_date, 1, 10), i.id, t.name, NULL, NULL, NULL, t.library_id
               FROM title t JOIN item i ON i.title_id = t.id
              WHERE t.kind = 'movie' AND substr(t.release_date, 1, 10) BETWEEN ?1 AND ?2
                AND EXISTS(SELECT 1 FROM request r WHERE r.title_id = t.id AND r.state = 'active')
              ORDER BY 1 LIMIT 2000",
        )?;
        stmt.query_map(ar_db::rusqlite::params![from, to], |r| {
            Ok(((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?), r.get::<_, Option<i64>>(6)?))
        })?
        .filter(|row| match (&allowed, row) {
            (Some(allowed), Ok((_, Some(library)))) => allowed.contains(library),
            (Some(_), Ok((_, None))) => false,
            _ => true,
        })
        .map(|row| row.map(|(entry, _)| entry))
        .collect::<Result<_, _>>()?
    };
    // Text in a calendar file has its commas, semicolons and backslashes marked, and no line breaks.
    let plain =
        |text: &str| text.replace('\\', "\\\\").replace(',', "\\,").replace(';', "\\;").replace(['\r', '\n'], " ");
    let mut feed = String::from(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//AlphaReign//Calendar//EN\r\nX-WR-CALNAME:AlphaReign\r\n",
    );
    for (date, item_id, title, season, episode, name) in rows {
        // A day without an end is an event of that whole day.
        let day = date.replace('-', "");
        if day.len() != 8 || !day.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let summary = match (season, episode) {
            (Some(season), Some(episode)) => {
                let name = name.filter(|n| !n.is_empty()).map(|n| format!(" {n}")).unwrap_or_default();
                format!("{title} S{season:02}E{episode:02}{name}")
            }
            _ => title,
        };
        feed.push_str(&format!(
            "BEGIN:VEVENT\r\nUID:alphareign-item-{item_id}@alphareign\r\nDTSTAMP:{day}T000000Z\r\nDTSTART;VALUE=DATE:{day}\r\nSUMMARY:{}\r\nEND:VEVENT\r\n",
            plain(&summary)
        ));
    }
    feed.push_str("END:VCALENDAR\r\n");
    Ok(([(axum::http::header::CONTENT_TYPE, "text/calendar; charset=utf-8")], feed).into_response())
}

/// Look for the subtitles of one item now.
async fn find_subtitles(State(state): State<AppState>, _admin: Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    state.lifecycle.item_state(id)?;
    if !state.subtitles.is_configured() {
        return Err(ApiError::conflict("Subtitles are switched off or not filled in. See Settings, Subtitles."));
    }
    let job = state.jobs.enqueue(ar_subtitles::JOB_SUBTITLES, json!({"itemId": id}), 20).map_err(ApiError::from)?;
    Ok(Json(json!({"jobId": job})))
}

/// The subtitles AlphaReign fetched for an item are wrong: delete them, never take those again, and look for others.
async fn wrong_subtitles(State(state): State<AppState>, _admin: Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    state.lifecycle.item_state(id)?;
    if let Some(why) = ar_db::hands_off::reason_for_item(&*state.db.read()?, id)? {
        return Err(ApiError::bad_request(why));
    }
    let removed = state.subtitles.block_subtitles(id).map_err(|e| ApiError::bad_request(e.to_string()))?;
    if state.subtitles.is_configured() {
        state.jobs.enqueue(ar_subtitles::JOB_SUBTITLES, json!({"itemId": id}), 20).map_err(ApiError::from)?;
    }
    Ok(Json(json!({"removed": removed})))
}

/// Everything AlphaReign is looking for and does not have: items that wait for a release or for which
/// none was found. The longest wait comes first.
async fn missing(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Value>> {
    let conn = state.db.read()?;
    let mut stmt = conn.prepare(
        "SELECT i.id, i.kind, i.season_number, i.episode_number, i.name, i.state, i.state_detail, i.state_changed_at,
                t.id, t.name, t.poster_path
           FROM item i JOIN title t ON t.id = i.title_id
          WHERE i.state IN ('wanted', 'unavailable') AND NOT EXISTS (SELECT 1 FROM hands_off h WHERE h.item_id = i.id)
          ORDER BY i.state_changed_at LIMIT 500",
    )?;
    let items: Vec<Value> = stmt
        .query_map([], |r| {
            Ok(json!({
                "itemId": r.get::<_, i64>(0)?,
                "kind": r.get::<_, String>(1)?,
                "season": r.get::<_, Option<i64>>(2)?,
                "episode": r.get::<_, Option<i64>>(3)?,
                "name": r.get::<_, Option<String>>(4)?,
                "state": r.get::<_, String>(5)?,
                "detail": r.get::<_, Option<String>>(6)?,
                "since": r.get::<_, i64>(7)?,
                "titleId": r.get::<_, i64>(8)?,
                "titleName": r.get::<_, String>(9)?,
                "posterPath": r.get::<_, Option<String>>(10)?,
            }))
        })?
        .collect::<Result<_, _>>()?;
    Ok(Json(json!({"items": items})))
}

#[derive(Deserialize)]
struct CalendarQuery {
    /// The first and the last day, as `YYYY-MM-DD`. Without them: a week back and four weeks ahead.
    from: Option<String>,
    to: Option<String>,
}

/// What airs or comes out in a span of days, among the titles in the catalogue: episodes by
/// their air date and movies by their release date, in order of the date.
async fn calendar(
    State(state): State<AppState>,
    user: User,
    axum::extract::Query(query): axum::extract::Query<CalendarQuery>,
) -> ApiResult<Json<Value>> {
    let is_date = |text: &str| text.len() == 10 && text.bytes().all(|b| b.is_ascii_digit() || b == b'-');
    let from = query.from.filter(|d| is_date(d)).unwrap_or_else(|| ar_catalog::date_at(ar_db::now() - 7 * 86_400));
    let to = query.to.filter(|d| is_date(d)).unwrap_or_else(|| ar_catalog::date_at(ar_db::now() + 28 * 86_400));
    let allowed = crate::access::libraries_of(&state.db, &user)?;
    let conn = state.db.read()?;
    let mut stmt = conn.prepare(
        "SELECT i.air_date, t.id, t.name, t.poster_path, t.kind, i.id, i.season_number, i.episode_number, i.name, i.state,
                EXISTS(SELECT 1 FROM request r WHERE r.title_id = t.id AND r.state = 'active'), t.library_id
           FROM item i JOIN title t ON t.id = i.title_id
          WHERE i.kind = 'episode' AND i.season_number > 0 AND i.air_date BETWEEN ?1 AND ?2
         UNION ALL
         SELECT substr(t.release_date, 1, 10), t.id, t.name, t.poster_path, t.kind, i.id, NULL, NULL, NULL, i.state,
                EXISTS(SELECT 1 FROM request r WHERE r.title_id = t.id AND r.state = 'active'), t.library_id
           FROM title t JOIN item i ON i.title_id = t.id
          WHERE t.kind = 'movie' AND substr(t.release_date, 1, 10) BETWEEN ?1 AND ?2
          ORDER BY 1, 3, 7, 8 LIMIT 1000",
    )?;
    let entries: Vec<Value> = stmt
        .query_map(ar_db::rusqlite::params![from, to], |r| {
            Ok((
                json!({
                    "date": r.get::<_, String>(0)?,
                    "titleId": r.get::<_, i64>(1)?,
                    "titleName": r.get::<_, String>(2)?,
                    "posterPath": r.get::<_, Option<String>>(3)?,
                    "kind": r.get::<_, String>(4)?,
                    "itemId": r.get::<_, i64>(5)?,
                    "season": r.get::<_, Option<i64>>(6)?,
                    "episode": r.get::<_, Option<i64>>(7)?,
                    "episodeName": r.get::<_, Option<String>>(8)?,
                    "state": r.get::<_, String>(9)?,
                    "requested": r.get::<_, bool>(10)?,
                }),
                r.get::<_, Option<i64>>(11)?,
            ))
        })?
        .filter(|row| match (&allowed, row) {
            // Only titles of libraries this person may see.
            (Some(allowed), Ok((_, Some(library)))) => allowed.contains(library),
            (Some(_), Ok((_, None))) => false,
            _ => true,
        })
        .map(|row| row.map(|(entry, _)| entry))
        .collect::<Result<_, _>>()?;
    Ok(Json(json!({"from": from, "to": to, "today": ar_catalog::today(), "entries": entries})))
}

#[derive(Deserialize)]
struct HomeQuery {
    /// One library to show (a left-out one too); absent or 0: all libraries.
    library: Option<i64>,
}

async fn home(State(state): State<AppState>, user: User, Query(q): Query<HomeQuery>) -> ApiResult<Json<Value>> {
    // Only libraries this person may see; with none chosen, not the ones they leave out of "All
    // libraries"; with one chosen, only that one.
    let allowed = crate::access::libraries_of(&state.db, &user)?;
    let hidden = crate::access::hidden_libraries(&state.db, user.id)?;
    let only = q.library.filter(|id| *id > 0);
    if let Some(id) = only {
        crate::access::ensure_library(&state.db, &user, id)?;
    }
    let shown = |library: Option<i64>| match only {
        Some(only) => library == Some(only),
        None => match &allowed {
            Some(allowed) => library.is_some_and(|l| allowed.contains(&l) && !hidden.contains(&l)),
            None => library.is_none_or(|l| !hidden.contains(&l)),
        },
    };
    let (mut ready, mut arriving, mut unavailable) = (vec![], vec![], vec![]);
    for request in state.lifecycle.requests(Some(user.id))? {
        let title = state.catalog.title(request.title_id)?;
        if !shown(title.library_id) {
            continue;
        }
        // A series is summarised by what matters most to its requester right now.
        let rank = |state: &str| match state {
            "on_disk" => 0,
            "downloading" => 1,
            "wanted" => 2,
            "unavailable" => 3,
            "watched" => 4,
            _ => 5,
        };
        let item_state = title
            .items
            .iter()
            .filter(|i| request.item_ids.contains(&i.id))
            .map(|i| i.state.as_str())
            .min_by_key(|state| rank(state))
            .unwrap_or("not_on_disk")
            .to_string();
        let episodes_ready =
            title.items.iter().filter(|i| request.item_ids.contains(&i.id) && i.state == "on_disk").count();
        let entry = json!({
            "requestId": request.id,
            "titleId": title.id,
            "name": title.name,
            "year": title.year,
            "posterPath": title.poster_path,
            "state": item_state,
            "kind": title.kind,
            "episodesReady": episodes_ready,
        });
        match item_state.as_str() {
            "on_disk" | "watched" => ready.push(entry),
            "unavailable" => unavailable.push(entry),
            _ => arriving.push(entry),
        }
    }
    let libraries = state.catalog.libraries()?;
    // What came in lately, for everyone: the titles with the newest files that are still there.
    let recent: Vec<Value> = {
        let conn = state.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT t.id, t.name, t.year, t.poster_path, t.kind, max(f.added_at), count(DISTINCT f.item_id), t.library_id
               FROM media_file f JOIN item i ON i.id = f.item_id JOIN title t ON t.id = i.title_id
              WHERE f.deleted_at IS NULL AND f.added_at > unixepoch() - 30 * 86400
              GROUP BY t.id ORDER BY max(f.added_at) DESC LIMIT 60",
        )?;
        stmt.query_map([], |r| {
            Ok((
                json!({
                    "titleId": r.get::<_, i64>(0)?,
                    "name": r.get::<_, String>(1)?,
                    "year": r.get::<_, Option<i64>>(2)?,
                    "posterPath": r.get::<_, Option<String>>(3)?,
                    "kind": r.get::<_, String>(4)?,
                    "addedAt": r.get::<_, i64>(5)?,
                    "items": r.get::<_, i64>(6)?,
                }),
                r.get::<_, Option<i64>>(7)?,
            ))
        })?
        .filter(|row| row.as_ref().map_or(true, |(_, library)| shown(*library)))
        .map(|row| row.map(|(entry, _)| entry))
        .take(12)
        .collect::<Result<_, _>>()?
    };
    Ok(Json(json!({
        "recent": recent,
        "ready": ready,
        "arriving": arriving,
        "unavailable": unavailable,
        "setup": {
            "library": !libraries.is_empty(),
            "metadata": state.catalog.tmdb().is_configured(),
            "indexer": count(&state, "indexer")? > 0,
            "usenetServer": count(&state, "usenet_server")? > 0,
            "mediaServer": count(&state, "media_server")? > 0,
        },
        "jitEnabled": state.settings.get_bool("jit.enabled"),
    })))
}

fn count(state: &AppState, table: &'static str) -> ApiResult<i64> {
    // `table` is one of the fixed names above, never user input.
    Ok(state.db.read()?.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))?)
}
