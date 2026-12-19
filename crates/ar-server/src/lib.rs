//! AlphaReign's HTTP server: the JSON API under `/api/v1`, a live update stream, and
//! the bundled front end.

pub mod access;
mod anidb_routes;
pub mod auth;
mod catalog_routes;
pub mod devices;
pub mod download_routes;
pub mod error;
mod file_import_routes;
pub mod home;
mod import_routes;
mod indexer_routes;
pub mod login_guard;
mod media_server_routes;
mod notice_routes;
pub mod notify;
mod request_routes;
mod routes;
pub mod stream_routes;
mod user_routes;
mod web;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use ar_catalog::Catalog;
use ar_db::{Db, Settings};
use ar_indexers::Indexers;
use ar_jobs::Jobs;
use ar_lifecycle::Lifecycle;
use ar_mediaservers::MediaServers;
use ar_torrent::Torrents;
use ar_usenet::Usenet;
use axum::Router;
use serde_json::{Value, json};
use tokio::sync::{broadcast, watch};
use tower_http::compression::CompressionLayer;
use tower_http::trace::TraceLayer;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const COMMIT: &str = env!("AR_COMMIT");

/// Shared state for every request handler.
#[derive(Clone)]
pub struct AppState {
    pub db: Db,
    pub settings: Settings,
    pub jobs: Jobs,
    pub catalog: Catalog,
    pub lifecycle: Lifecycle,
    pub indexers: Indexers,
    pub usenet: Usenet,
    pub torrents: Torrents,
    pub subtitles: ar_subtitles::Subtitles,
    pub anidb: ar_anidb::AniDb,
    /// The names of every anime at AniDB, to search by name.
    pub anidb_titles: ar_anidb::titles::TitleIndex,
    pub media_servers: MediaServers,
    /// Saved Sonarr, Radarr and Shoko connections to import from.
    pub import_sources: ar_sources::Connections,
    /// Watching in AlphaReign: sessions, file facts, ffmpeg.
    pub streaming: ar_stream::Streaming,
    pub data_dir: Arc<PathBuf>,
    pub started: Instant,
    /// Wrong sign-ins, counted to slow down guessing.
    pub login_guard: login_guard::LoginGuard,
    /// Messages pushed to every connected browser.
    pub events: broadcast::Sender<Value>,
}

impl AppState {
    /// `media_dir`, when given at start, holds the library folders and the downloads. Without
    /// it they are in the folder set in the app, else in `default_media_dir`.
    pub fn new(
        db: Db,
        settings: Settings,
        jobs: Jobs,
        data_dir: PathBuf,
        media_dir: Option<PathBuf>,
        default_media_dir: PathBuf,
    ) -> Self {
        let (events, _) = broadcast::channel(512);
        let downloads = default_media_dir.join("downloads");
        let mut catalog =
            Catalog::new(db.clone(), settings.clone(), &data_dir).with_default_libraries_root(default_media_dir);
        if let Some(media) = &media_dir {
            catalog = catalog.with_libraries_root(media.clone());
        }
        let streaming = ar_stream::Streaming::new(
            db.clone(),
            settings.clone(),
            data_dir.clone(),
            file_resolver(db.clone(), catalog.clone()),
        );
        let lifecycle =
            Lifecycle::new(db.clone(), settings.clone(), jobs.clone(), catalog.clone()).with_active_check({
                let streaming = streaming.clone();
                Arc::new(move |item_id: i64| streaming.has_active_session_for_item(item_id))
            });
        let indexers = Indexers::new(db.clone(), jobs.clone(), catalog.clone(), lifecycle.clone())
            .with_definitions(ar_cardigann::Store::new(&data_dir.join("definitions")));
        let anidb = ar_anidb::AniDb::new(settings.clone());
        let subtitles = ar_subtitles::Subtitles::new(db.clone(), settings.clone(), catalog.clone());
        // A "season pack" whose file list shows one episode frees the episodes that wait for it.
        let pack_check = {
            let indexers = indexers.clone();
            std::sync::Arc::new(move |download_id: i64, videos: usize| {
                if let Err(error) = indexers.pack_files_known(download_id, videos) {
                    tracing::warn!(download = download_id, %error, "the episodes waiting for a pack could not be freed");
                }
            })
        };
        let mut torrents = Torrents::new(db.clone(), settings.clone(), &data_dir)
            .with_default_downloads_root(downloads.join("torrents"))
            .with_files_known(pack_check.clone())
            // A torrent taken for an episode whose file list names only other episodes stops before
            // its data is fetched.
            .with_files_check({
                let indexers = indexers.clone();
                std::sync::Arc::new(move |download_id: i64, videos: &[String]| {
                    indexers.pack_lacks_episode(download_id, videos).unwrap_or_else(|error| {
                        tracing::warn!(download = download_id, %error, "a torrent's file list could not be checked");
                        None
                    })
                })
            });
        if let Some(media) = &media_dir {
            torrents = torrents.with_downloads_root(media.join("downloads").join("torrents"));
        }
        let mut usenet = Usenet::new(db.clone(), settings.clone(), &data_dir)
            .with_default_downloads_root(downloads.join("usenet"))
            .with_files_known(pack_check);
        if let Some(media) = &media_dir {
            usenet = usenet.with_downloads_root(media.join("downloads").join("usenet"));
        }
        let media_servers = MediaServers::new(db.clone(), lifecycle.clone());
        let import_sources = ar_sources::Connections::new(db.clone());
        Self {
            db,
            settings,
            jobs,
            catalog,
            lifecycle,
            indexers,
            usenet,
            torrents,
            subtitles,
            anidb,
            anidb_titles: ar_anidb::titles::TitleIndex::new(&data_dir.join("cache")),
            media_servers,
            import_sources,
            streaming,
            data_dir: Arc::new(data_dir),
            started: Instant::now(),
            login_guard: Default::default(),
            events,
        }
    }

    /// `usenet` or `torrent`: which downloader a download belongs to.
    pub fn protocol_of(&self, download_id: i64) -> Result<String, ar_db::DbError> {
        use ar_db::rusqlite::OptionalExtension;
        let protocol: Option<String> = self
            .db
            .read()?
            .query_row("SELECT protocol FROM download WHERE id = ?1", [download_id], |r| r.get(0))
            .optional()
            .map_err(ar_db::DbError::from)?;
        Ok(protocol.unwrap_or_else(|| "usenet".into()))
    }

    /// Where libraries and downloads live now.
    pub fn media_dir(&self) -> PathBuf {
        self.catalog.libraries_root()
    }

    /// Send a message to every connected browser. `kind` names what changed.
    pub fn publish(&self, kind: &str, data: Value) {
        let _ = self.events.send(json!({"type": kind, "data": data}));
    }
}

/// Where a media file is on disk, and its item: for streaming.
fn file_resolver(db: Db, catalog: Catalog) -> ar_stream::Resolver {
    Arc::new(move |media_file_id| {
        use ar_db::rusqlite::OptionalExtension;
        let row: Option<(i64, String, i64)> = db
            .read()
            .ok()?
            .query_row(
                "SELECT library_id, path, item_id FROM media_file WHERE id = ?1 AND deleted_at IS NULL",
                [media_file_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .ok()
            .flatten();
        let row = row?;
        let library = catalog.library(row.0).ok()?;
        Some((catalog.library_path(&library).join(row.1), row.2))
    })
}

/// A request that takes longer than this is noted in the log.
const SLOW_REQUEST: std::time::Duration = std::time::Duration::from_millis(500);

/// Whether a request is worth a line in the log: slow, and not the event stream, which stays
/// open for as long as the page does.
fn is_slow(path: &str, took: std::time::Duration) -> bool {
    took >= SLOW_REQUEST && !path.ends_with("/events")
}

/// Note a slow request in the log, with its method, path, answer and time.
async fn note_slow_requests(request: axum::extract::Request, next: axum::middleware::Next) -> axum::response::Response {
    let method = request.method().clone();
    let path = request.uri().path().to_string();
    let started = std::time::Instant::now();
    let response = next.run(request).await;
    let took = started.elapsed();
    if is_slow(&path, took) {
        tracing::warn!(%method, %path, status = response.status().as_u16(), ms = took.as_millis() as u64, "a slow request");
    }
    response
}

/// Refuse cross-site state-changing browser requests authenticated solely by session cookie.
async fn guard_csrf(request: axum::extract::Request, next: axum::middleware::Next) -> axum::response::Response {
    use axum::response::IntoResponse;

    let method = request.method();
    let safe_method =
        matches!(*method, axum::http::Method::GET | axum::http::Method::HEAD | axum::http::Method::OPTIONS);
    if !safe_method {
        let headers = request.headers();
        let uses_header_auth = headers.contains_key("x-api-key")
            || headers
                .get(axum::http::header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.starts_with("Bearer "));
        let jar = axum_extra::extract::CookieJar::from_headers(headers);
        let uses_cookie = jar.get(auth::SESSION_COOKIE).is_some();
        if uses_cookie && !uses_header_auth {
            if let Some(site) = headers.get("sec-fetch-site").and_then(|v| v.to_str().ok())
                && !matches!(site.trim(), "same-origin" | "none")
            {
                return error::ApiError::forbidden().into_response();
            }
            fn authority_of(url: &str) -> Option<&str> {
                url.split("://").nth(1).and_then(|rest| rest.split(['/', '?', '#']).next()).filter(|h| !h.is_empty())
            }
            let matches_host = |candidate: &str| -> bool {
                let host = headers.get(axum::http::header::HOST).and_then(|v| v.to_str().ok());
                let fwd_host = headers
                    .get("x-forwarded-host")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.split(',').next())
                    .map(str::trim);
                host.is_some_and(|h| h.eq_ignore_ascii_case(candidate))
                    || fwd_host.is_some_and(|h| h.eq_ignore_ascii_case(candidate))
            };
            if let Some(origin) = headers.get(axum::http::header::ORIGIN).and_then(|v| v.to_str().ok()) {
                let ok = authority_of(origin).is_some_and(matches_host);
                if !ok {
                    return error::ApiError::forbidden().into_response();
                }
            } else if let Some(referer) = headers.get(axum::http::header::REFERER).and_then(|v| v.to_str().ok())
                && !authority_of(referer).is_some_and(matches_host)
            {
                return error::ApiError::forbidden().into_response();
            }
        }
    }
    next.run(request).await
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .nest("/api/v1", routes::api(state.clone()).layer(axum::middleware::from_fn(guard_csrf)))
        .fallback(web::serve)
        .layer(axum::middleware::from_fn(note_slow_requests))
        .layer(CompressionLayer::new())
        // A request that fails is told to the person who made it. In the log it is a warning:
        // a server that does not answer a connection test is not a fault of AlphaReign.
        .layer(
            TraceLayer::new_for_http()
                .on_failure(tower_http::trace::DefaultOnFailure::new().level(tracing::Level::WARN)),
        )
        // Video does not compress, and a segment may wait for ffmpeg on purpose: outside both layers.
        .merge(stream_routes::media())
        .with_state(state)
}

/// Forward job state changes to the browser event stream.
fn forward_job_events(state: &AppState) {
    let mut jobs = state.jobs.subscribe();
    let state = state.clone();
    tokio::spawn(async move {
        loop {
            match jobs.recv().await {
                Ok(event) => state.publish("job", serde_json::to_value(event).unwrap_or(Value::Null)),
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });
}

/// Forward download progress and state changes to the browser event stream.
fn forward_download_events(state: &AppState) {
    forward_events(state, state.usenet.subscribe());
    forward_events(state, state.torrents.subscribe());
}

fn forward_events(state: &AppState, mut downloads: broadcast::Receiver<Value>) {
    let state = state.clone();
    tokio::spawn(async move {
        loop {
            match downloads.recv().await {
                Ok(event) => {
                    // A state change also changes what the title pages show.
                    if event.get("state").is_some() {
                        state.publish("titles", json!({}));
                    }
                    state.publish("downloads", event);
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });
}

/// Listen on `addr` until `shutdown` turns true.
pub async fn serve(state: AppState, addr: SocketAddr, mut shutdown: watch::Receiver<bool>) -> std::io::Result<()> {
    forward_job_events(&state);
    forward_download_events(&state);
    let listener = tokio::net::TcpListener::bind(addr).await?;
    let local = listener.local_addr()?;
    tracing::info!("AlphaReign {VERSION} ({COMMIT}) listening on http://{local}");
    // The web app inside this build: from the same commit, or (a stale build) another.
    match web::build_stamp() {
        Some(stamp) if stamp == format!("{VERSION} {COMMIT}") => {
            tracing::info!(web = %stamp, "the web app in this build is from the same commit")
        }
        Some(stamp) => {
            tracing::warn!(web = %stamp, server = %format!("{VERSION} {COMMIT}"), "the web app in this build is from another commit")
        }
        None => tracing::warn!("the web app in this build carries no build stamp"),
    }
    // 0.0.0.0 is every address of this machine, and not one a browser can open.
    if local.ip().is_unspecified() || local.ip().is_loopback() {
        tracing::info!("open http://localhost:{} in a browser on this computer", local.port());
    }
    // The address of each caller is passed on, for the count of wrong sign-ins.
    axum::serve(listener, router(state).into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(async move {
            while !*shutdown.borrow() {
                if shutdown.changed().await.is_err() {
                    break;
                }
            }
        })
        .await
}

#[cfg(test)]
mod slow_tests {
    use std::time::Duration;

    #[test]
    fn a_slow_request_is_noted_and_the_event_stream_is_not() {
        assert!(super::is_slow("/api/v1/titles/3", Duration::from_millis(800)));
        assert!(!super::is_slow("/api/v1/titles/3", Duration::from_millis(120)));
        assert!(!super::is_slow("/api/v1/events", Duration::from_secs(3600)));
    }
}
