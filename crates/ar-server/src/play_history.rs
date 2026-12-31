//! Who watched what and when: the record of plays as a list with filters, and as a file. An admin
//! sees everyone's, a user their own. Contract in docs/streaming/api.md.

use ar_db::rusqlite::types::Value as Bind;
use ar_db::rusqlite::{Connection, params_from_iter};
use axum::extract::{Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::AppState;
use crate::auth::User;
use crate::error::{ApiError, ApiResult};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/play/history", get(list))
        .route("/play/history/filters", get(filters))
        .route("/play/history.csv", get(export))
}

#[derive(Debug, Default, Clone, Deserialize)]
pub struct HistoryQuery {
    user: Option<i64>,
    /// A part of the title's or the episode's name.
    q: Option<String>,
    title: Option<i64>,
    library: Option<i64>,
    device: Option<String>,
    /// Plays that were going on at or after `from` and began before `to`, in Unix seconds.
    from: Option<i64>,
    to: Option<i64>,
    /// `direct`, `remux`, `transcode`, or `original` for the first two.
    method: Option<String>,
    finished: Option<bool>,
    cursor: Option<i64>,
    limit: Option<i64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Play {
    id: i64,
    user_id: i64,
    user_name: String,
    /// None when the title is gone, or the person may no longer see it.
    title_id: Option<i64>,
    title_name: String,
    item_name: Option<String>,
    started_at: i64,
    ended_at: i64,
    /// Really watched, without pauses.
    seconds: i64,
    position: f64,
    duration: Option<f64>,
    finished: bool,
    device: String,
    remote: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    offline: bool,
    method: String,
    reasons: Value,
    video_codec: Option<String>,
    height: Option<i64>,
    hardware: Option<String>,
}

const NAME: &str = "coalesce(u.display_name, u.username)";
const FROM: &str = "FROM play p JOIN user u ON u.id = p.user_id LEFT JOIN title t ON t.id = p.title_id";

/// Whose plays: everyone's for an admin, else only the person's own, whatever they ask for.
fn conditions(user: &User, q: &HistoryQuery) -> ApiResult<(String, Vec<Bind>)> {
    let mut parts: Vec<String> = Vec::new();
    let mut binds: Vec<Bind> = Vec::new();
    let mut add = |sql: &str, value: Bind| {
        binds.push(value);
        parts.push(sql.replace('$', &format!("?{}", binds.len())));
    };
    if !user.is_admin() {
        // With their children's, whose profiles are under the account.
        add("p.user_id IN (SELECT id FROM user WHERE id = $ OR parent_id = $)", user.id.into());
    }
    if let Some(id) = q.user {
        add("p.user_id = $", id.into());
    }
    if let Some(text) = q.q.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        add(
            "(p.title_name LIKE $ ESCAPE '\\' OR p.item_name LIKE $ ESCAPE '\\')",
            crate::library_list::like(text).into(),
        );
    }
    if let Some(id) = q.title {
        add("p.title_id = $", id.into());
    }
    if let Some(id) = q.library {
        add("t.library_id = $", id.into());
    }
    if let Some(device) = q.device.as_deref().filter(|d| !d.is_empty()) {
        add("p.device = $", device.to_string().into());
    }
    if let Some(from) = q.from {
        add("p.ended_at >= $", from.into());
    }
    if let Some(to) = q.to {
        add("p.started_at < $", to.into());
    }
    match q.method.as_deref().filter(|m| !m.is_empty()) {
        None => {}
        Some("original") => add("p.method <> $", "transcode".to_string().into()),
        Some(m @ ("direct" | "remux" | "transcode")) => add("p.method = $", m.to_string().into()),
        Some(_) => return Err(ApiError::bad_request("method is direct, remux, transcode or original.")),
    }
    if let Some(finished) = q.finished {
        add("p.finished = $", i64::from(finished).into());
    }
    Ok((if parts.is_empty() { "1".into() } else { parts.join(" AND ") }, binds))
}

/// Newest first, after `cursor`.
fn plays(
    conn: &Connection,
    allowed: Option<&[i64]>,
    (keep, binds): &(String, Vec<Bind>),
    cursor: Option<i64>,
    limit: i64,
) -> ApiResult<Vec<Play>> {
    let after = cursor.map_or(String::new(), |id| format!(" AND p.id < {id}"));
    let mut stmt = conn.prepare(&format!(
        "SELECT p.*, {NAME} AS user_name, t.library_id AS library {FROM} WHERE {keep}{after} ORDER BY p.id DESC LIMIT {limit}"
    ))?;
    let rows = stmt.query_map(params_from_iter(binds.iter()), |r| {
        let library: Option<i64> = r.get("library")?;
        let seen = allowed.is_none_or(|a| library.is_some_and(|l| a.contains(&l)));
        Ok(Play {
            id: r.get("id")?,
            user_id: r.get("user_id")?,
            user_name: r.get("user_name")?,
            title_id: r.get::<_, Option<i64>>("title_id")?.filter(|_| seen),
            title_name: r.get("title_name")?,
            item_name: r.get("item_name")?,
            started_at: r.get("started_at")?,
            ended_at: r.get("ended_at")?,
            seconds: r.get("seconds")?,
            position: r.get("to_position")?,
            duration: r.get("duration")?,
            finished: r.get("finished")?,
            device: r.get("device")?,
            remote: r.get("remote")?,
            offline: r.get("offline")?,
            method: r.get("method")?,
            reasons: serde_json::from_str(&r.get::<_, String>("reasons")?).unwrap_or_else(|_| json!([])),
            video_codec: r.get("video_codec")?,
            height: r.get("height")?,
            hardware: r.get("hardware")?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

async fn list(State(state): State<AppState>, user: User, Query(q): Query<HistoryQuery>) -> ApiResult<Json<Value>> {
    let keep = conditions(&user, &q)?;
    let allowed = crate::access::libraries_of(&state.db, &user)?;
    let conn = state.db.read()?;
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let list = plays(&conn, allowed.as_deref(), &keep, q.cursor, limit)?;
    let (total, seconds): (i64, i64) = conn.query_row(
        &format!("SELECT count(*), coalesce(sum(p.seconds), 0) {FROM} WHERE {}", keep.0),
        params_from_iter(keep.1.iter()),
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let next = list.last().filter(|_| list.len() as i64 == limit).map(|p| p.id);
    Ok(Json(json!({"plays": list, "total": total, "seconds": seconds, "nextCursor": next})))
}

/// What there is to choose from in the filters.
async fn filters(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    let allowed = crate::access::libraries_of(&state.db, &user)?;
    let (keep, binds) = conditions(&user, &HistoryQuery::default())?;
    let conn = state.db.read()?;
    let pairs = |sql: String| -> ApiResult<Vec<Value>> {
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(binds.iter()), |r| {
            Ok(json!({"id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?}))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    };
    let users =
        pairs(format!("SELECT DISTINCT u.id, {NAME} AS name {FROM} WHERE {keep} ORDER BY name COLLATE NOCASE"))?;
    let libraries: Vec<Value> = pairs(format!(
        "SELECT DISTINCT l.id, l.name {FROM} JOIN library l ON l.id = t.library_id WHERE {keep} ORDER BY l.name COLLATE NOCASE"
    ))?
    .into_iter()
    .filter(|v| allowed.as_ref().is_none_or(|a| v["id"].as_i64().is_some_and(|id| a.contains(&id))))
    .collect();
    let mut stmt =
        conn.prepare(&format!("SELECT DISTINCT p.device {FROM} WHERE {keep} ORDER BY p.device COLLATE NOCASE"))?;
    let devices =
        stmt.query_map(params_from_iter(binds.iter()), |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
    Ok(Json(json!({"users": users, "libraries": libraries, "devices": devices})))
}

/// One cell of a CSV file. A spreadsheet takes a text that begins with one of these signs for a
/// formula, and a device's name is what its owner typed: an apostrophe keeps it a text.
fn cell(text: &str) -> String {
    let text = if text.starts_with(['=', '+', '-', '@', '\t', '\r']) { format!("'{text}") } else { text.to_string() };
    if text.contains(['"', ',', '\n', '\r']) { format!("\"{}\"", text.replace('"', "\"\"")) } else { text }
}

/// The same plays as a CSV file, all of them.
async fn export(State(state): State<AppState>, user: User, Query(q): Query<HistoryQuery>) -> ApiResult<Response> {
    let keep = conditions(&user, &q)?;
    let db = state.db.clone();
    let out = tokio::task::spawn_blocking(move || -> ApiResult<String> {
        let conn = db.read()?;
        // With a byte order mark, or Excel reads the letters wrong.
        let mut out = String::from(
            "\u{feff}Started (UTC),Ended (UTC),Person,Title,Episode,Minutes watched,Finished,Device,Away from home,Played,Codec,Height\r\n",
        );
        let mut stmt = conn.prepare(&format!(
            "SELECT strftime('%Y-%m-%d %H:%M:%S', p.started_at, 'unixepoch'),
                    strftime('%Y-%m-%d %H:%M:%S', p.ended_at, 'unixepoch'),
                    {NAME}, p.title_name, p.item_name, p.seconds, p.finished, p.device, p.remote,
                    p.method, p.video_codec, p.height
               {FROM} WHERE {} ORDER BY p.id DESC",
            keep.0
        ))?;
        let mut rows = stmt.query(params_from_iter(keep.1.iter()))?;
        while let Some(r) = rows.next()? {
            let yes = |b: bool| if b { "yes" } else { "no" }.to_string();
            let started: String = r.get(0)?;
            let ended: String = r.get(1)?;
            let user_name: String = r.get(2)?;
            let title_name: String = r.get(3)?;
            let item_name: Option<String> = r.get(4)?;
            let seconds: i64 = r.get(5)?;
            let finished: bool = r.get(6)?;
            let device: String = r.get(7)?;
            let remote: bool = r.get(8)?;
            let method: String = r.get(9)?;
            let video_codec: Option<String> = r.get(10)?;
            let height: Option<u32> = r.get(11)?;
            let row = [
                started,
                ended,
                cell(&user_name),
                cell(&title_name),
                cell(item_name.as_deref().unwrap_or("")),
                format!("{:.1}", seconds as f64 / 60.0),
                yes(finished),
                cell(&device),
                yes(remote),
                match method.as_str() {
                    "direct" => "as it is",
                    "remux" => "repackaged",
                    _ => "converted",
                }
                .into(),
                cell(video_codec.as_deref().unwrap_or("")),
                height.map(|h| h.to_string()).unwrap_or_default(),
            ];
            out.push_str(&row.join(","));
            out.push_str("\r\n");
        }
        Ok(out)
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8"),
            (header::CONTENT_DISPOSITION, "attachment; filename=\"alphareign-watch-history.csv\""),
            (header::CACHE_CONTROL, "no-store"),
        ],
        out,
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::cell;

    #[test]
    fn a_cell_is_never_a_formula() {
        assert_eq!(cell("Dune"), "Dune");
        assert_eq!(cell("Me, Myself \"& Irene\""), "\"Me, Myself \"\"& Irene\"\"\"");
        assert_eq!(cell("=HYPERLINK(1)"), "'=HYPERLINK(1)");
        assert_eq!(cell("@home, upstairs"), "\"'@home, upstairs\"");
    }
}
