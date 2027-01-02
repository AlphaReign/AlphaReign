//! The `/api/v1` endpoints of phase 1.

use std::convert::Infallible;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use axum_extra::extract::CookieJar;
use futures_util::Stream;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_stream::StreamExt;
use tokio_stream::wrappers::BroadcastStream;

use crate::auth::{self, Admin, User};
use crate::error::{ApiError, ApiResult};
use crate::{AppState, COMMIT, VERSION};

pub fn api(_state: AppState) -> Router<AppState> {
    Router::new()
        .route("/health", get(health))
        .route("/setup", get(setup_status).post(setup))
        .route("/auth/login", post(login))
        .route("/auth/logout", post(logout))
        .route("/auth/me", get(me))
        .route("/auth/preferences", get(preferences).put(set_preferences))
        .route("/system/status", get(system_status))
        .route("/system/health", get(system_health))
        .route("/system/backups", get(list_backups).post(make_backup))
        .route("/system/backups/{name}", get(download_backup))
        .route("/system/folders", get(list_folders))
        .route("/tmdb/test", post(test_tmdb))
        .route("/subtitles/test", post(test_subtitles))
        .route("/anidb/test", post(test_anidb))
        .route("/settings", get(list_settings))
        .route("/settings/api-key", post(regenerate_api_key))
        .route("/settings/{key}", put(update_setting))
        .route("/jobs", get(list_jobs))
        .route("/events", get(events))
        .merge(crate::catalog_routes::routes())
        .merge(crate::discover::routes())
        .merge(crate::request_routes::routes())
        .merge(crate::indexer_routes::routes())
        .merge(crate::download_routes::routes())
        .merge(crate::media_server_routes::routes())
        .merge(crate::import_routes::routes())
        .merge(crate::takeover_go_routes::routes())
        .merge(crate::takeover_list_routes::routes())
        .merge(crate::takeover_routes::routes())
        .merge(crate::file_import_routes::routes())
        .merge(crate::anidb_routes::routes())
        .merge(crate::user_routes::routes())
        .merge(crate::notify::routes())
        .merge(crate::notice_routes::routes())
        .merge(crate::stream_routes::routes())
        .merge(crate::offline_routes::routes())
        .merge(crate::version_routes::routes())
        .merge(crate::rule_routes::routes())
        .merge(crate::night_routes::routes())
        .merge(crate::library_list::routes())
        .merge(crate::play_history::routes())
        .merge(crate::avatars::routes())
        .merge(crate::profiles::routes())
        .merge(crate::devices::routes())
}

async fn health() -> Json<Value> {
    Json(json!({"status": "ok"}))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetupQuery {
    challenge: Option<String>,
    device_id: Option<i64>,
}

/// What the server says before anyone is signed in. With a device's id and a challenge it also
/// proves that it is the server that device signed in to (docs/streaming/api.md).
async fn setup_status(State(state): State<AppState>, Query(q): Query<SetupQuery>) -> ApiResult<Json<Value>> {
    let proof = match (&q.challenge, q.device_id) {
        (Some(challenge), Some(id)) => Some(crate::devices::proof(&state, id, challenge)?),
        _ => None,
    };
    Ok(Json(json!({
        "serverId": crate::devices::server_id(&state)?,
        "proof": proof,
        "needsSetup": auth::user_count(&state.db)? == 0,
        "instanceName": state.settings.get_text("general.instance_name"),
        "version": VERSION,
    })))
}

#[derive(Deserialize)]
struct Credentials {
    username: String,
    password: String,
}

/// Create the first admin account. Only works while there are no users.
async fn setup(
    State(state): State<AppState>,
    headers: HeaderMap,
    jar: CookieJar,
    Json(body): Json<Credentials>,
) -> ApiResult<(CookieJar, Json<Value>)> {
    let db = state.db.clone();
    let (username, password) = (body.username.clone(), body.password.clone());
    let user = tokio::task::spawn_blocking(move || auth::create_initial_admin(&db, &username, &password))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))??;
    tracing::info!(user = %user.username, "created the admin account");
    let cookie = auth::start_session(&state, &user, &headers)?;
    Ok((jar.add(cookie), Json(json!({"user": user}))))
}

async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    crate::login_guard::ClientIp(ip): crate::login_guard::ClientIp,
    jar: CookieJar,
    Json(body): Json<Credentials>,
) -> ApiResult<(CookieJar, Json<Value>)> {
    state.login_guard.check(ip, &body.username)?;
    let db = state.db.clone();
    let (username, password) = (body.username.clone(), body.password.clone());
    let found = tokio::task::spawn_blocking(move || auth::check_login(&db, &username, &password))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))??;
    let Some(user) = found else {
        // Slow down guessing.
        state.login_guard.wrong(ip, &body.username);
        tokio::time::sleep(Duration::from_millis(750)).await;
        tracing::warn!(user = %body.username.trim(), "failed sign-in");
        return Err(ApiError::new(
            axum::http::StatusCode::UNAUTHORIZED,
            "bad_credentials",
            "The user name or password is wrong.",
        ));
    };
    state.login_guard.right(ip, &body.username);
    let cookie = auth::start_session(&state, &user, &headers)?;
    Ok((jar.add(cookie), Json(json!({"user": user}))))
}

async fn logout(
    State(state): State<AppState>,
    headers: HeaderMap,
    jar: CookieJar,
) -> ApiResult<(CookieJar, Json<Value>)> {
    for cookie in [auth::SESSION_COOKIE, auth::SECURE_SESSION_COOKIE].iter().filter_map(|name| jar.get(name)) {
        auth::end_session(&state.db, cookie.value())?;
    }
    Ok((jar.add(auth::expired_cookie_for(&headers)), Json(json!({"ok": true}))))
}

const CAPABILITIES: &[&str] = &[
    "request_items",
    "avatars",
    "profiles",
    "offline_downloads",
    "play_retry",
    "skip_marks",
    "previews",
    "library_views",
    "discover",
    "track_choices",
    "play_larger",
    "embedded_subtitles",
];

/// What an app can do for an admin, one name for each part of docs/streaming/admin.md. Nobody else gets them, and
/// neither does an admin in a child's profile.
const ADMIN_CAPABILITIES: &[&str] = &[
    "admin_requests",
    "admin_activity",
    "admin_missing",
    "admin_releases",
    "admin_night_search",
    "admin_settings",
    "admin_libraries",
    "admin_titles",
    "admin_people",
    "admin_rules",
    "admin_connections",
    "admin_import",
];

async fn me(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    let mut person = serde_json::to_value(&user).unwrap_or(Value::Null);
    person["avatar"] = crate::avatars::of(&state.db, user.id)?;
    // Null in the account itself.
    let profile = user.child.as_ref().map(|c| json!({"id": c.profile_id, "name": user.username, "child": true}));
    // Whether watching in AlphaReign is on, so the page shows its Play buttons only then.
    // `capabilities`: what an app cannot see otherwise and must know before it asks.
    let mut capabilities = CAPABILITIES.to_vec();
    if user.is_admin() {
        capabilities.extend(ADMIN_CAPABILITIES);
    }
    Ok(Json(json!({
        "user": person,
        "profile": profile,
        "streaming": state.settings.get_bool("streaming.enabled"),
        "capabilities": capabilities,
    })))
}

/// What the signed-in person chose for themself: light or dark, the colour scheme, and whether
/// Discover shows titles already in a library.
async fn preferences(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    let raw: String =
        state.db.read()?.query_row("SELECT preferences FROM user WHERE id = ?1", [user.id], |r| r.get(0))?;
    let saved: Value = serde_json::from_str(&raw).unwrap_or_else(|_| json!({}));
    Ok(Json(json!({"preferences": saved})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreferencesBody {
    theme: Option<String>,
    color_scheme: Option<String>,
    /// Discover shows titles already in a library in the lists to browse.
    discover_show_owned: Option<bool>,
    /// The page that opens first: `watch` (Continue watching, Next up, the libraries) or `server`
    /// (requests and what the server does).
    home: Option<String>,
    /// The library chosen on Home and the Library page, kept for the person on every device; 0
    /// is all libraries.
    library: Option<i64>,
    /// The person's own order of the libraries, as ids; empty goes back to the server's order.
    library_order: Option<Vec<i64>>,
    /// For intro, recap, credits and preview: `never`, `ask` or `always` skip it. Only the kinds named
    /// change.
    skip: Option<std::collections::BTreeMap<String, String>>,
    /// Sort and filters of a library, by its id or `all`; null forgets them. Only the libraries named change.
    library_views: Option<std::collections::BTreeMap<String, Option<serde_json::Map<String, Value>>>>,
    /// Subtitles and sound: `remember` them for each show, and the ones for shows never chosen for. Only what is named
    /// changes; null forgets a default.
    tracks: Option<serde_json::Map<String, Value>>,
}

async fn set_preferences(
    State(state): State<AppState>,
    user: User,
    Json(body): Json<PreferencesBody>,
) -> ApiResult<Json<Value>> {
    if let Some(theme) = &body.theme
        && !matches!(theme.as_str(), "light" | "dark" | "system")
    {
        return Err(ApiError::bad_request("The theme is light, dark or system."));
    }
    if let Some(scheme) = &body.color_scheme
        && (scheme.is_empty() || scheme.len() > 24 || !scheme.chars().all(|c| c.is_ascii_lowercase()))
    {
        return Err(ApiError::bad_request("The colour scheme is the name of a colour in small letters."));
    }
    for (kind, choice) in body.skip.iter().flatten() {
        if !ar_stream::skips::KINDS.contains(&kind.as_str()) {
            return Err(ApiError::bad_request("What can be skipped is recap, intro, credits and preview."));
        }
        if !ar_stream::skips::CHOICES.contains(&choice.as_str()) {
            return Err(ApiError::bad_request("Skipping is never, ask or always."));
        }
    }
    for (library, view) in body.library_views.iter().flatten() {
        if library != "all" {
            let id = library.parse::<i64>().ok().filter(|id| *id > 0);
            let id = id.ok_or_else(|| ApiError::bad_request("A library is named by its id, or all."))?;
            // One that is gone, or not theirs any more, can still be forgotten.
            if view.is_some() {
                crate::access::ensure_library(&state.db, &user, id)?;
                state.catalog.library(id)?;
            }
        }
        view.as_ref().map_or(Ok(()), crate::library_list::check_view)?;
    }
    let mut tracks = Vec::new();
    for (name, value) in body.tracks.iter().flatten() {
        let kept = match name.as_str() {
            _ if value.is_null() => Value::Null,
            "remember" if value.is_boolean() => value.clone(),
            "subtitle" => json!(ar_stream::chosen::Subtitles::read(value)?),
            "audio" => json!(ar_stream::chosen::read_sound(value)?),
            _ => {
                return Err(ApiError::bad_request(
                    "For tracks there are remember (true or false), subtitle and audio.",
                ));
            }
        };
        tracks.push((name.clone(), kept));
    }
    let raw: String =
        state.db.read()?.query_row("SELECT preferences FROM user WHERE id = ?1", [user.id], |r| r.get(0))?;
    let mut saved: Value = serde_json::from_str(&raw).unwrap_or_else(|_| json!({}));
    if !saved.is_object() {
        saved = json!({});
    }
    if let Some(theme) = body.theme {
        saved["theme"] = json!(theme);
    }
    if let Some(scheme) = body.color_scheme {
        saved["colorScheme"] = json!(scheme);
    }
    if let Some(show) = body.discover_show_owned {
        saved["discoverShowOwned"] = json!(show);
    }
    if let Some(skip) = body.skip {
        if !saved["skip"].is_object() {
            saved["skip"] = json!({});
        }
        for (kind, choice) in skip {
            saved["skip"][kind] = json!(choice);
        }
    }
    for (name, value) in tracks {
        if !saved["tracks"].is_object() {
            saved["tracks"] = json!({});
        }
        match value {
            Value::Null => {
                saved["tracks"].as_object_mut().and_then(|all| all.remove(&name));
            }
            value => saved["tracks"][name] = value,
        }
    }
    if let Some(views) = body.library_views {
        if !saved["libraryViews"].is_object() {
            saved["libraryViews"] = json!({});
        }
        for (library, view) in views {
            match view.filter(|v| !v.is_empty()) {
                Some(view) => saved["libraryViews"][library] = Value::Object(view),
                None => {
                    saved["libraryViews"].as_object_mut().and_then(|all| all.remove(&library));
                }
            }
        }
    }
    if let Some(home) = body.home {
        if !matches!(home.as_str(), "watch" | "server") {
            return Err(ApiError::bad_request("The home page is watch or server."));
        }
        saved["home"] = json!(home);
    }
    if let Some(library) = body.library {
        if library > 0 {
            crate::access::ensure_library(&state.db, &user, library)?;
            state.catalog.library(library)?;
            saved["library"] = json!(library);
        } else if let Some(map) = saved.as_object_mut() {
            map.remove("library");
        }
    }
    if let Some(order) = body.library_order {
        if order.is_empty() {
            if let Some(map) = saved.as_object_mut() {
                map.remove("libraryOrder");
            }
        } else {
            saved["libraryOrder"] = json!(order.into_iter().take(500).collect::<Vec<_>>());
        }
    }
    state.db.write().execute(
        "UPDATE user SET preferences = ?1 WHERE id = ?2",
        ar_db::rusqlite::params![saved.to_string(), user.id],
    )?;
    Ok(Json(json!({"preferences": saved})))
}

async fn system_status(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    // Where things are on the computer is for an admin to know.
    let admin = user.role == "admin";
    let media_dir = state.media_dir();
    let free = fs4::available_space(&media_dir).ok();
    let total = fs4::total_space(&media_dir).ok();
    Ok(Json(json!({
        "version": VERSION,
        "commit": COMMIT,
        "uptimeSeconds": state.started.elapsed().as_secs(),
        "dataDir": admin.then(|| state.data_dir.display().to_string()),
        "mediaDir": admin.then(|| media_dir.display().to_string()),
        "mediaDirFixed": state.catalog.media_folder_is_fixed(),
        "databaseBytes": state.db.size_bytes(),
        "schemaVersion": state.db.schema_version()?,
        "diskFreeBytes": free,
        "diskTotalBytes": total,
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
    })))
}

/// The copies of the database in the backups folder, newest first.
fn backups(state: &AppState) -> Vec<Value> {
    let mut copies: Vec<(String, u64, i64)> = std::fs::read_dir(state.data_dir.join("backups"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let meta = entry.metadata().ok()?;
            let written = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64;
            (name.starts_with("alphareign-") && name.ends_with(".db")).then_some((name, meta.len(), written))
        })
        .collect();
    // By their time: one made by hand can have any name.
    copies.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| b.0.cmp(&a.0)));
    copies.into_iter().map(|(name, size, at)| json!({"name": name, "sizeBytes": size, "at": at})).collect()
}

async fn list_backups(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"backups": backups(&state), "folder": state.data_dir.join("backups").display().to_string()})))
}

/// Write a copy of the database now, beside the weekly ones.
async fn make_backup(State(state): State<AppState>, Admin(admin): Admin) -> ApiResult<Json<Value>> {
    let keep = (state.settings.get_int("backup.keep").clamp(0, 52) as usize).max(1) + 1;
    let db = state.db.clone();
    let folder = state.data_dir.join("backups");
    // Copying a large database takes a while: it is done off the threads that answer requests.
    let written = tokio::task::spawn_blocking(move || db.backup(&folder, keep, 0))
        .await
        .map_err(|e| ApiError::bad_request(e.to_string()))??;
    match &written {
        Some(file) => tracing::info!(by = %admin.username, file = %file.display(), "database backup written by hand"),
        None => tracing::info!(by = %admin.username, "no database backup was written: none are kept"),
    }
    Ok(Json(json!({"backups": backups(&state)})))
}

/// Send one backup to the browser, to keep somewhere else.
async fn download_backup(
    State(state): State<AppState>,
    _admin: Admin,
    axum::extract::Path(name): axum::extract::Path<String>,
) -> ApiResult<axum::response::Response> {
    use axum::response::IntoResponse;
    // Only a name this folder makes itself is served.
    let plain = name.starts_with("alphareign-")
        && name.ends_with(".db")
        && name.len() < 64
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.');
    if !plain {
        return Err(ApiError::bad_request("That is not a backup."));
    }
    let bytes = tokio::fs::read(state.data_dir.join("backups").join(&name))
        .await
        .map_err(|_| ApiError::bad_request("That backup is not there any more."))?;
    Ok((
        [
            (axum::http::header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (axum::http::header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\"")),
        ],
        bytes,
    )
        .into_response())
}

/// What is wrong or missing in this install, each with what to do about it. Empty when all is well.
async fn system_health(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Value>> {
    let mut problems: Vec<Value> = Vec::new();
    let mut add = |level: &str, message: String, fix: &str, tab: &str| {
        problems.push(json!({"level": level, "message": message, "fix": fix, "settingsTab": tab}));
    };
    let count = |sql: &str| -> ApiResult<i64> { Ok(state.db.read()?.query_row(sql, [], |r| r.get(0))?) };
    let tool = |names: &[&str]| ar_usenet::post::find_tool(names).is_some();

    if state.settings.get_text("metadata.tmdb_api_key").trim().is_empty() {
        add(
            "error",
            "No TMDB key is set, so movies and series cannot be searched for.".into(),
            "Add your key under Metadata.",
            "general",
        );
    }
    let libraries = state.catalog.libraries()?;
    if libraries.is_empty() {
        add("error", "There is no library yet, so nothing can be requested.".into(), "Add a library.", "libraries");
    }
    let indexers = count("SELECT count(*) FROM indexer WHERE enabled = 1")?;
    if indexers == 0 {
        add(
            "error",
            "No indexer is in use, so AlphaReign cannot find releases.".into(),
            "Add an indexer or a torrent site.",
            "connections",
        );
    }
    let failing: Vec<String> = {
        let conn = state.db.read()?;
        let mut stmt =
            conn.prepare("SELECT name FROM indexer WHERE enabled = 1 AND disabled_until > unixepoch() ORDER BY name")?;
        stmt.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?
    };
    if !failing.is_empty() {
        add(
            "warning",
            format!("These indexers answer with errors and are paused for now: {}.", failing.join(", ")),
            "See the error at each indexer.",
            "connections",
        );
    }
    if let Some(why) = state.torrents.start_problem() {
        add(
            "error",
            format!("The torrent downloader cannot start: {why}. Torrents wait and are tried again every minute."),
            "AlphaReign must be able to write to its data folder. In Docker, check the owner of the folder mounted at /data, and that the torrent port is free.",
            "downloads",
        );
    }
    let usenet_servers = count("SELECT count(*) FROM usenet_server WHERE enabled = 1")?;
    let usenet_indexers = count("SELECT count(*) FROM indexer WHERE enabled = 1 AND kind = 'newznab'")?;
    if usenet_indexers > 0 && usenet_servers == 0 {
        add(
            "error",
            "There are Usenet indexers but no Usenet server, so their releases cannot be downloaded.".into(),
            "Add a Usenet server.",
            "connections",
        );
    }
    if usenet_servers > 0 && !tool(&["unrar", "7zz", "7z", "7za", "bsdtar"]) {
        add(
            "error",
            "No program to unpack archives is installed (7-Zip or unrar). Most Usenet downloads need one.".into(),
            if cfg!(windows) {
                "Install 7-Zip from 7-zip.org. AlphaReign finds it in Program Files."
            } else {
                "Install 7-Zip (7zz) on this computer."
            },
            "",
        );
    }
    // What ffmpeg can do, as tested at start.
    if let Some(caps) = state.streaming.capabilities() {
        for (level, message, fix) in caps.health() {
            add(level, message, fix, "streaming");
        }
    }
    if libraries.iter().any(|library| library.convert.is_some()) && !tool(&["ffmpeg"]) {
        add(
            "error",
            "A library converts its videos, but ffmpeg is not installed.".into(),
            "Install ffmpeg on this computer.",
            "",
        );
    }
    // The media folder must exist and take new files. Run disk probes off `ar-page`.
    let media_dir = state.media_dir();
    let (write_result, free_space) = tokio::task::spawn_blocking({
        let media_dir = media_dir.clone();
        move || {
            let probe = media_dir.join(".alphareign-write-test");
            let write_result = match std::fs::write(&probe, b"") {
                Ok(()) => {
                    let _ = std::fs::remove_file(&probe);
                    Ok(())
                }
                Err(error) => Err(error.to_string()),
            };
            let free = fs4::available_space(&media_dir).ok();
            (write_result, free)
        }
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))?;
    if let Err(error) = write_result {
        add(
            "error",
            format!("AlphaReign cannot write in the media folder {}: {error}.", media_dir.display()),
            "Check the folder and its permissions.",
            "storage",
        );
    }
    let reserve = state.settings.get_int("storage.min_free_gb").max(0) as u64 * 1024 * 1024 * 1024;
    if let Some(free) = free_space
        && free < reserve
    {
        add(
            "warning",
            format!(
                "Only {} GB are free in the media folder, less than the {} GB that must stay free. Downloads wait.",
                free / 1_073_741_824,
                reserve / 1_073_741_824
            ),
            "Free some space or lower the reserve.",
            "storage",
        );
    }
    if let Some(text) = crate::file_import_routes::importer(&state)
        .conversions_wait_for_room()
        .map_err(|error| ApiError::internal(error.to_string()))?
    {
        add("warning", text, "Free some space or lower the reserve.", "storage");
    }
    let servers: Vec<(String, String)> = {
        let conn = state.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT name, last_error FROM media_server WHERE enabled = 1 AND last_error IS NOT NULL ORDER BY name",
        )?;
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?
    };
    for (name, error) in servers {
        add(
            "warning",
            format!("The media server {name} could not be reached: {error}"),
            "Check its address and that it is running.",
            "connections",
        );
    }
    if !state.settings.get_bool("streaming.enabled")
        && count("SELECT count(*) FROM media_server WHERE enabled = 1")? == 0
        && state.settings.get_bool("jit.enabled")
    {
        add(
            "warning",
            "Just-in-time is on, built-in watching is off, and no media server is connected, so AlphaReign cannot know what was watched.".into(),
            "Turn on watching in AlphaReign, connect Plex or Jellyfin, or mark things watched by hand.",
            "connections",
        );
    }
    if state.settings.get_bool("downloads.paused") {
        add("warning", "All downloads are paused.".into(), "Press Resume downloads on the Activity page.", "");
    }
    // Files in the library that could not be read when their facts were taken: broken or
    // incomplete, so they will not play. Each title page shows them, with Delete and search again.
    let unplayable: Vec<(i64, String)> = {
        let conn = state.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT t.id, t.name || CASE WHEN i.kind = 'episode'
                      THEN printf(' S%02dE%02d', i.season_number, i.episode_number) ELSE '' END
               FROM media_facts m JOIN media_file f ON f.id = m.media_file_id JOIN item i ON i.id = f.item_id
               JOIN title t ON t.id = i.title_id
              WHERE m.facts IS NULL AND f.deleted_at IS NULL
              ORDER BY t.sort_name, i.season_number, i.episode_number",
        )?;
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?
    };
    if !unplayable.is_empty() {
        let mut names: Vec<&str> = unplayable.iter().take(5).map(|(_, name)| name.as_str()).collect();
        if unplayable.len() > 5 {
            names.push("and more");
        }
        let message = match unplayable.len() {
            1 => format!("A file in the library cannot be played: {}.", names[0]),
            n => format!("{n} files in the library cannot be played: {}.", names.join(", ")),
        };
        problems.push(json!({
            "level": "warning",
            "message": message,
            "fix": "Open the title, and use Delete and search again on the file.",
            "settingsTab": "",
            "link": format!("/titles/{}", unplayable[0].0),
        }));
    }
    Ok(Json(json!({"problems": problems})))
}

async fn list_settings(State(state): State<AppState>, _admin: Admin) -> Json<Value> {
    Json(all_settings(&state))
}

/// The settings with the sections they are shown in. `note`: what else there is to say about one now.
fn all_settings(state: &AppState) -> Value {
    let mut list = state.settings.list();
    for setting in &mut list {
        let (mut note, mut action) = (Value::Null, Value::Null);
        match setting["key"].as_str() {
            Some("storage.media_dir") => {
                let folder = state.media_dir().display().to_string();
                if state.catalog.media_folder_is_fixed() {
                    // Given with --media-dir or AR_MEDIA_DIR, which goes before the setting.
                    (setting["fixedBy"], setting["value"]) = (json!("AR_MEDIA_DIR"), json!(folder));
                } else {
                    note = json!(format!("In use now: {folder}"));
                }
            }
            // Made by the server, and shown once in the answer (`apiKey`). It is not set like the others.
            Some("general.api_key") => {
                let label = if setting["value"] == "" { "Create key" } else { "Replace key" };
                action = json!({"label": label, "method": "POST", "path": "/settings/api-key"});
            }
            _ => {}
        }
        (setting["note"], setting["action"]) = (note, action);
    }
    json!({"settings": list, "sections": ar_db::settings::sections()})
}

#[derive(Deserialize)]
struct SettingBody {
    value: Value,
}

#[derive(Deserialize)]
struct FolderQuery {
    #[serde(default)]
    path: String,
}

/// The folders inside a folder on the machine AlphaReign runs on, for choosing the media folder.
/// A browser cannot look at that machine's disk, so AlphaReign lists it. Names only, admins only.
async fn list_folders(_admin: Admin, Query(query): Query<FolderQuery>) -> ApiResult<Json<Value>> {
    let raw = query.path;
    let out = tokio::task::spawn_blocking(move || -> ApiResult<Value> {
        let home = || {
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(std::path::PathBuf::from)
                .filter(|home| home.is_dir())
                .unwrap_or_else(|| std::path::PathBuf::from(if cfg!(windows) { "C:\\" } else { "/" }))
        };
        let asked = std::path::PathBuf::from(raw.trim());
        // Nothing typed, or not a full path: start from the home folder. A folder that is not there
        // yet (AlphaReign makes it when it is chosen) shows the nearest folder above it that is.
        let mut start = if asked.is_absolute() { asked.clone() } else { home() };
        while !start.is_dir() {
            match start.parent() {
                Some(parent) => start = parent.to_path_buf(),
                None => {
                    start = home();
                    break;
                }
            }
        }
        let entries = std::fs::read_dir(&start)
            .map_err(|e| ApiError::bad_request(format!("{} cannot be opened: {e}.", start.display())))?;
        let mut folders: Vec<String> = entries
            .flatten()
            .filter(|entry| entry.path().is_dir())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            // Hidden folders are never where media goes.
            .filter(|name| !name.starts_with('.') && !name.starts_with('$'))
            .collect();
        folders.sort_by_key(|name| name.to_lowercase());
        folders.truncate(500);
        Ok(json!({
            "path": start.display().to_string(),
            // False when the folder that was asked for is not there (yet) and one above it is shown.
            "exists": asked.as_os_str().is_empty() || asked == start,
            "parent": start.parent().map(|p| p.display().to_string()),
            "folders": folders.iter().map(|name| json!({"name": name, "path": start.join(name).display().to_string()})).collect::<Vec<_>>(),
            "freeBytes": fs4::available_space(&start).ok(),
        }))
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(Json(out))
}

/// Sign in to AniDB with what is saved in the settings.
async fn test_anidb(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Value>> {
    match state.anidb.test().await {
        Ok(message) => {
            // Which of the two uses of AniDB are on.
            let on_off = |on: bool| if on { "on" } else { "off" };
            let switches = format!(
                " Adding titles from AniDB is {}; hashing anime files is {}.",
                on_off(state.settings.get_bool("anidb.add_titles")),
                on_off(state.settings.get_bool("anidb.enabled"))
            );
            Ok(Json(json!({"ok": true, "message": format!("{message}{switches}")})))
        }
        Err(error) => {
            let mut message = error.to_string();
            if let Some(first) = message.get_mut(..1) {
                first.make_ascii_uppercase();
            }
            Err(ApiError::new(axum::http::StatusCode::BAD_GATEWAY, "upstream", format!("{message}.")))
        }
    }
}

#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct TmdbTest {
    /// A key that is not saved yet. Empty checks the saved one.
    key: String,
}

/// Check a TMDB key: the one sent, or the one saved in the settings.
async fn test_tmdb(State(state): State<AppState>, _admin: Admin, Json(body): Json<TmdbTest>) -> ApiResult<Json<Value>> {
    match state.catalog.tmdb().test(Some(&body.key)).await {
        Ok(()) => Ok(Json(json!({"ok": true, "message": "TMDB answered and accepted the key."}))),
        Err(ar_catalog::CatalogError::NotConfigured(reason)) => {
            let mut message = reason;
            if let Some(first) = message.get_mut(..1) {
                first.make_ascii_uppercase();
            }
            Err(ApiError::bad_request(format!("{message}.")))
        }
        Err(error) => Err(ApiError::new(axum::http::StatusCode::BAD_GATEWAY, "upstream", format!("{error}."))),
    }
}

/// Check the OpenSubtitles key and sign-in that are saved in the settings.
async fn test_subtitles(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Value>> {
    match state.subtitles.test().await {
        Ok(message) => Ok(Json(json!({"ok": true, "message": message}))),
        Err(error) => {
            let mut message = error.to_string();
            if let Some(first) = message.get_mut(..1) {
                first.make_ascii_uppercase();
            }
            Err(ApiError::new(axum::http::StatusCode::BAD_GATEWAY, "upstream", format!("{message}.")))
        }
    }
}

/// The tracker list as it is saved: one address on each line, each one checked.
fn checked_trackers(value: &Value) -> ApiResult<String> {
    let mut kept: Vec<&str> = Vec::new();
    for line in value.as_str().unwrap_or("").lines().map(str::trim).filter(|line| !line.is_empty()) {
        if !ar_torrent::is_tracker_address(line) {
            return Err(ApiError::bad_request(format!(
                "“{line}” is not a tracker address. It starts with udp://, http://, https://, ws:// or wss://."
            )));
        }
        if !kept.contains(&line) {
            kept.push(line);
        }
    }
    Ok(kept.join("\n"))
}

/// Check a media folder a person chose and make it ready: it must be a full path that AlphaReign can
/// write to. The folders of the libraries and of the downloads are made in it. Empty means
/// "back to the data folder".
/// Canonicalize `path`, or its deepest existing ancestor joined with the remaining tail, so
/// folder containment checks cannot be tricked by symlinks or `..` segments.
fn resolve_folder(path: &std::path::Path) -> std::path::PathBuf {
    let mut cleaned = std::path::PathBuf::new();
    for comp in path.components() {
        match comp {
            std::path::Component::ParentDir => {
                cleaned.pop();
            }
            std::path::Component::CurDir => {}
            other => cleaned.push(other.as_os_str()),
        }
    }
    let mut cursor = cleaned.as_path();
    let mut tail = Vec::new();
    while !cursor.exists() {
        let Some(name) = cursor.file_name() else { break };
        tail.push(name.to_os_string());
        let Some(parent) = cursor.parent() else { break };
        cursor = parent;
    }
    let mut out = std::fs::canonicalize(cursor).unwrap_or_else(|_| cursor.to_path_buf());
    for part in tail.into_iter().rev() {
        out.push(part);
    }
    out
}

fn paths_overlap(a: &std::path::Path, b: &std::path::Path) -> bool {
    let a = resolve_folder(a);
    let b = resolve_folder(b);
    a.starts_with(&b) || b.starts_with(&a)
}

fn prepare_media_folder(state: &AppState, value: &Value) -> ApiResult<String> {
    if state.catalog.media_folder_is_fixed() {
        return Err(ApiError::bad_request(
            "The media folder was given when AlphaReign was started (--media-dir or AR_MEDIA_DIR) and cannot be changed here.",
        ));
    }
    let text = value.as_str().unwrap_or("").trim().to_string();
    if text.is_empty() {
        return Ok(text);
    }
    let folder = std::path::PathBuf::from(&text);
    if !folder.is_absolute() {
        return Err(ApiError::bad_request("Give the full path of the folder, such as /srv/media or D:\\Media."));
    }
    let resolved = resolve_folder(&folder);
    let data_dir = resolve_folder(state.data_dir.as_path());
    if resolved == data_dir || data_dir.starts_with(&resolved) {
        return Err(ApiError::bad_request("The media folder must be separate from AlphaReign's data folder."));
    }
    let custom_cache = state.settings.get_text("streaming.cache_dir");
    if !custom_cache.trim().is_empty() && paths_overlap(&folder, std::path::Path::new(custom_cache.trim())) {
        return Err(ApiError::bad_request("The media folder must not overlap with the streaming cache folder."));
    }
    let inside = ar_db::media::inside(&state.db)?;
    let downloads = ar_db::media::downloads(&folder, inside.as_deref());
    let mut wanted = vec![downloads.join("usenet"), downloads.join("torrents")];
    for library in state.catalog.libraries()? {
        wanted.push(folder.join(&library.folder));
    }
    for path in wanted {
        std::fs::create_dir_all(&path)
            .map_err(|e| ApiError::bad_request(format!("AlphaReign cannot create {}: {e}.", path.display())))?;
    }
    // Being able to make a folder is not yet being able to write a file in it.
    let probe = folder.join(".alphareign-write-test");
    std::fs::write(&probe, b"alphareign")
        .map_err(|e| ApiError::bad_request(format!("AlphaReign cannot write in {text}: {e}.")))?;
    let _ = std::fs::remove_file(probe);
    Ok(text)
}

fn prepare_cache_folder(state: &AppState, value: &Value) -> ApiResult<String> {
    let text = value.as_str().unwrap_or("").trim().to_string();
    if text.is_empty() {
        return Ok(text);
    }
    let folder = std::path::PathBuf::from(&text);
    if !folder.is_absolute() {
        return Err(ApiError::bad_request(
            "Give the full path of a dedicated cache folder, or leave it blank for the default.",
        ));
    }
    let resolved = resolve_folder(&folder);
    let data_dir = resolve_folder(state.data_dir.as_path());
    if resolved == data_dir || data_dir.starts_with(&resolved) {
        return Err(ApiError::bad_request(
            "The streaming cache must be a dedicated folder, not AlphaReign's data folder or a folder above it.",
        ));
    }
    for protected in [
        state.catalog.libraries_root(),
        state.usenet.downloads_root(),
        state.torrents.downloads_root(),
        state.data_dir.join("downloads"),
        state.data_dir.join("backups"),
        state.data_dir.join("definitions"),
    ] {
        if paths_overlap(&resolved, &protected) {
            return Err(ApiError::bad_request(
                "The streaming cache folder must be separate from your media, downloads, and backup folders.",
            ));
        }
    }
    std::fs::create_dir_all(&folder)
        .map_err(|e| ApiError::bad_request(format!("AlphaReign cannot create {}: {e}.", folder.display())))?;
    Ok(text)
}

fn checked_ffmpeg_path(state: &AppState, value: &Value) -> ApiResult<String> {
    let text = value.as_str().unwrap_or("").trim().to_string();
    if text.is_empty() {
        return Ok(text);
    }
    let given = std::path::PathBuf::from(&text);
    if !given.is_absolute() {
        return Err(ApiError::bad_request(
            "Give the full path of the ffmpeg program or its folder, or leave it blank to use the system PATH.",
        ));
    }
    let canonical = std::fs::canonicalize(&given)
        .map_err(|e| ApiError::bad_request(format!("AlphaReign cannot find {}: {e}.", given.display())))?;
    for untrusted in [
        state.catalog.libraries_root(),
        state.usenet.downloads_root(),
        state.torrents.downloads_root(),
        state.data_dir.join("downloads"),
    ] {
        let root = resolve_folder(&untrusted);
        if canonical.starts_with(&root) {
            return Err(ApiError::bad_request("ffmpeg cannot be run from inside the media or downloads folders."));
        }
    }
    let exe_name = format!("ffmpeg{}", std::env::consts::EXE_SUFFIX);
    let binary = if canonical.is_dir() {
        let candidate = canonical.join(&exe_name);
        if !candidate.is_file() {
            return Err(ApiError::bad_request(format!("No {exe_name} binary was found inside {}.", given.display())));
        }
        candidate
    } else if canonical.is_file() {
        let matches_name = |p: &std::path::Path| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("ffmpeg") || n.eq_ignore_ascii_case("ffmpeg.exe"))
        };
        if !matches_name(&given) && !matches_name(&canonical) {
            return Err(ApiError::bad_request("The path must name the ffmpeg binary or the folder holding it."));
        }
        canonical
    } else {
        return Err(ApiError::bad_request("The path must name the ffmpeg binary or the folder holding it."));
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&binary).map(|m| m.permissions().mode()).unwrap_or(0);
        if mode & 0o111 == 0 {
            return Err(ApiError::bad_request(format!("{} is not executable.", binary.display())));
        }
    }
    Ok(text)
}

async fn update_setting(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(key): Path<String>,
    Json(body): Json<SettingBody>,
) -> ApiResult<Json<Value>> {
    if key == "general.api_key" {
        return Err(ApiError::bad_request("Use the regenerate action to change the API key."));
    }
    let value = match key.as_str() {
        "storage.media_dir" => json!(prepare_media_folder(&state, &body.value)?),
        "streaming.cache_dir" => json!(prepare_cache_folder(&state, &body.value)?),
        "streaming.ffmpeg_path" => json!(checked_ffmpeg_path(&state, &body.value)?),
        "torrents.trackers" => json!(checked_trackers(&body.value)?),
        _ => body.value,
    };
    state.settings.set(&key, value)?;
    tracing::info!(setting = %key, by = %admin.username, "setting changed");
    // Watching switched on: test ffmpeg now, in the background, not in front of the first viewer.
    if (key == "streaming.enabled" && state.settings.get_bool("streaming.enabled"))
        || key == "streaming.hardware"
        || key == "streaming.ffmpeg_path"
    {
        let streaming = state.streaming.clone();
        tokio::spawn(async move {
            if streaming.enabled() {
                streaming.detect_capabilities().await;
            }
        });
    }
    state.publish("settings", json!({"key": key}));
    Ok(Json(all_settings(&state)))
}

/// Make a new API key and show it once.
async fn regenerate_api_key(State(state): State<AppState>, Admin(admin): Admin) -> ApiResult<Json<Value>> {
    let key = auth::random_token();
    state.settings.set("general.api_key", json!(key))?;
    tracing::info!(by = %admin.username, "API key regenerated");
    state.publish("settings", json!({"key": "general.api_key"}));
    Ok(Json(json!({"apiKey": key})))
}

async fn list_jobs(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Value>> {
    Ok(Json(json!({
        "jobs": state.jobs.list(100)?,
        "schedules": state.jobs.schedules()?,
    })))
}

/// Server-sent events: one message per change, for signed-in users.
/// The first message of every event stream: the version of this AlphaReign. A page built for
/// another version reloads itself, or asks to, when the server was updated under it.
fn hello() -> Value {
    json!({"type": "hello", "data": {"version": VERSION}})
}

async fn events(
    State(state): State<AppState>,
    headers: HeaderMap,
    jar: CookieJar,
    user: User,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    // Non-admin users hear only what kind of thing changed, never internal job/download details
    // or ids of titles, requests, or streams from libraries they do not see.
    let limited = !user.is_admin();
    let initial_child = user.child.is_some();
    enum Cred {
        Session(String),
        Device(String),
        ApiKey,
    }
    let cred = if headers.contains_key("x-api-key") {
        Cred::ApiKey
    } else if let Some(bearer) = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
    {
        Cred::Device(bearer.trim().to_string())
    } else if let Some(token) = auth::session_token(&jar, &headers) {
        Cred::Session(token)
    } else {
        Cred::ApiKey
    };
    let first = tokio_stream::once(Ok(Event::default().data(hello().to_string())));
    let mut checked = std::time::Instant::now();
    let mut progress_told: Option<std::time::Instant> = None;
    let db = state.db.clone();
    let messages = BroadcastStream::new(state.events.subscribe()).map_while(move |message| {
        // An account that signed out, switched profiles, was disabled, or changed role hears no
        // more; its page connects again as what it is now.
        let users_changed = message.as_ref().is_ok_and(|value| value["type"] == "users");
        if users_changed || checked.elapsed() > Duration::from_secs(30) {
            checked = std::time::Instant::now();
            let current = match &cred {
                Cred::Session(token) => auth::user_for_session(&db, token).ok().flatten(),
                Cred::Device(token) => crate::devices::user_for_device(&db, token).ok().flatten(),
                Cred::ApiKey => auth::user_by_id(&db, user.id).ok().flatten(),
            };
            if !current
                .is_some_and(|now| now.id == user.id && now.role == user.role && now.child.is_some() == initial_child)
            {
                return None;
            }
        }
        Some(match message {
            // How far a download is comes every second. Without its numbers it makes the page ask
            // for the whole list, so these are told now and then.
            Ok(value) if limited && !value["data"]["doneBytes"].is_null() => {
                if progress_told.is_some_and(|at| at.elapsed() < Duration::from_secs(5)) {
                    return Some(None);
                }
                progress_told = Some(std::time::Instant::now());
                Some(json!({"type": value["type"]}))
            }
            Ok(value) if limited => Some(json!({"type": value["type"]})),
            Ok(value) => Some(value),
            // A slow browser missed some messages; tell it to reload its data.
            Err(_) => Some(json!({"type": "resync"})),
        })
    });
    let stream =
        first.chain(messages.filter_map(|value| value.map(|value| Ok(Event::default().data(value.to_string())))));
    Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(20)))
}

#[cfg(test)]
mod hello_tests {
    #[test]
    fn the_event_stream_starts_by_saying_its_version() {
        let hello = super::hello();
        assert_eq!(hello["type"], "hello");
        assert_eq!(hello["data"]["version"], env!("CARGO_PKG_VERSION"));
    }
}
