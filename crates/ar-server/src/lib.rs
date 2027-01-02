//! AlphaReign's HTTP server: the JSON API under `/api/v1`, a live update stream, and
//! the bundled front end.

pub mod access;
mod anidb_routes;
pub mod auth;
mod avatars;
mod catalog_routes;
pub mod devices;
mod discover;
pub mod download_routes;
pub mod error;
mod file_import_routes;
pub mod home;
mod import_routes;
mod indexer_routes;
mod library_list;
pub mod login_guard;
mod media_server_routes;
mod night_routes;
mod notice_routes;
pub mod notify;
pub mod offline_routes;
mod play_history;
mod profiles;
mod request_routes;
mod routes;
pub mod rule_routes;
pub mod stream_routes;
pub mod takeover_go_routes;
mod takeover_list_routes;
mod takeover_routes;
mod user_routes;
pub mod version_routes;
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
    /// Rules for files that are not wanted.
    pub file_rules: ar_rules::FileRules,
    pub data_dir: Arc<PathBuf>,
    pub started: Instant,
    /// Wrong sign-ins, counted to slow down guessing.
    pub login_guard: login_guard::LoginGuard,
    /// Wrong PINs of the profiles.
    pub pin_guard: profiles::PinGuard,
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
        let inside = ar_db::media::inside(&db).ok().flatten();
        let downloads = ar_db::media::downloads(&default_media_dir, inside.as_deref());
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
        streaming.set_library_root({
            let catalog = catalog.clone();
            Arc::new(move |id| catalog.library(id).ok().map(|library| catalog.library_path(&library)))
        });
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
        // A download taken for an episode whose videos are all named as other ones stops before they are fetched.
        let files_check = {
            let indexers = indexers.clone();
            std::sync::Arc::new(move |download_id: i64, videos: &[String]| {
                indexers.pack_lacks_episode(download_id, videos).unwrap_or_else(|error| {
                    tracing::warn!(download = download_id, %error, "the files of a download could not be checked");
                    None
                })
            })
        };
        let mut torrents = Torrents::new(db.clone(), settings.clone(), &data_dir)
            .with_default_downloads_root(downloads.join("torrents"))
            .with_inside(inside.clone())
            .with_files_known(pack_check.clone())
            .with_files_check(files_check.clone());
        if let Some(media) = &media_dir {
            torrents = torrents.with_downloads_root(ar_db::media::downloads(media, inside.as_deref()).join("torrents"));
        }
        let mut usenet = Usenet::new(db.clone(), settings.clone(), &data_dir)
            .with_default_downloads_root(downloads.join("usenet"))
            .with_inside(inside.clone())
            .with_files_known(pack_check)
            .with_files_check(files_check);
        if let Some(media) = &media_dir {
            usenet = usenet.with_downloads_root(ar_db::media::downloads(media, inside.as_deref()).join("usenet"));
        }
        let media_servers = MediaServers::new(db.clone(), lifecycle.clone());
        let import_sources = ar_sources::Connections::new(db.clone());
        let file_rules =
            ar_rules::FileRules::new(db.clone(), jobs.clone(), lifecycle.clone(), indexers.clone(), streaming.clone());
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
            file_rules,
            data_dir: Arc::new(data_dir),
            started: Instant::now(),
            login_guard: Default::default(),
            pin_guard: Default::default(),
            events,
        }
    }

    /// Season packs the file rules take as torrents are judged by one episode before the rest is fetched.
    pub fn judge_packs_early(&self, importer: ar_import::Importer) {
        use ar_import::Verdict;
        use ar_torrent::Look;
        let chooser = importer.clone();
        self.torrents.look_first(ar_torrent::FirstLook {
            choose: Box::new(move |id, videos| match chooser.wanted_of_pack(id, videos) {
                Ok(wanted) => wanted.map(|files| {
                    let place = |path: &PathBuf| videos.iter().position(|(video, _)| video == path);
                    files.iter().filter_map(|(path, _)| place(path)).collect()
                }),
                Err(error) => {
                    tracing::warn!(download = id, %error, "the first episode of a season pack could not be chosen");
                    Some(Vec::new())
                }
            }),
            judge: Box::new(move |id, folder, videos, place| {
                let importer = importer.clone();
                Box::pin(async move {
                    let path = &videos[place].0;
                    let items = match importer.wanted_of_pack(id, &videos) {
                        Ok(files) => files.unwrap_or_default().into_iter().find(|(video, _)| video == path),
                        Err(_) => None,
                    };
                    let Some((_, items)) = items else { return Look::Fetch };
                    let look = match importer.judge_early(id, folder.join(path), items).await {
                        Ok(Verdict::Refuse(why)) if why.starts_with(ar_import::VIDEO_UNREADABLE) => {
                            Look::Doubt { why, offer: false }
                        }
                        Ok(Verdict::Refuse(why)) => Look::Refuse(why),
                        Ok(Verdict::Shorter { why, offer }) => Look::Doubt { why, offer },
                        // Right so far, not wanted any more, or not to be told: the import has the last word.
                        Ok(
                            Verdict::Take { .. }
                            | Verdict::NotProven
                            | Verdict::NotWanted
                            | Verdict::CannotTell(_),
                        )
                        | Err(_) => Look::Fetch,
                    };
                    tracing::info!(download = id, file = %path.display(), ?look, "a season pack is judged by its first episode");
                    look
                })
            }),
        });
    }

    /// The files of releases nobody can take any more go. A torrent that seeds is left to the usual clean-up.
    pub async fn let_offers_go(&self) -> Result<usize, ar_rules::RuleError> {
        let gone = self.file_rules.offers_over()?;
        for one in &gone {
            if !one.torrent {
                self.usenet.remove_folder(one.download_id);
            } else if !one.seeding {
                self.torrents.remove(one.download_id).await;
            }
        }
        Ok(gone.len())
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

/// Refuse a change that a page of another site or another app sends with the person's cookie.
async fn guard_csrf(request: axum::extract::Request, next: axum::middleware::Next) -> axum::response::Response {
    use axum::response::IntoResponse;

    // The first account and a sign-in have no cookie yet, and a page elsewhere must not make them.
    let gives_cookie = matches!(request.uri().path().trim_end_matches('/'), "/setup" | "/auth/login");
    if from_another_page(request.method(), request.headers(), gives_cookie) {
        return error::ApiError::forbidden().into_response();
    }
    next.run(request).await
}

/// Whether a change comes from a page that is not AlphaReign's own, with nothing but the cookie
/// for proof.
///
/// The cookie is `SameSite=Strict`, so a browser sends it from no other site. What is left is
/// another app on another port of the same machine. A browser says so itself over https and on
/// localhost (`Sec-Fetch-Site`). Over plain http the page's address is compared with the one asked
/// for, and only the same machine with another port is refused: a reverse proxy may pass on its
/// own idea of the host, or leave its port out, and must not lock everyone out.
fn from_another_page(method: &axum::http::Method, headers: &axum::http::HeaderMap, gives_cookie: bool) -> bool {
    use axum::http::{Method, header};
    if matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS) {
        return false;
    }
    let text = |name: &str| headers.get(name).and_then(|v| v.to_str().ok()).map(str::trim);
    let own_proof =
        headers.contains_key("x-api-key") || text("authorization").is_some_and(|value| value.starts_with("Bearer "));
    let jar = axum_extra::extract::CookieJar::from_headers(headers);
    if own_proof || (!gives_cookie && auth::session_token(&jar, headers).is_none()) {
        return false;
    }
    if let Some(site) = text("sec-fetch-site") {
        return !matches!(site, "same-origin" | "none");
    }
    let Some(page) = text(header::ORIGIN.as_str()).or_else(|| text(header::REFERER.as_str())) else { return false };
    // A page with no address of its own, such as one in a sandboxed frame, says "null".
    let Some((page_host, page_port)) = page.split_once("://").and_then(|(_, rest)| host_and_port(rest)) else {
        return true;
    };
    let asked = |name: &str| text(name).and_then(|value| host_and_port(value.split(',').next().unwrap_or(value)));
    let hosts = [asked("host"), asked("x-forwarded-host")];
    let same = |port: Option<u16>| port.is_none() || page_port == port || (page_port.is_none() && port == Some(80));
    let on_this_machine: Vec<Option<u16>> =
        hosts.iter().flatten().filter(|(host, _)| *host == page_host).map(|(_, port)| *port).collect();
    !on_this_machine.is_empty() && !on_this_machine.into_iter().any(same)
}

/// `nas.lan:8282/path` as the name in lower case and the port.
fn host_and_port(text: &str) -> Option<(String, Option<u16>)> {
    let authority: axum::http::uri::Authority = text.trim().split(['/', '?', '#']).next()?.parse().ok()?;
    Some((authority.host().to_ascii_lowercase(), authority.port_u16()))
}

#[cfg(test)]
mod cross_page_tests {
    use super::from_another_page;
    use axum::http::{HeaderMap, HeaderName, HeaderValue, Method};

    fn post(headers: &[(&'static str, &'static str)]) -> bool {
        let mut map = HeaderMap::new();
        map.insert("cookie", HeaderValue::from_static("alphareign_session=x"));
        for (name, value) in headers {
            map.insert(HeaderName::from_static(name), HeaderValue::from_static(value));
        }
        from_another_page(&Method::POST, &map, false)
    }

    #[test]
    fn a_page_behind_any_usual_proxy_may_save() {
        // Straight, and through the Vite dev server.
        assert!(!post(&[("host", "nas:8282"), ("origin", "http://nas:8282")]));
        assert!(!post(&[("host", "nas"), ("origin", "http://nas")]));
        // nginx with nothing set: Host is the address behind it.
        assert!(!post(&[("host", "127.0.0.1:8282"), ("origin", "http://media.lan")]));
        assert!(!post(&[
            ("host", "127.0.0.1:8282"),
            ("origin", "https://media.example.com"),
            ("sec-fetch-site", "same-origin")
        ]));
        // nginx with `Host $host`: the port is left out.
        assert!(!post(&[("host", "nas"), ("origin", "http://nas:8080")]));
        // Host kept, port changed by the proxy, which says so.
        assert!(!post(&[("host", "nas:8282"), ("x-forwarded-host", "nas:8080"), ("origin", "http://nas:8080")]));
    }

    #[test]
    fn another_app_on_the_same_machine_may_not() {
        assert!(post(&[("host", "nas:8282"), ("origin", "http://nas:9000")]));
        assert!(post(&[("host", "nas:8282"), ("origin", "http://nas")]));
        assert!(post(&[("host", "nas:8282"), ("referer", "http://nas:9000/page")]));
        assert!(post(&[("host", "nas:8282"), ("origin", "null")]));
        assert!(post(&[("host", "nas:8282"), ("origin", "http://nas:8282"), ("sec-fetch-site", "same-site")]));
        // A key or a token is its own proof.
        assert!(!post(&[("host", "nas:8282"), ("origin", "http://nas:9000"), ("authorization", "Bearer t")]));
    }
}

/// The calls a child's profile may make: method and route.
pub fn for_a_child() -> &'static [(&'static str, &'static str)] {
    profiles::FOR_A_CHILD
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
        .merge(offline_routes::media())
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

/// Tell of what the database noted as changed, by whoever it was: also by the work in the background. At most
/// twice a second, so many changes at once are one message.
pub fn forward_changes(state: &AppState) {
    let state = state.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_millis(500));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            for kind in state.db.take_changes() {
                state.publish(kind, json!({}));
            }
        }
    });
}

/// Listen on `addr` until `shutdown` turns true.
pub async fn serve(state: AppState, addr: SocketAddr, mut shutdown: watch::Receiver<bool>) -> std::io::Result<()> {
    forward_job_events(&state);
    forward_download_events(&state);
    forward_changes(&state);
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
