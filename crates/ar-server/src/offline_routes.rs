//! Offline device downloads and reconnect sync:
//! - `/api/v1/play/downloads...` to queue movies, episodes, seasons, whole series, or "Next N
//!   unwatched" smart rules, track server acquisition and MP4 preparation, and confirm or remove
//!   device downloads.
//! - `/api/v1/play/offline/sync` to report offline viewing sittings, resume positions, and
//!   watched marks idempotently when a device reconnects.
//! - `/stream/offline/{token}/...` outside the compression layer for resumable byte-range file,
//!   subtitle, and font transfers.

use std::collections::HashSet;

use ar_db::now;
use ar_db::rusqlite::{OptionalExtension, params};
use ar_stream::command::SubtitleFormat;
use ar_stream::offline::{JOB_PREPARE_OFFLINE, OfflinePlayRecord};
use ar_stream::plan::Profile;
use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::AppState;
use crate::auth::User;
use crate::error::{ApiError, ApiResult};
use crate::login_guard::PeerIp;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/play/downloads", get(list_downloads).post(create_download))
        .route("/play/downloads/devices", get(downloads_of_all_devices))
        .route("/play/downloads/{id}", delete(remove_download))
        .route("/play/downloads/{id}/retry", post(retry_download))
        .route("/play/downloads/{id}/complete", post(complete_download))
        .route("/play/downloads/rules/{id}", delete(remove_rule))
        .route("/play/offline/sync", post(sync_offline))
}

/// Binary file, subtitle and font download routes, merged outside compression and slow-request logging.
pub fn media() -> Router<AppState> {
    Router::new()
        .route("/stream/offline/{token}/file", get(download_file))
        .route("/stream/offline/{token}/s/{file}", get(download_subtitle))
        .route("/stream/offline/{token}/fonts/{file}", get(download_font))
        .route("/stream/offline/{token}/previews/{file}", get(download_preview))
}

fn device_identity(state: &AppState, user: &User, headers: &HeaderMap) -> ApiResult<(Option<i64>, String, String)> {
    let dev = crate::devices::device_of(&state.db, headers)?;
    let (device_id, device_name) = match dev {
        Some((id, name)) => (Some(id), name),
        None => (None, crate::devices::browser_name(headers)),
    };
    let key = ar_stream::versions::device_key(user.id, device_id, &device_name);
    if device_id.is_none() {
        take_over_old_key(state, user.id, &key)?;
    }
    Ok((device_id, key, device_name))
}

/// Until 0.2.0-pre.19 all browsers of a person had one key for their downloads, which was not the one
/// they play with. The first browser that asks gets what is kept under it.
fn take_over_old_key(state: &AppState, user_id: i64, key: &str) -> ApiResult<()> {
    let old = format!("u:{user_id}");
    let any: bool = state.db.read()?.query_row(
        "SELECT EXISTS(SELECT 1 FROM offline_download WHERE user_id = ?1 AND device_key = ?2)
             OR EXISTS(SELECT 1 FROM offline_rule WHERE user_id = ?1 AND device_key = ?2)
             OR EXISTS(SELECT 1 FROM offline_withdrawn WHERE user_id = ?1 AND device_key = ?2)",
        params![user_id, old],
        |r| r.get(0),
    )?;
    if !any {
        return Ok(());
    }
    let mut conn = state.db.write();
    let tx = conn.transaction()?;
    for table in ["offline_rule", "offline_download", "offline_withdrawn"] {
        // One this browser has asked for itself meanwhile stays, and the older one of the same item goes.
        tx.execute(
            &format!("UPDATE OR REPLACE {table} SET device_key = ?1 WHERE user_id = ?2 AND device_key = ?3"),
            params![key, user_id, old],
        )?;
    }
    tx.commit()?;
    Ok(())
}

fn normalize_quality(raw: Option<&str>) -> ApiResult<&'static str> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None | Some("original" | "auto") => Ok("original"),
        Some("1080p") => Ok("1080p"),
        Some("720p") => Ok("720p"),
        Some("480p") => Ok("480p"),
        Some(_) => Err(ApiError::bad_request("Download quality must be original, 1080p, 720p or 480p.")),
    }
}

fn ensure_streaming_on(state: &AppState) -> ApiResult<()> {
    if !state.settings.get_bool("streaming.enabled") {
        return Err(ApiError::new(StatusCode::FORBIDDEN, "streaming_off", "Watching in AlphaReign is switched off."));
    }
    Ok(())
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct CreateDownloadBody {
    item_id: Option<i64>,
    item_ids: Vec<i64>,
    title_id: Option<i64>,
    /// `movie`, `episode`, `season`, `all`, or `unwatched`.
    scope: Option<String>,
    season_number: Option<i64>,
    keep_count: Option<i64>,
    quality: Option<String>,
    /// 0 when the person chose the original, also for a season or a rule. A kept version by its id, when one
    /// film or episode is asked for. Absent: the server chooses, a kept version first; `quality: "original"`
    /// alone is no choice, as apps send it by default.
    version_id: Option<i64>,
    profile: Profile,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RuleOut {
    id: i64,
    title_id: i64,
    title_name: String,
    poster_path: Option<String>,
    scope: String,
    season_number: Option<i64>,
    keep_count: Option<i64>,
    quality: String,
    /// 0 when the person chose the original for it.
    version_id: Option<i64>,
    created_at: i64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct UrlsOut {
    file: Option<String>,
    subtitles: Vec<SubtitleUrlOut>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    fonts: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SubtitleUrlOut {
    index: u32,
    format: &'static str,
    url: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DownloadOut {
    id: i64,
    rule_id: Option<i64>,
    title_id: i64,
    title_name: String,
    title_kind: String,
    year: Option<i64>,
    overview: Option<String>,
    poster_path: Option<String>,
    backdrop_path: Option<String>,
    runtime_minutes: Option<i64>,
    item_id: i64,
    item_name: Option<String>,
    season_number: Option<i64>,
    episode_number: Option<i64>,
    air_date: Option<String>,
    quality: String,
    state: String,
    /// While `state == "waiting_for_server"`, the item's acquisition status (`pending`, `wanted`, `downloading`, `unavailable`).
    server_state: Option<String>,
    /// 0 to 1 while the server is actively downloading the release from Usenet or torrents.
    server_progress: Option<f64>,
    method: String,
    container: String,
    /// The kept version it is, or 0 for the original (or what is made from it).
    version_id: i64,
    /// The name of that version; null for the original.
    version_name: Option<String>,
    /// The person chose this file (the original or a version); else the server did.
    version_chosen: bool,
    size_bytes: Option<i64>,
    duration: Option<f64>,
    video: Option<ar_stream::plan::StreamPlan>,
    audio: Option<ar_stream::plan::StreamPlan>,
    tracks: Option<ar_stream::Tracks>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    chapters: Vec<ar_stream::facts::Chapter>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    marks: Vec<ar_stream::skips::Mark>,
    /// Small pictures for the bar; null while there are none, which may change a night later.
    previews: Option<ar_stream::previews::Previews>,
    urls: UrlsOut,
    /// True when a smart `unwatched` rule has moved past a watched episode that the device still holds.
    remove_from_device: bool,
    /// Why the last try to prepare it failed, in words to show. With `state == "preparing"` it is
    /// tried again at `retry_at`; with `failed` the server has given up until somebody asks again.
    error: Option<String>,
    /// While `preparing` and not in a pause: `space` (no room for another prepared file), `playback` (people who watch need the server), `turn`
    /// (another one first), or null when it is worked on.
    waiting_for: Option<&'static str>,
    /// How many tries failed so far.
    attempts: i64,
    retry_at: Option<i64>,
    position: Option<f64>,
    watched: bool,
    created_at: i64,
    updated_at: i64,
}

/// Items a series rule currently wants on the device, without those the person took off it (`skipped`).
fn items_for_rule(
    state: &AppState,
    user_id: i64,
    title: &ar_catalog::TitleDetail,
    scope: &str,
    season_number: Option<i64>,
    keep_count: Option<i64>,
    skipped: &HashSet<i64>,
) -> ApiResult<Vec<i64>> {
    let today = ar_catalog::today();
    let split = title.items.iter().any(|i| i.alt_season.is_some());
    let season_of = |i: &ar_catalog::Item| (if split { i.alt_season } else { None }).or(i.season_number).unwrap_or(0);
    let episode_of =
        |i: &ar_catalog::Item| (if split { i.alt_episode } else { None }).or(i.episode_number).unwrap_or(0);

    let mut aired: Vec<&ar_catalog::Item> =
        title.items.iter().filter(|i| i.kind == "episode" && i.has_aired(&today) && !skipped.contains(&i.id)).collect();
    aired.sort_by_key(|i| {
        let s = season_of(i);
        (s == 0, s, episode_of(i), i.id)
    });

    match scope {
        "season" => {
            let wanted = season_number.unwrap_or(1);
            Ok(aired.into_iter().filter(|i| season_of(i) == wanted).map(|i| i.id).collect())
        }
        "all" => Ok(aired.into_iter().filter(|i| season_of(i) > 0).map(|i| i.id).collect()),
        "unwatched" => {
            let watched: HashSet<i64> = state.lifecycle.watched_items(user_id, title.id)?.into_iter().collect();
            let keep = keep_count.unwrap_or(3).clamp(1, 50) as usize;
            Ok(aired
                .into_iter()
                .filter(|i| season_of(i) > 0 && !watched.contains(&i.id))
                .take(keep)
                .map(|i| i.id)
                .collect())
        }
        _ => Ok(Vec::new()),
    }
}

/// The episodes the person took off the device although this rule wants them there.
fn skipped_of_rule(state: &AppState, rule_id: i64) -> ApiResult<HashSet<i64>> {
    let conn = state.db.read()?;
    let mut stmt = conn.prepare("SELECT item_id FROM offline_skip WHERE rule_id = ?1")?;
    Ok(stmt.query_map([rule_id], |r| r.get(0))?.collect::<Result<_, _>>()?)
}

/// The person takes this item off the device: the rules that want it there leave it away from now on,
/// until it (or the rule) is asked for again. A rule that is through with it is not concerned: apps
/// also remove what `removeFromDevice` names.
fn skip_from_now_on(state: &AppState, user_id: i64, device_key: &str, item_id: i64) -> ApiResult<()> {
    type Rule = (i64, i64, String, Option<i64>, Option<i64>);
    let rules: Vec<Rule> = {
        let conn = state.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT id, title_id, scope, season_number, keep_count FROM offline_rule
              WHERE user_id = ?1 AND device_key = ?2 AND title_id = (SELECT title_id FROM item WHERE id = ?3)",
        )?;
        stmt.query_map(params![user_id, device_key, item_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect::<Result<_, _>>()?
    };
    for (rule_id, title_id, scope, season, keep) in rules {
        let title = state.catalog.title(title_id)?;
        let skipped = skipped_of_rule(state, rule_id)?;
        if items_for_rule(state, user_id, &title, &scope, season, keep, &skipped)?.contains(&item_id) {
            state.db.write().execute(
                "INSERT OR IGNORE INTO offline_skip (rule_id, item_id) VALUES (?1, ?2)",
                params![rule_id, item_id],
            )?;
        }
    }
    Ok(())
}

fn waits_for(
    streaming: &ar_stream::Streaming,
    state: &str,
    retry_at: Option<i64>,
    key: Option<&str>,
) -> Option<&'static str> {
    if state != "preparing" || retry_at.is_some_and(|at| at > now()) {
        return None;
    }
    streaming.download_waits_for(key)
}

struct UpsertDownload<'a> {
    user_id: i64,
    device_id: Option<i64>,
    device_key: &'a str,
    rule_id: Option<i64>,
    title_id: i64,
    item_id: i64,
    quality: &'a str,
    profile_json: &'a str,
    profile: &'a Profile,
    /// The person asks for it now, rather than a rule at one of its regular looks: what failed is
    /// tried anew.
    asked: bool,
    /// The version the person chose, when they ask for it now.
    version_id: Option<i64>,
}

/// State, quality, tries and the chosen version of a download that was there before.
type DownloadBefore = (String, String, i64, Option<i64>);

/// The row of this item on this device, added when there is none. Looking and adding hold the one
/// writer, so that two requests at the same time get the same row.
fn find_or_add_download(state: &AppState, d: &UpsertDownload<'_>, ts: i64) -> ApiResult<(i64, Option<DownloadBefore>)> {
    let token = hex::encode(rand::random::<[u8; 16]>());
    let conn = state.db.write();
    let existing = conn
        .query_row(
            "SELECT id, state, quality, attempts, wanted_version FROM offline_download
              WHERE user_id = ?1 AND device_key = ?2 AND item_id = ?3",
            params![d.user_id, d.device_key, d.item_id],
            |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))),
        )
        .optional()?;
    if let Some((id, before)) = existing {
        return Ok((id, Some(before)));
    }
    // Never the number of one that was withdrawn: its device would take this one for that.
    conn.execute(
        "INSERT INTO offline_download (
            id, token, user_id, device_id, device_key, rule_id, title_id, item_id,
            quality, profile_json, state, created_at, updated_at, wanted_version
         ) VALUES ((SELECT 1 + max(coalesce((SELECT max(id) FROM offline_download), 0),
                                   coalesce((SELECT max(download_id) FROM offline_withdrawn), 0))),
                   ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'waiting_for_server', ?10, ?10, ?11)",
        params![
            token,
            d.user_id,
            d.device_id,
            d.device_key,
            d.rule_id,
            d.title_id,
            d.item_id,
            d.quality,
            d.profile_json,
            ts,
            d.version_id
        ],
    )?;
    Ok((conn.last_insert_rowid(), None))
}

/// Insert or refresh one `offline_download` row and advance it if the file is already on disk.
async fn upsert_download_row(state: &AppState, d: UpsertDownload<'_>) -> ApiResult<i64> {
    let ts = now();
    let (row_id, existing) = find_or_add_download(state, &d, ts)?;
    if let Some((prev_state, prev_quality, attempts, prev_version)) = existing {
        let version = if d.asked { d.version_id } else { prev_version };
        if prev_quality != d.quality || version != prev_version || (d.asked && (prev_state == "failed" || attempts > 0))
        {
            state.db.write().execute(
                "UPDATE offline_download SET rule_id = coalesce(?1, rule_id), quality = ?2, profile_json = ?3,
                        wanted_version = ?5 WHERE id = ?4",
                params![d.rule_id, d.quality, d.profile_json, row_id, version],
            )?;
            state.streaming.reset_download(row_id)?;
        } else if d.rule_id.is_some() {
            state.db.write().execute(
                "UPDATE offline_download SET rule_id = ?1, updated_at = ?2 WHERE id = ?3 AND rule_id IS NULL",
                params![d.rule_id, ts, row_id],
            )?;
        }
    }
    advance_download_row(state, row_id, d.item_id, d.quality, d.profile).await?;
    Ok(row_id)
}

/// Check whether an `offline_download` row can move from `waiting_for_server` to `ready` or
/// `preparing` now that a file is on disk (or re-prepare if a cached `.mp4` was evicted).
pub async fn advance_download_row(
    state: &AppState,
    download_id: i64,
    item_id: i64,
    quality: &str,
    profile: &Profile,
) -> ApiResult<()> {
    type Current = (String, Option<String>, Option<i64>, i64, Option<i64>);
    let current: Option<Current> = state
        .db
        .read()?
        .query_row(
            "SELECT state, prepared_key, retry_at, updated_at, coalesce(-version_id, media_file_id)
               FROM offline_download WHERE id = ?1",
            [download_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    let Some((cur_state, cur_key, retry_at, changed_at, file_id)) = current else { return Ok(()) };
    if cur_state == "downloaded" {
        return Ok(());
    }
    if cur_state == "failed" || retry_at.is_some_and(|at| at > now()) {
        // It failed: the pause before the next try holds, and what was given up stays so, until
        // somebody asks again or the item has another file (or none: then it waits for one).
        let same_files: bool = state.db.read()?.query_row(
            "SELECT count(*) > 0 AND max(added_at) < ?2 FROM media_file WHERE item_id = ?1 AND deleted_at IS NULL",
            params![item_id, changed_at],
            |r| r.get::<_, Option<bool>>(0).map(|same| same == Some(true)),
        )?;
        if same_files {
            return Ok(());
        }
        state.streaming.reset_download(download_id)?;
    }
    // If a prepared file was evicted before the client transferred it, re-prepare it.
    let evicted =
        cur_state == "ready" && cur_key.as_deref().is_some_and(|key| !state.streaming.offline_file_path(key).is_file());
    if cur_state == "ready" && !evicted {
        // Check that the underlying file (or kept version) is still live on disk: if an upgrade
        // soft-deleted the old original, re-place so the client receives the upgraded file.
        let has_live_file =
            file_id.and_then(|file| state.streaming.resolve_file(file)).is_some_and(|(_, item)| item == item_id);
        // What was prepared is whole by itself: without another file in its place, the device still gets it.
        let has_other: bool = state.db.read()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM media_file WHERE item_id = ?1 AND deleted_at IS NULL)",
            [item_id],
            |r| r.get(0),
        )?;
        if has_live_file || (cur_key.is_some() && !has_other) {
            return Ok(());
        }
    }
    if cur_state == "preparing" {
        // Without room for it, the regular look at the list prepares it when there is.
        if state.streaming.download_waits_for(cur_key.as_deref()) == Some("space") {
            return Ok(());
        }
        // Ensure a job is queued or running for this download.
        let has_job: bool = state.db.read()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM job WHERE kind = ?1 AND state IN ('queued', 'running')
                           AND json_extract(payload, '$.offlineDownloadId') = ?2)",
            params![JOB_PREPARE_OFFLINE, download_id],
            |r| r.get(0),
        )?;
        if has_job {
            return Ok(());
        }
    }

    let has_file: bool = state.db.read()?.query_row(
        "SELECT EXISTS(SELECT 1 FROM media_file WHERE item_id = ?1 AND deleted_at IS NULL)",
        [item_id],
        |r| r.get(0),
    )?;
    if !has_file {
        if cur_state != "waiting_for_server" {
            state.db.write().execute(
                "UPDATE offline_download SET state = 'waiting_for_server', media_file_id = NULL, version_id = NULL,
                        version_name = NULL, prepared_key = NULL, size_bytes = NULL, error = NULL, attempts = 0, retry_at = NULL,
                        updated_at = ?1 WHERE id = ?2",
                params![now(), download_id],
            )?;
        }
        return Ok(());
    }

    if state.streaming.place_download(download_id, item_id, quality, profile).await? {
        let _ = state.jobs.enqueue_unique(JOB_PREPARE_OFFLINE, json!({"offlineDownloadId": download_id}), 15);
    }
    Ok(())
}

/// Reconcile any `waiting_for_server` offline downloads for items that just received files on disk.
pub async fn notify_items_imported(
    db: &ar_db::Db,
    jobs: &ar_jobs::Jobs,
    streaming: &ar_stream::Streaming,
    items: &[i64],
) {
    if items.is_empty() {
        return;
    }
    for &item_id in items {
        let rows: Vec<(i64, String, String)> = match db.read() {
            Ok(conn) => match conn.prepare(
                "SELECT id, quality, profile_json FROM offline_download
                  WHERE item_id = ?1 AND state IN ('waiting_for_server', 'preparing', 'ready')",
            ) {
                Ok(mut stmt) => stmt
                    .query_map([item_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                    .ok()
                    .into_iter()
                    .flatten()
                    .flatten()
                    .collect(),
                Err(_) => continue,
            },
            Err(_) => return,
        };
        for (download_id, quality, profile_json) in rows {
            let profile: Profile = serde_json::from_str(&profile_json).unwrap_or_default();
            if let Ok(true) = streaming.place_download(download_id, item_id, &quality, &profile).await {
                let _ = jobs.enqueue_unique(JOB_PREPARE_OFFLINE, json!({"offlineDownloadId": download_id}), 15);
            }
        }
    }
}

type RawDl = (
    i64,
    String,
    Option<i64>,
    i64,
    i64,
    String,
    String,
    String,
    Option<i64>,
    Option<String>,
    String,
    String,
    Option<i64>,
    Option<String>,
    i64,
    i64,
    (i64, Option<i64>, Option<String>, bool),
);

/// The downloads of a device as they are stored.
fn raw_downloads(state: &AppState, user_id: i64, device_key: &str) -> ApiResult<Vec<RawDl>> {
    let conn = state.db.read()?;
    let mut stmt = conn.prepare(
        "SELECT id, token, rule_id, title_id, item_id, quality, profile_json, state,
                coalesce(-version_id, media_file_id), prepared_key, method, container, size_bytes, error,
                created_at, updated_at, attempts, retry_at, version_name, wanted_version IS NOT NULL
           FROM offline_download WHERE user_id = ?1 AND device_key = ?2 ORDER BY id",
    )?;
    let rows = stmt.query_map(params![user_id, device_key], |r| {
        Ok((
            r.get(0)?,
            r.get(1)?,
            r.get(2)?,
            r.get(3)?,
            r.get(4)?,
            r.get(5)?,
            r.get(6)?,
            r.get(7)?,
            r.get(8)?,
            r.get(9)?,
            r.get(10)?,
            r.get(11)?,
            r.get(12)?,
            r.get(13)?,
            r.get(14)?,
            r.get(15)?,
            (r.get(16)?, r.get(17)?, r.get(18)?, r.get(19)?),
        ))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// What the person may no longer have, or what is gone from the server, and why.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WithdrawnOut {
    download_id: i64,
    item_id: i64,
    title_id: i64,
    /// Not of a title the person may not see.
    title_name: Option<String>,
    reason: String,
    /// The person may not have it any more: the device deletes its file. Else the file may stay.
    remove_from_device: bool,
}

/// Downloads whose title or library is gone from the server.
fn gone_downloads(state: &AppState, user: &User, device_key: &str) -> ApiResult<Vec<WithdrawnOut>> {
    let allowed = crate::access::libraries_of(&state.db, user)?;
    let conn = state.db.read()?;
    let mut stmt = conn.prepare(
        "SELECT download_id, item_id, title_id, title_name, reason, library_id FROM offline_withdrawn
          WHERE user_id = ?1 AND device_key = ?2 ORDER BY download_id",
    )?;
    let rows = stmt.query_map(params![user.id, device_key], |r| {
        let reason: String = r.get(4)?;
        let library: Option<i64> = r.get(5)?;
        // Its library was taken away first, and is still there.
        let taken = reason == "title_removed"
            && library.is_some_and(|l| allowed.as_ref().is_some_and(|allowed| !allowed.contains(&l)));
        Ok(WithdrawnOut {
            download_id: r.get(0)?,
            item_id: r.get(1)?,
            title_id: r.get(2)?,
            title_name: if taken { None } else { r.get(3)? },
            reason: if taken { "library_taken_away".into() } else { reason },
            remove_from_device: taken,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Reconcile rules and downloads for `(user, device_key)` and build the full response payload.
async fn reconcile_and_build(
    state: &AppState,
    user: &User,
    device_id: Option<i64>,
    device_key: &str,
) -> ApiResult<Value> {
    type RawRule = (i64, i64, String, Option<i64>, Option<i64>, String, String, i64, Option<i64>);
    let raw_rules: Vec<RawRule> = {
        let conn = state.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT id, title_id, scope, season_number, keep_count, quality, profile_json, created_at,
                    wanted_version
               FROM offline_rule WHERE user_id = ?1 AND device_key = ?2 ORDER BY id",
        )?;
        stmt.query_map(params![user.id, device_key], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?))
        })?
        .collect::<Result<_, _>>()?
    };

    let mut rules_out = Vec::new();
    let mut obsolete_items: HashSet<i64> = HashSet::new();
    // What a rule looked after needs no second look below.
    let mut looked_at: HashSet<i64> = HashSet::new();

    for (rule_id, title_id, scope, season_number, keep_count, quality, profile_json, created_at, version_id) in
        raw_rules
    {
        if !crate::access::may_see_title(&state.db, user, title_id)? {
            continue;
        }
        let Ok(title) = state.catalog.title(title_id) else { continue };
        let profile: Profile = serde_json::from_str(&profile_json).unwrap_or_default();
        let skipped = skipped_of_rule(state, rule_id)?;
        let wanted = items_for_rule(state, user.id, &title, &scope, season_number, keep_count, &skipped)?;
        if user.child.is_none() && !wanted.is_empty() {
            let _ = state.lifecycle.ensure_items_for_offline(user.id, user.is_admin(), title_id, &wanted);
        }
        for &item_id in &wanted {
            if user.child.is_some() {
                let on_disk = title
                    .items
                    .iter()
                    .find(|i| i.id == item_id)
                    .is_some_and(|i| matches!(i.state.as_str(), "on_disk" | "watched"));
                if !on_disk {
                    continue;
                }
            }
            let row = upsert_download_row(
                state,
                UpsertDownload {
                    user_id: user.id,
                    device_id,
                    device_key,
                    rule_id: Some(rule_id),
                    title_id,
                    item_id,
                    quality: &quality,
                    profile_json: &profile_json,
                    profile: &profile,
                    asked: false,
                    version_id,
                },
            )
            .await;
            looked_at.extend(row.ok());
        }

        if scope == "unwatched" {
            let wanted_set: HashSet<i64> = wanted.iter().copied().collect();
            let rule_items: Vec<(i64, i64, String)> = {
                let conn = state.db.read()?;
                let mut stmt = conn.prepare("SELECT id, item_id, state FROM offline_download WHERE rule_id = ?1")?;
                stmt.query_map([rule_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?
            };
            for (dl_id, item_id, dl_state) in rule_items {
                if !wanted_set.contains(&item_id) {
                    if dl_state == "downloaded" {
                        obsolete_items.insert(item_id);
                    } else {
                        let _ = state.db.write().execute("DELETE FROM offline_download WHERE id = ?1", [dl_id]);
                    }
                }
            }
        }

        rules_out.push(RuleOut {
            id: rule_id,
            title_id,
            title_name: title.name,
            poster_path: title.poster_path,
            scope,
            season_number,
            keep_count,
            quality,
            version_id,
            created_at,
        });
    }

    let rows = raw_downloads(state, user.id, device_key)?;
    for row in rows.iter().filter(|row| !looked_at.contains(&row.0)) {
        if !crate::access::may_see_title(&state.db, user, row.3)? {
            continue;
        }
        let profile: Profile = serde_json::from_str(&row.6).unwrap_or_default();
        let _ = advance_download_row(state, row.0, row.4, &row.5, &profile).await;
    }

    // Read again after advancing any newly arrived items.
    let rows = raw_downloads(state, user.id, device_key)?;
    let mut withdrawn = gone_downloads(state, user, device_key)?;
    let mut downloads_out = Vec::with_capacity(rows.len());
    for (
        id,
        token,
        rule_id,
        title_id,
        item_id,
        quality,
        profile_json,
        dl_state,
        media_file_id,
        prepared_key,
        method,
        container,
        size_bytes,
        error,
        created_at,
        updated_at,
        (attempts, retry_at, version_name, version_chosen),
    ) in rows
    {
        if let Some(reason) = crate::access::why_not(&state.db, user, title_id)? {
            withdrawn.push(WithdrawnOut {
                download_id: id,
                item_id,
                title_id,
                title_name: None,
                reason: reason.into(),
                remove_from_device: reason != "library_deleted",
            });
            continue;
        }
        let meta = {
            let conn = state.db.read()?;
            conn.query_row(
                "SELECT t.name, t.kind, t.year, t.overview, t.poster_path, t.backdrop_path, t.runtime_minutes,
                        i.name, coalesce(i.alt_season, i.season_number), coalesce(i.alt_episode, i.episode_number),
                        i.air_date, i.state
                   FROM item i JOIN title t ON t.id = i.title_id WHERE i.id = ?1",
                [item_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<i64>>(2)?,
                        r.get::<_, Option<String>>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, Option<String>>(5)?,
                        r.get::<_, Option<i64>>(6)?,
                        r.get::<_, Option<String>>(7)?,
                        r.get::<_, Option<i64>>(8)?,
                        r.get::<_, Option<i64>>(9)?,
                        r.get::<_, Option<String>>(10)?,
                        r.get::<_, String>(11)?,
                    ))
                },
            )
            .optional()?
        };
        let Some((
            title_name,
            title_kind,
            year,
            overview,
            poster_path,
            backdrop_path,
            runtime_minutes,
            item_name,
            season_number,
            episode_number,
            air_date,
            item_state,
        )) = meta
        else {
            continue;
        };

        let (server_state, server_progress) = if dl_state == "waiting_for_server" {
            let (pending, dl_prog): (bool, Option<f64>) = {
                let conn = state.db.read()?;
                let pending: bool = conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM request WHERE user_id = ?1 AND title_id = ?2 AND state = 'pending')",
                    params![user.id, title_id],
                    |r| r.get(0),
                )?;
                let prog: Option<(i64, i64)> = conn
                    .query_row(
                        "SELECT d.done_bytes, d.total_bytes FROM download d
                          WHERE (d.item_id = ?1 OR d.id = (SELECT pack_download_id FROM item WHERE id = ?1))
                            AND d.state NOT IN ('imported', 'failed', 'cancelled')
                          ORDER BY d.id DESC LIMIT 1",
                        [item_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let ratio =
                    prog.and_then(|(done, total)| (total > 0).then(|| (done as f64 / total as f64).clamp(0.0, 1.0)));
                (pending, ratio)
            };
            let st = if pending { "pending".to_string() } else { item_state.clone() };
            (Some(st), dl_prog)
        } else {
            (None, None)
        };

        let mut duration = None;
        let mut video = None;
        let mut audio = None;
        let mut tracks = None;
        let mut chapters = Vec::new();
        let mut marks = Vec::new();
        let mut subtitles_urls = Vec::new();
        let mut fonts_urls = Vec::new();

        if matches!(dl_state.as_str(), "ready" | "downloaded" | "preparing") {
            let profile: Profile = serde_json::from_str(&profile_json).unwrap_or_default();
            if let Ok(info) = state.streaming.inspect_offline(item_id, media_file_id, &quality, &profile, None).await {
                duration = Some(info.duration);
                video = info.decision.video;
                audio = info.decision.audio;
                for sub in &info.tracks.subtitles {
                    let format = match sub.codec.as_str() {
                        "ass" | "ssa" => Some("ass"),
                        "hdmv_pgs_subtitle" => Some("sup"),
                        "subrip" | "webvtt" | "mov_text" | "text" => Some("vtt"),
                        _ => None,
                    };
                    if let Some(ext) = format {
                        subtitles_urls.push(SubtitleUrlOut {
                            index: sub.index,
                            format: ext,
                            url: format!("/stream/offline/{token}/s/{}.{ext}", sub.index),
                        });
                    }
                }
                fonts_urls = info.fonts.into_iter().map(|f| format!("/stream/offline/{token}/fonts/{f}")).collect();
                tracks = Some(info.tracks);
                chapters = info.chapters;
                marks = info.marks;
            }
        }

        let file_url = (dl_state == "ready").then(|| format!("/stream/offline/{token}/file"));
        let position = state.streaming.position(user.id, item_id)?.map(|p| p.position);
        let watched: bool = state.db.read()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM watch_state WHERE user_id = ?1 AND item_id = ?2)",
            params![user.id, item_id],
            |r| r.get(0),
        )?;

        let waiting_for = waits_for(&state.streaming, &dl_state, retry_at, prepared_key.as_deref());
        downloads_out.push(DownloadOut {
            id,
            rule_id,
            title_id,
            title_name,
            title_kind,
            year,
            overview,
            poster_path,
            backdrop_path,
            runtime_minutes,
            item_id,
            item_name,
            season_number,
            episode_number,
            air_date,
            quality,
            state: dl_state,
            server_state,
            server_progress,
            method,
            container,
            version_id: media_file_id.map_or(0, |file| (-file).max(0)),
            version_name,
            version_chosen,
            size_bytes,
            duration,
            video,
            audio,
            tracks,
            chapters,
            marks,
            previews: media_file_id
                .and_then(|file| state.streaming.previews(file, &format!("/stream/offline/{token}"), false)),
            urls: UrlsOut { file: file_url, subtitles: subtitles_urls, fonts: fonts_urls },
            remove_from_device: obsolete_items.contains(&item_id),
            error,
            waiting_for,
            attempts,
            retry_at,
            position,
            watched,
            created_at,
            updated_at,
        });
    }

    Ok(json!({
        "contract": ar_stream::CONTRACT,
        "rules": rules_out,
        "downloads": downloads_out,
        "withdrawn": withdrawn,
    }))
}

async fn list_downloads(State(state): State<AppState>, user: User, headers: HeaderMap) -> ApiResult<Json<Value>> {
    ensure_streaming_on(&state)?;
    let (device_id, device_key, _) = device_identity(&state, &user, &headers)?;
    Ok(Json(reconcile_and_build(&state, &user, device_id, &device_key).await?))
}

async fn create_download(
    State(state): State<AppState>,
    user: User,
    headers: HeaderMap,
    Json(body): Json<CreateDownloadBody>,
) -> ApiResult<Json<Value>> {
    ensure_streaming_on(&state)?;
    let quality = normalize_quality(body.quality.as_deref())?;
    if body.item_id.is_none() && body.title_id.is_none() && body.item_ids.is_empty() {
        return Err(ApiError::bad_request("Say which movie, episode or series to download."));
    }
    let (device_id, device_key, _) = device_identity(&state, &user, &headers)?;
    let profile_json = serde_json::to_string(&body.profile).unwrap_or_else(|_| "{}".into());

    let title_id = if let Some(tid) = body.title_id {
        tid
    } else {
        let first_item = body.item_id.or_else(|| body.item_ids.first().copied()).unwrap_or(0);
        crate::access::ensure_item(&state.db, &user, first_item)?;
        state
            .db
            .read()?
            .query_row("SELECT title_id FROM item WHERE id = ?1", [first_item], |r| r.get(0))
            .optional()?
            .ok_or_else(|| ApiError::not_found("There is no such item."))?
    };
    if !crate::access::may_see_title(&state.db, &user, title_id)? {
        return Err(ApiError::not_found("There is no such title."));
    }
    let title = state.catalog.title(title_id)?;
    if title.kind == "artist" {
        return Err(ApiError::bad_request("Music offline downloads are not supported yet."));
    }

    let scope = body.scope.as_deref().unwrap_or_else(|| {
        if body.item_id.is_some() || !body.item_ids.is_empty() {
            if title.kind == "movie" { "movie" } else { "episode" }
        } else if title.kind == "movie" {
            "movie"
        } else if body.season_number.is_some() {
            "season"
        } else {
            "all"
        }
    });

    let is_there =
        |id: &i64| title.items.iter().any(|i| i.id == *id && matches!(i.state.as_str(), "on_disk" | "watched"));
    let mut rule_id: Option<i64> = None;
    let target_items: Vec<i64> = match scope {
        "movie" => title.items.iter().filter(|i| i.kind == "movie").map(|i| i.id).collect(),
        "episode" => {
            let mut asked = body.item_ids.clone();
            if let Some(one) = body.item_id
                && !asked.contains(&one)
            {
                asked.push(one);
            }
            title.items.iter().filter(|i| asked.contains(&i.id)).map(|i| i.id).collect()
        }
        "season" | "all" | "unwatched" => {
            if title.kind != "series" {
                return Err(ApiError::bad_request("Only a series has seasons or episodes."));
            }
            let season_num = (scope == "season").then(|| body.season_number.unwrap_or(1));
            let keep_num = (scope == "unwatched").then(|| body.keep_count.unwrap_or(3).clamp(1, 50));
            // Asked for anew: also what was taken off the device before.
            let items = items_for_rule(&state, user.id, &title, scope, season_num, keep_num, &HashSet::new())?;
            // Before a rule is kept: with nothing there, nothing is asked for.
            if user.child.is_some() && !items.iter().any(is_there) {
                return Err(not_for_a_child());
            }
            let ts = now();
            let original = body.version_id.filter(|v| *v == 0);
            // Looking and adding in one step: the same season asked for twice at once is one rule.
            let conn = state.db.write();
            let existing_rule: Option<i64> = conn
                .query_row(
                    "SELECT id FROM offline_rule
                      WHERE user_id = ?1 AND device_key = ?2 AND title_id = ?3 AND scope = ?4
                        AND coalesce(season_number, -1) = coalesce(?5, -1)",
                    params![user.id, device_key, title_id, scope, season_num],
                    |r| r.get(0),
                )
                .optional()?;
            rule_id = Some(match existing_rule {
                Some(id) => {
                    conn.execute(
                        "UPDATE offline_rule SET keep_count = ?1, quality = ?2, profile_json = ?3, updated_at = ?4,
                                wanted_version = ?6 WHERE id = ?5",
                        params![keep_num, quality, profile_json, ts, id, original],
                    )?;
                    conn.execute("DELETE FROM offline_skip WHERE rule_id = ?1", [id])?;
                    id
                }
                None => {
                    conn.execute(
                        "INSERT INTO offline_rule (
                            user_id, device_id, device_key, title_id, scope, season_number,
                            keep_count, quality, profile_json, created_at, updated_at, wanted_version
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10, ?11)",
                        params![
                            user.id,
                            device_id,
                            device_key,
                            title_id,
                            scope,
                            season_num,
                            keep_num,
                            quality,
                            profile_json,
                            ts,
                            original
                        ],
                    )?;
                    conn.last_insert_rowid()
                }
            });
            items
        }
        _ => return Err(ApiError::bad_request("Download scope must be movie, episode, season, all or unwatched.")),
    };

    if target_items.is_empty() && rule_id.is_none() {
        return Err(ApiError::bad_request("There are no aired items matching that choice."));
    }

    // A child asks the server for nothing: it gets what is there, and is told what is not.
    let (target_items, left_out): (Vec<i64>, Vec<i64>) =
        target_items.into_iter().partition(|id| user.child.is_none() || is_there(id));
    if user.child.is_some() {
        if target_items.is_empty() {
            return Err(not_for_a_child());
        }
    } else if !target_items.is_empty() {
        state.lifecycle.ensure_items_for_offline(user.id, user.is_admin(), title_id, &target_items).map_err(
            |e| match e {
                ar_lifecycle::LifecycleError::LimitReached(msg) => {
                    ApiError::new(StatusCode::CONFLICT, "limit_reached", msg)
                }
                ar_lifecycle::LifecycleError::Invalid(msg) => ApiError::bad_request(msg),
                other => ApiError::from(other),
            },
        )?;
    }

    for &item_id in &target_items {
        state.db.write().execute(
            "DELETE FROM offline_skip WHERE item_id = ?1
                AND rule_id IN (SELECT id FROM offline_rule WHERE user_id = ?2 AND device_key = ?3)",
            params![item_id, user.id, device_key],
        )?;
        upsert_download_row(
            &state,
            UpsertDownload {
                user_id: user.id,
                device_id,
                device_key: &device_key,
                rule_id,
                title_id,
                item_id,
                quality,
                profile_json: &profile_json,
                profile: &body.profile,
                asked: true,
                version_id: body.version_id.filter(|v| *v == 0 || target_items.len() == 1),
            },
        )
        .await?;
    }

    state.publish("offline_downloads", json!({"titleId": title_id}));
    state.publish("titles", json!({"id": title_id}));
    let mut answer = reconcile_and_build(&state, &user, device_id, &device_key).await?;
    answer["leftOut"] = title
        .items
        .iter()
        .filter(|i| left_out.contains(&i.id))
        .map(|i| {
            json!({
                "itemId": i.id,
                "itemName": i.name,
                "seasonNumber": i.season_number,
                "episodeNumber": i.episode_number,
                "reason": "not_on_server",
            })
        })
        .collect();
    Ok(Json(answer))
}

fn not_for_a_child() -> ApiError {
    ApiError::new(StatusCode::FORBIDDEN, "child_profile", "This is not possible in a child's profile.")
}

async fn complete_download(
    State(state): State<AppState>,
    user: User,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let (_, device_key, _) = device_identity(&state, &user, &headers)?;
    let changed = state.db.write().execute(
        "UPDATE offline_download SET state = 'downloaded', updated_at = ?1
          WHERE id = ?2 AND user_id = ?3 AND device_key = ?4",
        params![now(), id, user.id, device_key],
    )?;
    if changed == 0 {
        return Err(ApiError::not_found("There is no such download for this device."));
    }
    state.publish("offline_downloads", json!({"id": id, "state": "downloaded"}));
    Ok(Json(json!({"ok": true})))
}

/// A download of one of the person's devices, for the page that shows them all.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DeviceDownloadOut {
    id: i64,
    device_name: Option<String>,
    title_id: i64,
    title_name: String,
    item_name: Option<String>,
    season_number: Option<i64>,
    episode_number: Option<i64>,
    quality: String,
    /// The name of the kept version it is; null for the original.
    version_name: Option<String>,
    state: String,
    size_bytes: Option<i64>,
    error: Option<String>,
    waiting_for: Option<&'static str>,
    attempts: i64,
    retry_at: Option<i64>,
    updated_at: i64,
}

/// What the person's devices keep or wait for, over all of them. Changes nothing.
async fn downloads_of_all_devices(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    let rows: Vec<DeviceDownloadOut> = {
        let conn = state.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT o.id, d.name, o.title_id, t.name, i.name, coalesce(i.alt_season, i.season_number),
                    coalesce(i.alt_episode, i.episode_number), o.quality, o.state, o.size_bytes, o.error,
                    o.attempts, o.retry_at, o.updated_at, o.prepared_key, o.version_name
               FROM offline_download o
               JOIN title t ON t.id = o.title_id
               JOIN item i ON i.id = o.item_id
               LEFT JOIN device d ON d.id = o.device_id
              WHERE o.user_id = ?1
              ORDER BY d.name, t.sort_name, 6, 7, o.id",
        )?;
        stmt.query_map([user.id], |r| {
            let (state_now, retry_at): (String, Option<i64>) = (r.get(8)?, r.get(12)?);
            let key: Option<String> = r.get(14)?;
            Ok(DeviceDownloadOut {
                waiting_for: waits_for(&state.streaming, &state_now, retry_at, key.as_deref()),
                id: r.get(0)?,
                device_name: r.get(1)?,
                title_id: r.get(2)?,
                title_name: r.get(3)?,
                item_name: r.get(4)?,
                season_number: r.get(5)?,
                episode_number: r.get(6)?,
                quality: r.get(7)?,
                version_name: r.get(15)?,
                state: state_now,
                size_bytes: r.get(9)?,
                error: r.get(10)?,
                attempts: r.get(11)?,
                retry_at,
                updated_at: r.get(13)?,
            })
        })?
        .collect::<Result<_, _>>()?
    };
    let mut downloads = Vec::with_capacity(rows.len());
    for row in rows {
        if crate::access::may_see_title(&state.db, &user, row.title_id)? {
            downloads.push(row);
        }
    }
    Ok(Json(json!({"downloads": downloads})))
}

/// Try a download again that failed, at once and with all its tries. Also from the web app, for a
/// download of any of the person's devices.
async fn retry_download(State(state): State<AppState>, user: User, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    ensure_streaming_on(&state)?;
    let row: Option<(i64, String, String, bool)> = state
        .db
        .read()?
        .query_row(
            "SELECT item_id, quality, profile_json, state = 'failed' OR attempts > 0
               FROM offline_download WHERE id = ?1 AND user_id = ?2",
            params![id, user.id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((item_id, quality, profile, has_failed)) = row else {
        return Err(ApiError::not_found("There is no such download."));
    };
    crate::access::ensure_item(&state.db, &user, item_id)?;
    if has_failed {
        state.streaming.reset_download(id)?;
        let profile: Profile = serde_json::from_str(&profile).unwrap_or_default();
        advance_download_row(&state, id, item_id, &quality, &profile).await?;
        state.publish("offline_downloads", json!({"id": id}));
    }
    Ok(Json(json!({"ok": true})))
}

async fn remove_download(
    State(state): State<AppState>,
    user: User,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    let (_, device_key, _) = device_identity(&state, &user, &headers)?;
    let item: Option<i64> = state
        .db
        .read()?
        .query_row(
            "SELECT item_id FROM offline_download WHERE id = ?1 AND user_id = ?2 AND device_key = ?3",
            params![id, user.id, device_key],
            |r| r.get(0),
        )
        .optional()?;
    let Some(item_id) = item else {
        // The device has seen that its title is gone.
        let told = state.db.write().execute(
            "DELETE FROM offline_withdrawn WHERE download_id = ?1 AND user_id = ?2 AND device_key = ?3",
            params![id, user.id, device_key],
        )?;
        if told > 0 {
            return Ok(StatusCode::NO_CONTENT);
        }
        return Err(ApiError::not_found("There is no such download for this device."));
    };
    // What was taken away was not the person's wish: a rule brings it again when the library comes back.
    if crate::access::may_see_item(&state.db, &user, item_id)? {
        skip_from_now_on(&state, user.id, &device_key, item_id)?;
    }
    state.db.write().execute("DELETE FROM offline_download WHERE id = ?1", [id])?;
    state.publish("offline_downloads", json!({"id": id, "removed": true}));
    Ok(StatusCode::NO_CONTENT)
}

async fn remove_rule(
    State(state): State<AppState>,
    user: User,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    let (_, device_key, _) = device_identity(&state, &user, &headers)?;
    let mut conn = state.db.write();
    let tx = conn.transaction()?;
    tx.execute(
        "DELETE FROM offline_download WHERE rule_id = ?1 AND user_id = ?2 AND device_key = ?3",
        params![id, user.id, device_key],
    )?;
    let removed = tx.execute(
        "DELETE FROM offline_rule WHERE id = ?1 AND user_id = ?2 AND device_key = ?3",
        params![id, user.id, device_key],
    )?;
    tx.commit()?;
    if removed == 0 {
        return Err(ApiError::not_found("There is no such download rule for this device."));
    }
    state.publish("offline_downloads", json!({"ruleId": id, "removed": true}));
    Ok(StatusCode::NO_CONTENT)
}

// ----- offline sync -------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct OfflineSyncBody {
    plays: Vec<SyncPlay>,
    positions: Vec<SyncPosition>,
    watched: Vec<SyncWatched>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SyncPlay {
    event_id: String,
    item_id: i64,
    started_at: i64,
    ended_at: i64,
    #[serde(default)]
    seconds: i64,
    #[serde(default)]
    from_position: f64,
    #[serde(default)]
    to_position: f64,
    duration: Option<f64>,
    #[serde(default)]
    finished: bool,
    #[serde(default)]
    method: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SyncPosition {
    item_id: i64,
    position: f64,
    duration: Option<f64>,
    updated_at: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SyncWatched {
    #[serde(default)]
    event_id: String,
    item_id: i64,
    watched: bool,
    at: i64,
}

/// Whether what a device says was watched is kept: of an item the person may see, or had on a device. It
/// may have been watched before a library was taken away, and shows again when that comes back.
fn may_report(state: &AppState, user: &User, item_id: i64) -> ApiResult<bool> {
    if crate::access::may_see_item(&state.db, user, item_id)? {
        return Ok(true);
    }
    Ok(state.db.read()?.query_row(
        "SELECT EXISTS(SELECT 1 FROM offline_download WHERE user_id = ?1 AND item_id = ?2)",
        params![user.id, item_id],
        |r| r.get(0),
    )?)
}

async fn sync_offline(
    State(state): State<AppState>,
    user: User,
    PeerIp(peer): PeerIp,
    headers: HeaderMap,
    Json(body): Json<OfflineSyncBody>,
) -> ApiResult<Json<Value>> {
    let (device_id, device_key, device_name) = device_identity(&state, &user, &headers)?;
    let remote = crate::access::is_remote_for(peer, &headers, &state.settings);
    let watched_share = state.settings.get_int("streaming.watched_percent").clamp(50, 100) as f64 / 100.0;
    let now_ts = now();

    let mut synced_plays = 0usize;
    let mut updated_watched = 0usize;
    let mut updated_positions = 0usize;

    for play in &body.plays {
        if !play.from_position.is_finite() || !play.to_position.is_finite() {
            continue;
        }
        if !may_report(&state, &user, play.item_id)? {
            continue;
        }
        let finished = play.finished || play.duration.is_some_and(|d| d > 0.0 && play.to_position >= d * watched_share);
        let record = OfflinePlayRecord {
            event_id: play.event_id.clone(),
            user_id: user.id,
            item_id: play.item_id,
            started_at: play.started_at,
            ended_at: play.ended_at,
            seconds: play.seconds,
            from_position: play.from_position,
            to_position: play.to_position,
            duration: play.duration,
            finished,
            device_id,
            device: device_name.clone(),
            remote,
            method: if play.method.is_empty() { "direct".into() } else { play.method.clone() },
        };
        if state.streaming.record_offline_play(&record)? {
            synced_plays += 1;
            if finished {
                let at = play.ended_at.clamp(0, now_ts);
                let _ = state.lifecycle.record_watched(user.id, play.item_id, at, None);
                updated_watched += 1;
            }
        }
    }

    let mut marks = body.watched;
    marks.sort_by_key(|m| m.at);
    for mark in &marks {
        if !may_report(&state, &user, mark.item_id)? {
            continue;
        }
        if !mark.event_id.trim().is_empty() && mark.event_id.len() <= 128 {
            let inserted = state.db.write().execute(
                "INSERT OR IGNORE INTO offline_sync_event (user_id, event_id, synced_at) VALUES (?1, ?2, ?3)",
                params![user.id, mark.event_id.trim(), now_ts],
            )?;
            if inserted == 0 {
                continue;
            }
        }
        let at = mark.at.clamp(0, now_ts);
        if mark.watched {
            state.lifecycle.record_watched(user.id, mark.item_id, at, None)?;
            updated_watched += 1;
        } else {
            // Counted unless a newer mark on the server won.
            if state.lifecycle.record_unwatched_at(user.id, mark.item_id, at)? {
                updated_watched += 1;
            }
        }
    }

    for pos in &body.positions {
        if !pos.position.is_finite() || pos.position < 0.0 {
            continue;
        }
        if !may_report(&state, &user, pos.item_id)? {
            continue;
        }
        let at = pos.updated_at.clamp(0, now_ts);
        if pos.duration.is_some_and(|d| d > 0.0 && pos.position >= d * watched_share) {
            state.lifecycle.record_watched(user.id, pos.item_id, at, None)?;
            updated_watched += 1;
        } else if pos.position < 1.0 {
            let changed = state.db.write().execute(
                "DELETE FROM play_position WHERE user_id = ?1 AND item_id = ?2 AND updated_at <= ?3",
                params![user.id, pos.item_id, at],
            )?;
            if changed > 0 {
                updated_positions += 1;
            }
        } else if state.streaming.save_position_if_newer(user.id, pos.item_id, pos.position, pos.duration, at)? {
            updated_positions += 1;
        }
    }

    if synced_plays > 0 || updated_watched > 0 || updated_positions > 0 {
        state.publish("titles", json!({}));
    }

    let mut out = reconcile_and_build(&state, &user, device_id, &device_key).await?;
    if let Value::Object(map) = &mut out {
        map.insert("syncedPlays".into(), json!(synced_plays));
        map.insert("updatedWatched".into(), json!(updated_watched));
        map.insert("updatedPositions".into(), json!(updated_positions));
    }
    Ok(Json(out))
}

// ----- uncompressed media transfer ----------------------------------------------------------

struct ResolvedOffline {
    item_id: i64,
    media_file_id: Option<i64>,
    prepared_key: Option<String>,
    container: String,
    state: String,
}

/// What a download link leads to, for as long as the person it was made for is active and may see the
/// item: a library, a profile or an account that is taken away takes its links with it.
fn lookup_token(state: &AppState, token: &str, headers: &HeaderMap) -> Result<ResolvedOffline, StatusCode> {
    if !state.settings.get_bool("streaming.enabled") {
        return Err(StatusCode::FORBIDDEN);
    }
    let row: Option<(i64, Option<i64>, ResolvedOffline)> = state
        .db
        .read()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .query_row(
            "SELECT user_id, device_id, item_id, coalesce(-version_id, media_file_id), prepared_key, container, state
               FROM offline_download WHERE token = ?1",
            [token],
            |r| {
                let resolved = ResolvedOffline {
                    item_id: r.get(2)?,
                    media_file_id: r.get(3)?,
                    prepared_key: r.get(4)?,
                    container: r.get(5)?,
                    state: r.get(6)?,
                };
                Ok((r.get(0)?, r.get(1)?, resolved))
            },
        )
        .optional()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let Some((user_id, device_id, resolved)) = row else { return Err(StatusCode::NOT_FOUND) };
    // If this download belongs to a registered device, ensure the device is still active and has not
    // switched into another profile (e.g. a child profile) since the download was queued.
    if let Some(dev_id) = device_id {
        let active_person: Option<i64> = state
            .db
            .read()
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
            .query_row(
                "SELECT coalesce((SELECT p.person_id FROM profile p WHERE p.id = d.profile_id), d.user_id)
                   FROM device d WHERE d.id = ?1",
                [dev_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        if active_person != Some(user_id) {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    let person = crate::profiles::person_by_id(&state.db, user_id).map_err(|_| StatusCode::UNAUTHORIZED)?;
    let Some(person) = person else { return Err(StatusCode::UNAUTHORIZED) };
    if !crate::access::may_see_item(&state.db, &person, resolved.item_id).unwrap_or(false) {
        return Err(StatusCode::NOT_FOUND);
    }
    // If a Bearer device token was provided, verify it belongs to the same active user/profile.
    if let Some(auth_val) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok())
        && let Some(bearer) = auth_val.strip_prefix("Bearer ")
    {
        let caller = crate::devices::user_for_device(&state.db, bearer.trim()).map_err(|_| StatusCode::UNAUTHORIZED)?;
        if caller.is_none_or(|u| u.id != user_id) {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    Ok(resolved)
}

/// How often a transfer that runs looks whether the person may still have it.
const LOOK_AGAIN: std::time::Duration = std::time::Duration::from_secs(2);

/// The body of a transfer: it breaks off when the link no longer leads anywhere, and holds the file
/// against being removed or converted while it runs.
fn while_allowed(state: AppState, token: String, guard: ar_stream::offline::ActiveItemGuard, body: Body) -> Body {
    let start = (body.into_data_stream(), std::time::Instant::now(), false);
    Body::from_stream(futures_util::stream::unfold(start, move |(mut data, mut looked, ended)| {
        let _held = &guard;
        let (state, token) = (state.clone(), token.clone());
        async move {
            if ended {
                return None;
            }
            let piece = futures_util::StreamExt::next(&mut data).await?;
            if looked.elapsed() >= LOOK_AGAIN {
                if lookup_token(&state, &token, &HeaderMap::new()).is_err() {
                    return Some((Err(axum::Error::new("this download is no longer allowed")), (data, looked, true)));
                }
                looked = std::time::Instant::now();
            }
            Some((piece, (data, looked, false)))
        }
    }))
}

/// Prepare what waits for it, for the background job.
pub async fn prepare(
    db: &ar_db::Db,
    streaming: &ar_stream::Streaming,
    only: Option<i64>,
    changed: impl Fn(i64, &str) + Send + Sync,
) -> ar_stream::Result<ar_stream::offline_queue::Prepared> {
    let allowed = |user_id: i64, item_id: i64| {
        crate::profiles::person_by_id(db, user_id)
            .ok()
            .flatten()
            .is_some_and(|person| crate::access::may_see_item(db, &person, item_id).unwrap_or(false))
    };
    streaming.prepare_downloads(only, allowed, changed).await
}

async fn download_file(State(state): State<AppState>, Path(token): Path<String>, request: Request) -> Response {
    let resolved = match lookup_token(&state, &token, request.headers()) {
        Ok(r) => r,
        Err(code) => return code.into_response(),
    };
    if !matches!(resolved.state.as_str(), "ready" | "downloaded") {
        return StatusCode::CONFLICT.into_response();
    }
    let guard = state.streaming.hold_offline_item(resolved.item_id);
    // Its days count from the last time the device was here.
    let day = now() - 86_400;
    let _ = state.db.write().execute(
        "UPDATE offline_download SET ready_at = ?1 WHERE token = ?2 AND state = 'ready' AND coalesce(ready_at, 0) < ?3",
        params![now(), token, day],
    );
    let path = match &resolved.prepared_key {
        Some(key) => state.streaming.offline_file_path(key),
        None => {
            let Some(fid) = resolved.media_file_id else { return StatusCode::NOT_FOUND.into_response() };
            let Some((p, _)) = state.streaming.resolve_file(fid) else { return StatusCode::NOT_FOUND.into_response() };
            p
        }
    };
    if !path.is_file() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let mime = match resolved.container.as_str() {
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        _ => "video/mp4",
    };
    match tower_http::services::ServeFile::new(&path).oneshot(request).await {
        Ok(res) => {
            let mut res = res.map(Body::new);
            if res.status().is_success() {
                res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
                res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-transform"));
                return res.map(|body| while_allowed(state, token, guard, body));
            }
            res
        }
        Err(e) => match e {},
    }
}

async fn send_static_file(path: std::path::PathBuf, mime: &'static str, headers: &HeaderMap) -> Response {
    let mut req = Request::new(Body::empty());
    if let Some(range) = headers.get(header::RANGE).filter(|_| !headers.contains_key(header::IF_RANGE)) {
        req.headers_mut().insert(header::RANGE, range.clone());
    }
    match tower_http::services::ServeFile::new(&path).oneshot(req).await {
        Ok(res) if res.status().is_success() => {
            let mut res = res.map(Body::new);
            res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
            res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=3600"));
            res
        }
        Ok(res) if res.status() == StatusCode::RANGE_NOT_SATISFIABLE => res.map(Body::new),
        Ok(_) => StatusCode::NOT_FOUND.into_response(),
        Err(e) => match e {},
    }
}

async fn download_subtitle(
    State(state): State<AppState>,
    Path((token, file)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let resolved = match lookup_token(&state, &token, &headers) {
        Ok(r) => r,
        Err(code) => return code.into_response(),
    };
    let Some(media_file_id) = resolved.media_file_id else { return StatusCode::NOT_FOUND.into_response() };
    let (stem, format, mime) = if let Some(stem) = file.strip_suffix(".vtt") {
        (stem, SubtitleFormat::WebVtt, "text/vtt")
    } else if let Some(stem) = file.strip_suffix(".ass") {
        (stem, SubtitleFormat::Ass, "text/x-ssa")
    } else if let Some(stem) = file.strip_suffix(".sup") {
        (stem, SubtitleFormat::Sup, "application/octet-stream")
    } else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(index) = stem.parse::<u32>() else { return StatusCode::NOT_FOUND.into_response() };
    match state.streaming.subtitle_for_file(media_file_id, index, format).await {
        Ok(path) => send_static_file(path, mime, &headers).await,
        Err(e) => ApiError::from(e).into_response(),
    }
}

async fn download_preview(
    State(state): State<AppState>,
    Path((token, file)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let resolved = match lookup_token(&state, &token, &headers) {
        Ok(r) => r,
        Err(code) => return code.into_response(),
    };
    let Some(media_file_id) = resolved.media_file_id else { return StatusCode::NOT_FOUND.into_response() };
    match crate::stream_routes::sheet(&state.streaming, media_file_id, &file).await {
        Ok(path) => send_static_file(path, "image/jpeg", &headers).await,
        Err(e) => ApiError::from(e).into_response(),
    }
}

async fn download_font(
    State(state): State<AppState>,
    Path((token, file)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let resolved = match lookup_token(&state, &token, &headers) {
        Ok(r) => r,
        Err(code) => return code.into_response(),
    };
    let Some(media_file_id) = resolved.media_file_id else { return StatusCode::NOT_FOUND.into_response() };
    let mime = if file.to_ascii_lowercase().ends_with(".otf") {
        "font/otf"
    } else if file.to_ascii_lowercase().ends_with(".woff2") {
        "font/woff2"
    } else if file.to_ascii_lowercase().ends_with(".woff") {
        "font/woff"
    } else {
        "font/ttf"
    };
    match state.streaming.font_for_file(media_file_id, &file).await {
        Ok(path) => send_static_file(path, mime, &headers).await,
        Err(e) => ApiError::from(e).into_response(),
    }
}
