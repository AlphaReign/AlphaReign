//! Imports from stand-ins for Sonarr, Radarr, Shoko, Plex and Jellyfin, with a stand-in TMDB.
//!
//! The stand-ins answer in the shape of each app's API (Sonarr and Radarr API v3, Shoko API v3,
//! Plex and Jellyfin as the media server tests use them). They record every request, so the tests
//! can check that an import only ever reads.

use std::collections::HashMap;
use std::fs::File;
use std::net::SocketAddr;
use std::path::{Path as FsPath, PathBuf};
use std::sync::{Arc, Mutex};

use ar_catalog::{Catalog, Tmdb};
use ar_db::{Db, Settings};
use ar_import::Importer;
use ar_jobs::Jobs;
use ar_lifecycle::{ItemState, Lifecycle};
use ar_sources::{Connections, ImportMode, Sources};
use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};

type Seen = Arc<Mutex<Vec<String>>>;

/// Keeps the method of every request a stand-in gets.
async fn note(State(seen): State<Seen>, request: Request, next: Next) -> Response {
    seen.lock().unwrap().push(format!("{} {}", request.method(), request.uri().path()));
    next.run(request).await
}

async fn start(app: Router, seen: Seen) -> String {
    let app = app.layer(middleware::from_fn_with_state(seen, note));
    let listener = tokio::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

type Q = Query<HashMap<String, String>>;

// ----- TMDB ---------------------------------------------------------------------------------

fn movie_json(id: i64) -> Option<Value> {
    let (title, date, imdb) = match id {
        949 => ("Heat", "1995-12-15", "tt0113277"),
        603 => ("The Matrix", "1999-03-31", "tt0133093"),
        807 => ("Se7en", "1995-09-22", "tt0114369"),
        348 => ("Alien", "1979-05-25", "tt0078748"),
        _ => return None,
    };
    Some(json!({"id": id, "title": title, "original_title": title, "release_date": date,
                "runtime": 120, "status": "Released", "imdb_id": imdb}))
}

/// Breaking Bad (1396): two seasons of two episodes. Frieren (2000): one season of two.
fn show_json(id: i64, q: &HashMap<String, String>) -> Option<Value> {
    let (name, tvdb, seasons) = match id {
        1396 => ("Breaking Bad", 81189, 2),
        2000 => ("Frieren", 424536, 1),
        _ => return None,
    };
    let mut body = json!({
        "id": id, "name": name, "original_name": name, "first_air_date": "2008-01-20", "status": "Ended",
        "seasons": (1..=seasons).map(|s| json!({"season_number": s, "episode_count": 2})).collect::<Vec<_>>(),
        "external_ids": {"tvdb_id": tvdb}
    });
    for part in q.get("append_to_response").map(String::as_str).unwrap_or("").split(',') {
        if let Some(season) = part.strip_prefix("season/").and_then(|s| s.parse::<i64>().ok()) {
            body[part] = json!({"episodes": (1..=2).map(|e| json!({
                "season_number": season, "episode_number": e, "name": format!("S{season}E{e}"),
                "air_date": format!("2008-0{season}-1{e}")})).collect::<Vec<_>>()});
        }
    }
    Some(body)
}

async fn tmdb() -> String {
    let app = Router::new()
        .route(
            "/3/movie/{id}",
            get(|Path(id): Path<i64>| async move { movie_json(id).map(Json).ok_or(StatusCode::NOT_FOUND) }),
        )
        .route(
            "/3/tv/{id}",
            get(|Path(id): Path<String>, Query(q): Q| async move {
                id.parse().ok().and_then(|id| show_json(id, &q)).map(Json).ok_or(StatusCode::NOT_FOUND)
            }),
        )
        .route(
            "/3/find/{id}",
            get(|Path(id): Path<String>, Query(q): Q| async move {
                Json(match (id.as_str(), q.get("external_source").map(String::as_str)) {
                    ("81189", Some("tvdb_id")) => json!({"movie_results": [], "tv_results": [{"id": 1396}]}),
                    ("tt0114369", Some("imdb_id")) => json!({"movie_results": [{"id": 807}], "tv_results": []}),
                    _ => json!({"movie_results": [], "tv_results": []}),
                })
            }),
        );
    start(app, Seen::default()).await
}

// ----- Sonarr and Radarr --------------------------------------------------------------------

fn key_ok(headers: &HeaderMap, name: &str) -> Result<(), StatusCode> {
    if headers.get(name).and_then(|v| v.to_str().ok()) == Some("app-key") {
        Ok(())
    } else {
        Err(StatusCode::UNAUTHORIZED)
    }
}

async fn sonarr(seen: Seen) -> String {
    let app = Router::new()
        .route(
            "/api/v3/system/status",
            get(|h: HeaderMap| async move {
                key_ok(&h, "x-api-key")?;
                Ok::<_, StatusCode>(Json(json!({"appName": "Sonarr", "version": "4.0.14.2939"})))
            }),
        )
        .route("/api/v3/qualityprofile", get(|| async { Json(json!([{"id": 4, "name": "HD-1080p"}])) }))
        .route(
            "/api/v3/series",
            get(|h: HeaderMap| async move {
                key_ok(&h, "x-api-key")?;
                // An older Sonarr that sends tmdbId 0: the TVDB id finds it at TMDB.
                Ok::<_, StatusCode>(Json(json!([{
                    "id": 1, "title": "Breaking Bad", "year": 2008, "tvdbId": 81189, "tmdbId": 0, "imdbId": "tt0903747",
                    "seriesType": "standard", "monitored": true, "qualityProfileId": 4,
                    "path": "/tv/Breaking Bad", "rootFolderPath": "/tv/",
                    "seasons": [{"seasonNumber": 0, "monitored": false}, {"seasonNumber": 1, "monitored": true},
                                {"seasonNumber": 2, "monitored": false}],
                    "statistics": {"episodeFileCount": 0}
                }])))
            }),
        )
        .route(
            "/api/v3/episode",
            get(|Query(q): Q| async move {
                assert_eq!(q.get("seriesId").map(String::as_str), Some("1"));
                Json(json!([
                    {"id": 101, "seriesId": 1, "seasonNumber": 1, "episodeNumber": 1, "episodeFileId": 11, "hasFile": true, "monitored": true},
                    {"id": 102, "seriesId": 1, "seasonNumber": 1, "episodeNumber": 2, "episodeFileId": 0, "hasFile": false, "monitored": true}
                ]))
            }),
        )
        .route(
            "/api/v3/episodefile",
            get(|| async {
                Json(json!([{"id": 11, "seriesId": 1, "seasonNumber": 1, "relativePath": "Season 01/Breaking.Bad.S01E01.mkv",
                             "path": "/tv/Breaking Bad/Season 01/Breaking.Bad.S01E01.mkv", "size": 1000}]))
            }),
        );
    start(app, seen).await
}

async fn radarr(seen: Seen) -> String {
    let app = Router::new()
        .route(
            "/api/v3/system/status",
            get(|h: HeaderMap| async move {
                key_ok(&h, "x-api-key")?;
                Ok::<_, StatusCode>(Json(json!({"appName": "Radarr", "version": "5.26.2"})))
            }),
        )
        .route("/api/v3/qualityprofile", get(|| async { Json(json!([{"id": 1, "name": "Any"}])) }))
        .route(
            "/api/v3/movie",
            get(|h: HeaderMap| async move {
                key_ok(&h, "x-api-key")?;
                Ok::<_, StatusCode>(Json(json!([
                    // On disk, in the AlphaReign Movies folder as Radarr sees it under /movies.
                    {"id": 1, "title": "Heat", "year": 1995, "tmdbId": 949, "imdbId": "tt0113277", "monitored": true,
                     "hasFile": false, "rootFolderPath": "/movies", "path": "/movies/Heat (1995)", "qualityProfileId": 1,
                     "movieFile": {"id": 5, "relativePath": "Heat.1995.1080p.BluRay.x264-GRP.mkv",
                                   "path": "/movies/Heat (1995)/Heat.1995.1080p.BluRay.x264-GRP.mkv", "size": 1000}},
                    // Looked out for, not there yet.
                    {"id": 2, "title": "The Matrix", "year": 1999, "tmdbId": 603, "monitored": true, "hasFile": false,
                     "rootFolderPath": "/movies", "qualityProfileId": 1},
                    // Not looked out for, and known by its IMDb id only.
                    {"id": 3, "title": "Se7en", "year": 1995, "tmdbId": 0, "imdbId": "tt0114369", "monitored": false,
                     "hasFile": false, "rootFolderPath": "/movies", "qualityProfileId": 1},
                    // Radarr has a file AlphaReign cannot see.
                    {"id": 4, "title": "Alien", "year": 1979, "tmdbId": 348, "monitored": true, "hasFile": true,
                     "rootFolderPath": "/movies", "qualityProfileId": 1,
                     "movieFile": {"id": 6, "path": "/movies/Alien (1979)/Alien.mkv", "size": 1000}}
                ])))
            }),
        );
    start(app, seen).await
}

async fn shoko(seen: Seen) -> String {
    let app = Router::new().route(
        "/api/v3/Series",
        get(|h: HeaderMap, Query(q): Q| async move {
            key_ok(&h, "apikey")?;
            let series = [
                json!({"Name": "Frieren", "IDs": {"ID": 1, "AniDB": 17617, "TvDB": [], "IMDB": [], "TMDB": {"Movie": [], "Show": [2000]}}}),
                json!({"Name": "Breaking Bad?", "IDs": {"ID": 2, "AniDB": 9, "TvDB": [81189], "IMDB": [], "TMDB": {"Movie": [], "Show": []}}}),
                json!({"Name": "Unlinked", "IDs": {"ID": 3, "AniDB": 5, "TvDB": [], "IMDB": [], "TMDB": {"Movie": [], "Show": []}}}),
            ];
            // Two to a page, to go through the pages.
            let size: usize = q.get("pageSize").and_then(|s| s.parse().ok()).unwrap_or(50).min(2);
            let page: usize = q.get("page").and_then(|s| s.parse().ok()).unwrap_or(1);
            let list: Vec<Value> = series.iter().skip((page - 1) * size).take(size).cloned().collect();
            Ok::<_, StatusCode>(Json(json!({"Total": series.len(), "List": list})))
        }),
    );
    start(app, seen).await
}

// ----- Plex and Jellyfin --------------------------------------------------------------------

// ----- the world ----------------------------------------------------------------------------

struct World {
    db: Db,
    catalog: Catalog,
    lifecycle: Lifecycle,
    sources: Sources,
    connections: Connections,
    root: PathBuf,
    admin: i64,
    movies: i64,
    series: i64,
    anime: i64,
}

fn file(path: &FsPath) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    File::create(path).unwrap().set_len(1000).unwrap();
}

async fn world() -> World {
    let db = Db::open_temp().unwrap();
    let data_dir = db.path().parent().unwrap().to_path_buf();
    let settings = Settings::load(db.clone()).unwrap();
    settings.set("metadata.tmdb_api_key", json!("good-key")).unwrap();
    settings.set("jit.enabled", json!(true)).unwrap();
    let tmdb_url = tmdb().await;
    let tmdb = Tmdb::with_bases(
        settings.clone(),
        data_dir.join("cache"),
        &format!("{tmdb_url}/3"),
        &format!("{tmdb_url}/img"),
    );
    let catalog = Catalog::new(db.clone(), settings.clone(), &data_dir).with_tmdb(tmdb);
    let jobs = Jobs::new(db.clone(), 1);
    let lifecycle = Lifecycle::new(db.clone(), settings, jobs.clone(), catalog.clone());
    let importer = Importer::new(db.clone(), jobs.clone(), catalog.clone(), lifecycle.clone());
    let sources = Sources::new(db.clone(), catalog.clone(), lifecycle.clone(), importer);
    let movies = catalog.create_library("Movies", "movie", "keep", 1).unwrap();
    let series = catalog.create_library("Series", "series", "keep", 1).unwrap().id;
    let anime = catalog.create_library("Anime", "anime", "jit", 1).unwrap().id;
    let root = catalog.library_path(&movies).parent().unwrap().to_path_buf();
    db.write().execute("INSERT INTO user (username, role, created_at) VALUES ('admin', 'admin', 1)", []).unwrap();
    World {
        connections: Connections::new(db.clone()),
        db,
        catalog,
        lifecycle,
        sources,
        root,
        admin: 1,
        movies: movies.id,
        series,
        anime,
    }
}

impl World {
    fn title(&self, source: &str, value: &str) -> Option<ar_catalog::TitleDetail> {
        self.catalog.title_id_for(source, value).unwrap().map(|id| self.catalog.title(id).unwrap())
    }

    fn state(&self, title: &ar_catalog::TitleDetail, season: Option<i64>, number: Option<i64>) -> ItemState {
        let item = title
            .items
            .iter()
            .find(|i| i.season_number == season && i.episode_number == number)
            .expect("the item is there");
        self.lifecycle.item_state(item.id).unwrap()
    }

    fn requests(&self) -> i64 {
        self.db.read().unwrap().query_row("SELECT count(*) FROM request", [], |r| r.get(0)).unwrap()
    }

    fn files(&self) -> i64 {
        self.db.read().unwrap().query_row("SELECT count(*) FROM media_file", [], |r| r.get(0)).unwrap()
    }
}

fn only_reads(seen: &Seen) {
    let seen = seen.lock().unwrap();
    assert!(!seen.is_empty());
    assert!(seen.iter().all(|r| r.starts_with("GET ")), "{seen:?}");
}

impl World {
    fn watch_marks(&self) -> i64 {
        self.db.read().unwrap().query_row("SELECT count(*) FROM watch_state", [], |r| r.get(0)).unwrap()
    }
}

#[tokio::test]
async fn sonarr_radarr_and_shoko_bring_in_metadata_as_requested_once() {
    let w = world().await;
    let seen = Seen::default();
    let (sonarr, radarr, shoko) = (sonarr(seen.clone()).await, radarr(seen.clone()).await, shoko(seen.clone()).await);
    // Radarr and Sonarr have these files, and they are even in the library folders: they are
    // still not taken, since files come from Plex and Jellyfin only.
    file(&w.root.join("Movies/Heat (1995)/Heat.1995.1080p.BluRay.x264-GRP.mkv"));
    file(&w.root.join("Series/Breaking Bad/Season 01/Breaking.Bad.S01E01.mkv"));

    assert_eq!(w.connections.check("radarr", &radarr, "app-key").await.unwrap(), "Radarr 5.26.2");
    assert!(w.connections.check("radarr", &radarr, "wrong").await.is_err());
    assert!(w.connections.check("radarr", "ftp://x", "app-key").await.is_err());
    assert_eq!(w.connections.check("shoko", &shoko, "app-key").await.unwrap(), "Shoko");
    let r = w.connections.save(None, "radarr", "", &radarr, "app-key").unwrap();
    assert_eq!(r.name, "Radarr");
    assert!(w.connections.save(None, "radarr", "radarr", &radarr, "app-key").is_err(), "the name is taken");
    let s = w.connections.save(None, "sonarr", "TV", &sonarr, "app-key").unwrap();
    let k = w.connections.save(None, "shoko", "Anime", &shoko, "app-key").unwrap();
    // Saving again with no key keeps the key.
    w.connections.save(Some(s.id), "sonarr", "TV", &sonarr, "").unwrap();
    assert!(!serde_json::to_string(&w.connections.list().unwrap()).unwrap().contains("app-key"));

    // Radarr: what it looks out for is requested; Se7en, which it does not, only comes in.
    let report = w.sources.import_app(r.id, w.admin, ImportMode::Requested).await.unwrap();
    assert_eq!((report.titles, report.added, report.known), (4, 4, 0));
    // Alien is not: Radarr has its file and AlphaReign does not see it.
    assert_eq!((report.requested, report.watched, report.files_added), (2, 0, 0), "{:?}", report.skipped);
    assert!(report.skipped.iter().any(|skipped| format!("{skipped:?}").contains("Radarr has files of it")));
    let heat = w.title("tmdb_movie", "949").unwrap();
    assert_eq!(heat.library_id, Some(w.movies));
    assert!(heat.files.is_empty());
    assert_eq!(w.state(&heat, None, None), ItemState::Wanted);
    assert_eq!(w.state(&w.title("tmdb_movie", "603").unwrap(), None, None), ItemState::Wanted);
    assert_eq!(w.state(&w.title("tmdb_movie", "807").unwrap(), None, None), ItemState::NotOnDisk);
    assert_eq!(w.state(&w.title("tmdb_movie", "348").unwrap(), None, None), ItemState::NotOnDisk);

    // Sonarr: season 1 is looked out for, season 2 is not.
    let report = w.sources.import_app(s.id, w.admin, ImportMode::Requested).await.unwrap();
    assert_eq!((report.added, report.requested, report.files_added), (1, 1, 0), "{:?}", report.skipped);
    let bb = w.title("tmdb_tv", "1396").unwrap();
    assert_eq!(bb.library_id, Some(w.series));
    assert_eq!(w.state(&bb, Some(1), Some(1)), ItemState::Wanted);
    assert_eq!(w.state(&bb, Some(1), Some(2)), ItemState::Wanted);
    assert_eq!(w.state(&bb, Some(2), Some(1)), ItemState::NotOnDisk);
    let request = w.lifecycle.requests(None).unwrap().into_iter().find(|r| r.title_id == bb.id).unwrap();
    assert_eq!(request.seasons, Some(vec![1]));

    // Shoko: Frieren is new, goes to the anime library and is requested there, kept although that
    // library is just-in-time; Breaking Bad is found by its TVDB id, stays where it is, and already
    // has its request.
    let report = w.sources.import_app(k.id, w.admin, ImportMode::Requested).await.unwrap();
    assert_eq!((report.titles, report.added, report.known, report.requested), (3, 1, 1, 1));
    assert_eq!(report.skipped.len(), 1);
    assert!(
        report.skipped[0].0 == "Unlinked" && report.skipped[0].1.contains("AniDB id alone (5)"),
        "{:?}",
        report.skipped
    );
    let frieren = w.title("tmdb_tv", "2000").unwrap();
    assert_eq!((frieren.library_id, frieren.retention.as_str()), (Some(w.anime), "keep"));
    assert_eq!(frieren.external_ids.get("anidb").map(String::as_str), Some("17617"));
    assert_eq!(w.title("tmdb_tv", "1396").unwrap().library_id, Some(w.series));

    // Running all three again changes nothing.
    let (titles, requests) = (w.catalog.titles(None).unwrap().len(), w.requests());
    for id in [r.id, s.id, k.id] {
        let again = w.sources.import_app(id, w.admin, ImportMode::Requested).await.unwrap();
        assert_eq!((again.added, again.requested), (0, 0), "{again:?}");
    }
    assert_eq!((w.catalog.titles(None).unwrap().len(), w.requests(), w.files()), (titles, requests, 0));
    only_reads(&seen);
    // Their files were never even asked for.
    assert!(!seen.lock().unwrap().iter().any(|r| r.contains("episodefile") || r.contains("/api/v3/episode")));
}

#[tokio::test]
async fn titles_imported_as_watched_are_seen_and_not_fetched() {
    let w = world().await;
    let (radarr, sonarr) = (radarr(Seen::default()).await, sonarr(Seen::default()).await);
    let r = w.connections.save(None, "radarr", "", &radarr, "app-key").unwrap();
    let s = w.connections.save(None, "sonarr", "", &sonarr, "app-key").unwrap();

    let report = w.sources.import_app(r.id, w.admin, ImportMode::Watched).await.unwrap();
    assert_eq!((report.added, report.requested, report.watched), (4, 0, 4), "{:?}", report.skipped);
    let report = w.sources.import_app(s.id, w.admin, ImportMode::Watched).await.unwrap();
    assert_eq!((report.added, report.requested, report.watched), (1, 0, 1));
    assert_eq!(w.requests(), 0);
    // Four movies and the four episodes of Breaking Bad are marked as seen; nothing is wanted.
    assert_eq!(w.watch_marks(), 8);
    let bb = w.title("tmdb_tv", "1396").unwrap();
    assert_eq!(w.state(&bb, Some(2), Some(2)), ItemState::NotOnDisk);
    assert_eq!(w.state(&w.title("tmdb_movie", "603").unwrap(), None, None), ItemState::NotOnDisk);

    // Again: nothing new to mark.
    assert_eq!(w.sources.import_app(r.id, w.admin, ImportMode::Watched).await.unwrap().watched, 0);
    assert_eq!(w.watch_marks(), 8);
}

#[tokio::test]
async fn titles_that_are_only_added_are_not_requested_and_not_marked() {
    let w = world().await;
    let (radarr, sonarr) = (radarr(Seen::default()).await, sonarr(Seen::default()).await);
    let r = w.connections.save(None, "radarr", "", &radarr, "app-key").unwrap();
    let s = w.connections.save(None, "sonarr", "", &sonarr, "app-key").unwrap();

    let report = w.sources.import_app(r.id, w.admin, ImportMode::Added).await.unwrap();
    assert_eq!((report.added, report.requested, report.watched), (4, 0, 0), "{:?}", report.skipped);
    let report = w.sources.import_app(s.id, w.admin, ImportMode::Added).await.unwrap();
    assert_eq!((report.added, report.requested, report.watched), (1, 0, 0));
    assert_eq!((w.requests(), w.watch_marks()), (0, 0));
    assert_eq!(w.state(&w.title("tmdb_movie", "603").unwrap(), None, None), ItemState::NotOnDisk);

    // Again: the titles are known and nothing else changes.
    let again = w.sources.import_app(r.id, w.admin, ImportMode::Added).await.unwrap();
    assert_eq!((again.added, again.known), (0, 4));
    // A later import as requested asks for them.
    let report = w.sources.import_app(r.id, w.admin, ImportMode::Requested).await.unwrap();
    assert!(report.requested > 0);
}

#[tokio::test]
async fn a_file_that_is_in_the_library_folder_is_not_fetched_again() {
    let w = world().await;
    let radarr = radarr(Seen::default()).await;
    let r = w.connections.save(None, "radarr", "", &radarr, "app-key").unwrap();
    // The titles come in first, then a file of one of them is found in the folder.
    w.sources.import_app(r.id, w.admin, ImportMode::Added).await.unwrap();
    let matrix = w.title("tmdb_movie", "603").unwrap();
    let path = w.root.join(format!("Movies/{0} ({1})/{0} ({1}).mkv", matrix.name, matrix.year.unwrap()));
    file(&path);
    // Large enough to be taken for a movie; the file holds nothing, so it takes no room.
    File::options().write(true).open(&path).unwrap().set_len(600 * 1024 * 1024).unwrap();

    let report = w.sources.import_app(r.id, w.admin, ImportMode::Requested).await.unwrap();
    assert_eq!(report.files_added, 1, "{:?}", report.skipped);
    assert_eq!(w.state(&w.title("tmdb_movie", "603").unwrap(), None, None), ItemState::OnDisk);
    assert_eq!(w.files(), 1);
}

#[tokio::test]
async fn what_shoko_keeps_goes_to_an_anime_library_that_is_made_when_there_is_none() {
    let w = world().await;
    w.catalog.delete_library(w.anime).unwrap();
    let shoko = shoko(Seen::default()).await;
    let s = w.connections.save(None, "shoko", "", &shoko, "app-key").unwrap();
    let report = w.sources.import_app(s.id, w.admin, ImportMode::Added).await.unwrap();
    assert!(report.added > 0, "{:?}", report.skipped);
    let libraries = w.catalog.libraries().unwrap();
    let anime = libraries.iter().find(|l| l.kind == "anime").expect("an anime library was made");
    assert_eq!((anime.name.as_str(), anime.retention.as_str()), ("Anime", "keep"));
    let in_anime: i64 =
        w.db.read()
            .unwrap()
            .query_row("SELECT count(*) FROM title WHERE kind = 'series' AND library_id = ?1", [anime.id], |r| r.get(0))
            .unwrap();
    let series_elsewhere: i64 = w
        .db
        .read()
        .unwrap()
        .query_row("SELECT count(*) FROM title WHERE kind = 'series' AND library_id != ?1", [anime.id], |r| r.get(0))
        .unwrap();
    assert!(in_anime > 0);
    assert_eq!(series_elsewhere, 0);
    // A second import makes no second library.
    w.sources.import_app(s.id, w.admin, ImportMode::Added).await.unwrap();
    assert_eq!(w.catalog.libraries().unwrap().iter().filter(|l| l.kind == "anime").count(), 1);
}

#[tokio::test]
async fn a_library_goes_with_its_titles_and_the_files_stay_on_disk() {
    let w = world().await;
    let radarr = radarr(Seen::default()).await;
    let r = w.connections.save(None, "radarr", "", &radarr, "app-key").unwrap();
    w.sources.import_app(r.id, w.admin, ImportMode::Added).await.unwrap();
    let matrix = w.title("tmdb_movie", "603").unwrap();
    let path = w.root.join(format!("Movies/{0} ({1})/{0} ({1}).mkv", matrix.name, matrix.year.unwrap()));
    file(&path);
    File::options().write(true).open(&path).unwrap().set_len(600 * 1024 * 1024).unwrap();
    // Requested: the file is found and the other movies are asked for.
    w.sources.import_app(r.id, w.admin, ImportMode::Requested).await.unwrap();
    assert!(w.requests() > 0 && w.files() == 1);

    // A library that holds titles is not removed by itself.
    assert!(w.catalog.delete_library(w.movies).is_err());
    assert_eq!(w.lifecycle.forget_library_titles(w.movies, w.admin).unwrap(), 4);
    w.catalog.delete_library(w.movies).unwrap();
    assert_eq!((w.requests(), w.files()), (0, 0));
    assert!(w.title("tmdb_movie", "603").is_none());
    assert!(path.is_file(), "the file stays on disk");
    // The other libraries are as they were.
    assert_eq!(w.catalog.libraries().unwrap().len(), 2);
}

#[tokio::test]
async fn an_anime_shoko_knows_only_by_its_anidb_id_comes_in_through_the_anime_list() {
    let w = world().await;
    let shoko = shoko(Seen::default()).await;
    let s = w.connections.save(None, "shoko", "", &shoko, "app-key").unwrap();
    // Without the list the series with only an AniDB id is not taken, and the report says why.
    let report = w.sources.import_app(s.id, w.admin, ImportMode::Added).await.unwrap();
    assert!(
        report.skipped.iter().any(|(what, why)| what == "Unlinked" && why.contains("AniDB id alone (5)")),
        "{:?}",
        report.skipped
    );

    // The list ties AniDB anime 5 to the TVDB series of Breaking Bad: it joins that title.
    let list = ar_anidb::mapping::AnimeList::parse(
        r#"<anime anidbid="5" tvdbid="81189" defaulttvdbseason="2" episodeoffset="">"#,
    );
    let report = w.sources.clone().with_anime_list(list).import_app(s.id, w.admin, ImportMode::Added).await.unwrap();
    assert_eq!(report.skipped_count, 0, "{:?}", report.skipped);
    let anidb: Vec<String> = {
        let conn = w.db.read().unwrap();
        let mut stmt = conn.prepare("SELECT value FROM external_id WHERE source = 'anidb' ORDER BY value").unwrap();
        stmt.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
    };
    assert!(!anidb.is_empty());
}

#[tokio::test]
async fn a_library_is_made_for_each_app_when_there_is_none_of_its_kind() {
    let w = world().await;
    for library in w.catalog.libraries().unwrap() {
        w.catalog.delete_library(library.id).unwrap();
    }
    let (radarr, sonarr) = (radarr(Seen::default()).await, sonarr(Seen::default()).await);
    let r = w.connections.save(None, "radarr", "", &radarr, "app-key").unwrap();
    let s = w.connections.save(None, "sonarr", "", &sonarr, "app-key").unwrap();
    let report = w.sources.import_app(r.id, w.admin, ImportMode::Added).await.unwrap();
    assert_eq!((report.added, report.skipped_count), (4, 0), "{:?}", report.skipped);
    let report = w.sources.import_app(s.id, w.admin, ImportMode::Added).await.unwrap();
    assert_eq!((report.added, report.skipped_count), (1, 0), "{:?}", report.skipped);
    let made: Vec<(String, String, String)> =
        w.catalog.libraries().unwrap().into_iter().map(|l| (l.name, l.kind, l.retention)).collect();
    assert_eq!(
        made,
        [("Movies".into(), "movie".into(), "keep".into()), ("Series".into(), "series".into(), "keep".into())]
    );
    // Again: no second library of a kind.
    w.sources.import_app(r.id, w.admin, ImportMode::Added).await.unwrap();
    assert_eq!(w.catalog.libraries().unwrap().len(), 2);
}

#[tokio::test]
async fn a_series_that_anidb_alone_knows_is_in_the_catalogue_and_can_be_requested() {
    let w = world().await;
    let day = 86_400;
    let series = ar_catalog::AnidbSeries {
        aid: 5,
        year: Some(2020),
        romaji: "Tsuki no Uta".into(),
        english: "Song of the Moon".into(),
        aired_at: 1_600_000_000,
        ended_at: 1_600_000_000 + 14 * day,
        picture: "12345.jpg".into(),
        names: vec!["Tsuki no Uta".into(), "Song of the Moon".into(), "TsukiUta".into()],
        episodes: (1..=3)
            .map(|n| ar_catalog::AnidbEpisode {
                number: n,
                name: format!("Episode {n}"),
                minutes: 24,
                aired_at: 1_600_000_000 + (n - 1) * 7 * day,
            })
            .collect(),
    };
    let (id, is_new) = w.catalog.upsert_anidb_series(&series, w.anime).unwrap();
    assert!(is_new);
    let title = w.catalog.title(id).unwrap();
    assert_eq!((title.name.as_str(), title.kind.as_str(), title.year), ("Song of the Moon", "series", Some(2020)));
    assert_eq!(title.status.as_deref(), Some("Ended"));
    assert_eq!(title.external_ids.get("anidb").map(String::as_str), Some("5"));
    assert!(!title.external_ids.contains_key("tmdb_tv"));
    assert_eq!(title.items.len(), 3);
    assert!(title.items.iter().all(|i| i.season_number == Some(1)));
    let absolute: i64 = w
        .db
        .read()
        .unwrap()
        .query_row("SELECT count(*) FROM item WHERE title_id = ?1 AND absolute_number = episode_number", [id], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(absolute, 3);
    assert_eq!(title.items[0].air_date.as_deref(), Some("2020-09-13"));
    assert_eq!(w.title("anidb", "5").map(|t| t.id), Some(id));

    // It is requested as any series is: its aired episodes become wanted.
    w.lifecycle.request_title(w.admin, true, id).unwrap();
    assert_eq!(w.state(&w.catalog.title(id).unwrap(), Some(1), Some(1)), ItemState::Wanted);

    // A second fetch with one more episode updates it and makes nothing twice.
    let mut more = series.clone();
    more.episodes.push(ar_catalog::AnidbEpisode { number: 4, name: "Episode 4".into(), minutes: 24, aired_at: 0 });
    let (again, is_new) = w.catalog.upsert_anidb_series(&more, w.anime).unwrap();
    assert_eq!((again, is_new), (id, false));
    assert_eq!(w.catalog.title(id).unwrap().items.len(), 4);
    // TMDB is not asked about it.
    assert_eq!(w.catalog.refresh_series(id).await.unwrap(), 0);
    assert!(w.catalog.anidb_series_due().unwrap().is_empty());
}

/// A fake AniDB that answers every packet with "out of service".
async fn closed_anidb() -> String {
    let socket = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let address = socket.local_addr().unwrap().to_string();
    tokio::spawn(async move {
        let mut buffer = vec![0u8; 4096];
        while let Ok((read, from)) = socket.recv_from(&mut buffer).await {
            let packet = String::from_utf8_lossy(&buffer[..read]).into_owned();
            let tag = packet.split("tag=").nth(1).unwrap_or_default().to_string();
            socket.send_to(format!("{tag} 601 ANIDB OUT OF SERVICE - TRY AGAIN LATER").as_bytes(), from).await.unwrap();
        }
    });
    address
}

#[tokio::test]
async fn adding_an_anime_from_anidb_names_the_real_reason_and_needs_no_hashing() {
    let w = world().await;
    let settings = Settings::load(w.db.clone()).unwrap();
    let anidb = ar_anidb::AniDb::with_server(settings.clone(), &closed_anidb().await);
    let sources = w.sources.clone().with_anime_list(ar_anidb::mapping::AnimeList::parse("")).with_anidb(anidb);

    // No account: the refusal says so, and says why the TVDB way gave nothing.
    let why = sources.add_anime(9001, w.anime).await.unwrap_err();
    assert!(why.contains("ties AniDB anime 9001 to no TVDB series"), "{why}");
    assert!(why.contains("user name, password and client name"), "{why}");
    assert!(!why.contains("import again"), "{why}");

    // An account, hashing off and adding titles on: AniDB itself is asked.
    for (key, value) in [("anidb.username", "someone"), ("anidb.password", "secret"), ("anidb.client", "testclient")] {
        settings.set(key, json!(value)).unwrap();
    }
    settings.set("anidb.enabled", json!(false)).unwrap();
    let why = sources.add_anime(9001, w.anime).await.unwrap_err();
    assert!(why.contains("AniDB could not be asked about anime 9001"), "{why}");

    // Adding titles off: the refusal names that switch.
    settings.set("anidb.add_titles", json!(false)).unwrap();
    let why = sources.add_anime(9001, w.anime).await.unwrap_err();
    assert!(why.contains("Add and update titles from AniDB"), "{why}");
}

#[tokio::test]
async fn a_saved_app_is_tested_with_its_saved_key_only_at_its_saved_address() {
    let w = world().await;
    let (here, seen) = (sonarr(Seen::default()).await, Seen::default());
    let elsewhere = sonarr(seen.clone()).await;
    let id = w.connections.save(None, "sonarr", "", &here, "app-key").unwrap().id;
    assert!(w.connections.check_change(id, &here, " ").await.unwrap().contains("4.0.14"));

    let refused = w.connections.check_change(id, &elsewhere, "").await.unwrap_err().to_string();
    assert_eq!(refused, "Enter the API key again when changing the app's address.");
    assert!(seen.lock().unwrap().is_empty(), "the key went to another server");
    // A key that is typed is what is tested, there and here.
    assert!(w.connections.check_change(id, &elsewhere, "app-key").await.is_ok());
    assert!(w.connections.check_change(id, &here, "wrong").await.is_err());
    assert!(w.connections.check_change(id + 1, &here, "").await.is_err());
}
