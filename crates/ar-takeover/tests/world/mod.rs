//! A made-up household: stand-ins for TMDB, Sonarr, Radarr, Plex and Jellyfin that note every request they get, and a
//! media folder with files. Nothing here is a real title.
#![allow(dead_code)]

use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use ar_catalog::{Catalog, Tmdb};
use ar_db::rusqlite::{params, types::ValueRef};
use ar_db::{Db, Settings, now};
use ar_import::Importer;
use ar_jobs::Jobs;
use ar_lifecycle::Lifecycle;
use ar_mediaservers::{MediaServers, ServerIdentity};
use ar_takeover::{Choice, Filter, Part, Plan, Run, Runs, ShownLine, Takeover};
use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::{any, get};
use axum::{Json, Router};
use serde_json::{Value, json};

pub const MIB: u64 = 1024 * 1024;
/// 1 June 2019, when the files were written; 1 March 2018, when the apps added them.
pub const WRITTEN: i64 = 1_559_347_200;
pub const ADDED: i64 = 1_519_862_400;
/// 1 January 2020, when things were watched.
pub const SEEN: i64 = 1_577_836_800;

#[derive(Default)]
pub struct Apps {
    pub radarr: Vec<Value>,
    pub sonarr: Vec<Value>,
    pub episodes: HashMap<i64, Vec<Value>>,
    pub episode_files: HashMap<i64, Vec<Value>>,
    /// Token, section and type to the items Plex answers with.
    pub plex: HashMap<(String, String, String), Vec<Value>>,
    /// User and type to the items Jellyfin answers with.
    pub jellyfin: HashMap<(String, String), Vec<Value>>,
    /// What Plex and Jellyfin say is watched there now, each file under its path there.
    pub watched: HashMap<&'static str, Vec<String>>,
    /// The rules of an app, by `radarr` or `sonarr` and the last part of their address. What is not in it is empty.
    pub rules: HashMap<(&'static str, &'static str), Value>,
    /// Apps that do not answer now: `radarr`, `sonarr`, `plex`.
    pub down: HashSet<&'static str>,
}

#[derive(Clone, Default)]
pub struct Fake {
    pub apps: Arc<Mutex<Apps>>,
    /// The method and path of every request to an app of the household.
    pub seen: Arc<Mutex<Vec<String>>>,
}

type Q = Query<HashMap<String, String>>;

async fn start(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

async fn note(State(fake): State<Fake>, request: Request, next: Next) -> Response {
    fake.seen.lock().unwrap().push(format!("{} {}", request.method(), request.uri().path()));
    next.run(request).await
}

// ----- TMDB ---------------------------------------------------------------------------------

const MOVIES: &[(i64, &str, &str)] = &[
    (101, "Invented Film", "1999-03-01"),
    (102, "Made Up Film", "2005-03-01"),
    (103, "Waiting Film", "2020-03-01"),
    (104, "Named Film", "2010-03-01"),
    (105, "Invented Film Again", "2001-03-01"),
];

/// TMDB id, name, TVDB id, episodes of each season.
const SHOWS: &[(i64, &str, i64, &[i64])] = &[
    (201, "Invented Show", 9001, &[3, 3]),
    // One long season at TMDB, which releases and Sonarr count as two of three.
    (202, "Long Show", 9002, &[6]),
];

/// Films from this id on are there without a name of their own, for a house with many.
pub const MANY: std::ops::Range<i64> = 1000..2000;

fn movie_json(id: i64) -> Option<Value> {
    if MANY.contains(&id) {
        return Some(json!({"id": id, "title": format!("Film No {id}"), "original_title": format!("Film No {id}"),
                           "release_date": "2011-03-01", "runtime": 90, "status": "Released"}));
    }
    let (id, title, date) = MOVIES.iter().find(|m| m.0 == id)?;
    Some(json!({"id": id, "title": title, "original_title": title, "release_date": date, "runtime": 90,
                "status": "Released", "imdb_id": format!("tt{id}")}))
}

fn show_json(id: i64, q: &HashMap<String, String>) -> Option<Value> {
    let (id, name, tvdb, seasons) = SHOWS.iter().find(|s| s.0 == id)?;
    let mut body = json!({"id": id, "name": name, "original_name": name, "first_air_date": "2015-01-01", "status": "Ended",
        "seasons": seasons.iter().enumerate().map(|(at, n)| json!({"season_number": at + 1, "episode_count": n})).collect::<Vec<_>>(),
        "external_ids": {"tvdb_id": tvdb}});
    for part in q.get("append_to_response").map(String::as_str).unwrap_or("").split(',') {
        let Some(season) = part.strip_prefix("season/").and_then(|s| s.parse::<usize>().ok()) else { continue };
        let Some(count) = seasons.get(season - 1) else { continue };
        body[part] = json!({"episodes": (1..=*count).map(|e| json!({"season_number": season, "episode_number": e,
            "name": format!("Part {e}"), "air_date": format!("2015-0{season}-1{e}")})).collect::<Vec<_>>()});
    }
    Some(body)
}

async fn tmdb() -> String {
    let search = |list: Vec<Value>, q: HashMap<String, String>, key: &str| {
        let words = q.get("query").map(|w| w.to_lowercase()).unwrap_or_default();
        let fits = |v: &Value| v[key].as_str().is_some_and(|name| name.to_lowercase() == words);
        Json(json!({"page": 1, "results": list.into_iter().filter(fits).collect::<Vec<_>>()}))
    };
    let app =
        Router::new()
            .route(
                "/3/movie/{id}",
                get(|Path(id): Path<i64>| async move { movie_json(id).map(Json).ok_or(StatusCode::NOT_FOUND) }),
            )
            .route(
                "/3/tv/{id}",
                get(|Path(id): Path<i64>, Query(q): Q| async move {
                    show_json(id, &q).map(Json).ok_or(StatusCode::NOT_FOUND)
                }),
            )
            .route(
                "/3/tv/{id}/episode_groups",
                get(|Path(id): Path<i64>| async move {
                    Json(if id == 202 {
                        json!({"results": [{"id": "g1", "group_count": 2, "episode_count": 6}]})
                    } else {
                        json!({"results": []})
                    })
                }),
            )
            .route(
                "/3/tv/episode_group/{id}",
                get(|| async {
                    let group = |season: i64, from: i64| {
                        json!({"name": format!("Season {season}"), "episodes": (0..3).map(|at| json!({"order": at,
                        "season_number": 1, "episode_number": from + at})).collect::<Vec<_>>()})
                    };
                    Json(json!({"groups": [group(1, 1), group(2, 4)]}))
                }),
            )
            .route(
                "/3/find/{id}",
                get(|Path(id): Path<String>| async move {
                    let shows: Vec<Value> =
                        SHOWS.iter().filter(|s| s.2.to_string() == id).map(|s| json!({"id": s.0})).collect();
                    let movies: Vec<Value> =
                        MOVIES.iter().filter(|m| format!("tt{}", m.0) == id).map(|m| json!({"id": m.0})).collect();
                    Json(json!({"movie_results": movies, "tv_results": shows}))
                }),
            )
            .route(
                "/3/search/movie",
                get(move |Query(q): Q| async move {
                    search(MOVIES.iter().filter_map(|m| movie_json(m.0)).collect(), q, "title")
                }),
            )
            .route(
                "/3/search/tv",
                get(move |Query(q): Q| async move {
                    search(SHOWS.iter().filter_map(|s| show_json(s.0, &HashMap::new())).collect(), q, "name")
                }),
            );
    start(app).await
}

// ----- the apps -----------------------------------------------------------------------------

/// The addresses at which an app says its rules.
fn rules(app: &'static str) -> Router<Fake> {
    let mut router = Router::new();
    for what in ["qualityprofile", "customformat", "qualitydefinition", "config/naming", "rootfolder", "tag"] {
        router = router.route(
            &format!("/api/v3/{what}"),
            get(move |State(fake): State<Fake>| async move {
                let apps = fake.apps.lock().unwrap();
                if apps.down.contains(app) {
                    return Err(StatusCode::BAD_GATEWAY);
                }
                let none = if what == "config/naming" { json!({}) } else { json!([]) };
                Ok(Json(apps.rules.get(&(app, what)).cloned().unwrap_or(none)))
            }),
        );
    }
    router
}

async fn radarr(fake: Fake) -> String {
    let app = rules("radarr")
        .route(
            "/api/v3/movie",
            get(|State(fake): State<Fake>| async move {
                let apps = fake.apps.lock().unwrap();
                if apps.down.contains("radarr") {
                    return Err(StatusCode::BAD_GATEWAY);
                }
                Ok(Json(json!(apps.radarr)))
            }),
        )
        .fallback(any(|| async { StatusCode::NOT_FOUND }))
        .layer(middleware::from_fn_with_state(fake.clone(), note))
        .with_state(fake);
    start(app).await
}

async fn sonarr(fake: Fake) -> String {
    let of = |q: &HashMap<String, String>| q.get("seriesId").and_then(|id| id.parse::<i64>().ok()).unwrap_or(0);
    let app = rules("sonarr")
        .route(
            "/api/v3/series",
            get(|State(fake): State<Fake>| async move { Json(json!(fake.apps.lock().unwrap().sonarr)) }),
        )
        .route(
            "/api/v3/episode",
            get(move |State(fake): State<Fake>, Query(q): Q| async move {
                Json(json!(fake.apps.lock().unwrap().episodes.get(&of(&q)).cloned().unwrap_or_default()))
            }),
        )
        .route(
            "/api/v3/episodefile",
            get(move |State(fake): State<Fake>, Query(q): Q| async move {
                Json(json!(fake.apps.lock().unwrap().episode_files.get(&of(&q)).cloned().unwrap_or_default()))
            }),
        )
        .layer(middleware::from_fn_with_state(fake.clone(), note))
        .with_state(fake);
    start(app).await
}

fn token(headers: &HeaderMap) -> String {
    headers.get("x-plex-token").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string()
}

async fn plex(fake: Fake) -> String {
    let app = Router::new()
        .route("/", get(|| async { Json(json!({"MediaContainer": {"friendlyName": "Den", "version": "1"}})) }))
        .route(
            "/status/sessions",
            get(|State(fake): State<Fake>| async move {
                let files = fake.apps.lock().unwrap().watched.get("plex").cloned().unwrap_or_default();
                let list: Vec<Value> =
                    files.iter().map(|file| json!({"title": "x", "Media": [{"Part": [{"file": file}]}]})).collect();
                Json(json!({"MediaContainer": {"size": list.len(), "Metadata": list}}))
            }),
        )
        .route(
            "/library/sections",
            get(|| async {
                Json(json!({"MediaContainer": {"Directory": [
                    {"key": "1", "title": "Films", "type": "movie", "Location": [{"path": "/data/Films"}]},
                    {"key": "2", "title": "Shows", "type": "show", "Location": [{"path": "/data/Shows"}]}]}}))
            }),
        )
        .route(
            "/library/sections/{key}/all",
            get(|State(fake): State<Fake>, headers: HeaderMap, Path(key): Path<String>, Query(q): Q| async move {
                let kind = q.get("type").cloned().unwrap_or_default();
                let apps = fake.apps.lock().unwrap();
                if apps.down.contains("plex") {
                    return Err(StatusCode::BAD_GATEWAY);
                }
                let list = apps.plex.get(&(token(&headers), key, kind)).cloned().unwrap_or_default();
                Ok(Json(json!({"MediaContainer": {"Metadata": list}})))
            }),
        )
        .layer(middleware::from_fn_with_state(fake.clone(), note))
        .with_state(fake);
    start(app).await
}

async fn jellyfin(fake: Fake) -> String {
    let items = |fake: Fake, user: String, q: HashMap<String, String>| {
        let kind = q.get("IncludeItemTypes").cloned().unwrap_or_default();
        let list = fake.apps.lock().unwrap().jellyfin.get(&(user, kind)).cloned().unwrap_or_default();
        Json(json!({"Items": list, "TotalRecordCount": list.len()}))
    };
    let app = Router::new()
        .route("/System/Info", get(|| async { Json(json!({"ServerName": "Attic", "Version": "10"})) }))
        .route("/Users", get(|| async { Json(json!([])) }))
        .route(
            "/Sessions",
            get(|State(fake): State<Fake>| async move {
                let files = fake.apps.lock().unwrap().watched.get("jellyfin").cloned().unwrap_or_default();
                let mut list = vec![json!({"UserName": "kim"})];
                list.extend(files.iter().map(|file| json!({"UserName": "sam", "NowPlayingItem": {"Path": file}})));
                Json(json!(list))
            }),
        )
        .route(
            "/Library/VirtualFolders",
            get(|| async {
                Json(json!([{"ItemId": "f", "Name": "Films", "CollectionType": "movies", "Locations": ["/media/Films"]}]))
            }),
        )
        .route(
            "/Items",
            get(move |State(fake): State<Fake>, Query(q): Q| async move { items(fake, String::new(), q) }),
        )
        .route(
            "/Users/{user}/Items",
            get(move |State(fake): State<Fake>, Path(user): Path<String>, Query(q): Q| async move { items(fake, user, q) }),
        )
        .layer(middleware::from_fn_with_state(fake.clone(), note))
        .with_state(fake);
    start(app).await
}

/// A film as Radarr lists it, under `/movies` there.
pub fn radarr_movie(tmdb: i64, name: &str, file: Option<&str>) -> Value {
    let mut movie = json!({"id": tmdb, "title": name, "tmdbId": tmdb, "monitored": true, "hasFile": file.is_some(),
                           "rootFolderPath": "/movies"});
    if let Some(file) = file {
        movie["movieFile"] = json!({"id": tmdb, "path": format!("/movies/{file}"), "size": 60 * MIB, "dateAdded": "2018-03-01T00:00:00Z"});
    }
    movie
}

/// A film as Plex lists it, under `/data/Films` there.
pub fn plex_movie(tmdb: i64, name: &str, file: &str) -> Value {
    json!({"ratingKey": tmdb.to_string(), "title": name, "addedAt": ADDED + 1000, "duration": 5_400_000,
           "Guid": [{"id": format!("tmdb://{tmdb}")}],
           "Media": [{"Part": [{"file": format!("/data/Films/{file}"), "size": 60 * MIB}]}]})
}

pub fn plex_show(tvdb: i64, name: &str) -> Value {
    json!({"ratingKey": format!("s{tvdb}"), "title": name, "Guid": [{"id": format!("tvdb://{tvdb}")}]})
}

pub fn plex_episode(tvdb: i64, season: i64, number: i64, file: &str) -> Value {
    json!({"ratingKey": format!("e{tvdb}{season}{number}"), "grandparentRatingKey": format!("s{tvdb}"),
           "parentIndex": season, "index": number, "addedAt": ADDED + 1000, "duration": 1_200_000,
           "Media": [{"Part": [{"file": format!("/data/Shows/{file}"), "size": 20 * MIB}]}]})
}

/// The same item after somebody watched it, and perhaps began it again.
pub fn viewed(mut item: Value, times: i64, at: i64, resume: Option<i64>) -> Value {
    if times > 0 {
        item["viewCount"] = json!(times);
    }
    item["lastViewedAt"] = json!(at);
    if let Some(seconds) = resume {
        item["viewOffset"] = json!(seconds * 1000);
    }
    item
}

// ----- the household ------------------------------------------------------------------------

pub struct World {
    pub fake: Fake,
    pub db: Db,
    pub settings: Settings,
    pub catalog: Catalog,
    pub lifecycle: Lifecycle,
    pub importer: Importer,
    pub servers: MediaServers,
    pub runs: Runs,
    pub takeover: Takeover,
    pub root: PathBuf,
    /// The admin, who owns the Plex server, and another person.
    pub sam: i64,
    pub kim: i64,
    pub radarr: i64,
    pub sonarr: i64,
    pub plex: i64,
    pub jellyfin: i64,
}

pub const FILM: &str = "Invented Film (1999)/Invented.Film.1999.1080p.BluRay.x264-GRP.mkv";
pub const FILM2: &str = "Made Up Film (2005)/made.up.film.mkv";
pub const E1: &str = "Invented Show/Season 01/Invented.Show.S01E01.720p.WEB.x264-GRP.mkv";
pub const E2: &str = "Invented Show/Season 01/Invented.Show.S01E02.720p.WEB.x264-GRP.mkv";

/// Two films and two episodes on the disk. Radarr knows the films and waits for a third, Sonarr knows the episodes, and
/// Plex plays all of it. AlphaReign has no library yet.
pub async fn world() -> World {
    let db = Db::open_temp().unwrap();
    let data_dir = db.path().parent().unwrap().to_path_buf();
    let root = data_dir.join("media");
    let settings = Settings::load(db.clone()).unwrap();
    settings.set("metadata.tmdb_api_key", json!("good-key")).unwrap();
    settings.set("jit.enabled", json!(true)).unwrap();
    let tmdb = tmdb().await;
    let tmdb = Tmdb::with_bases(settings.clone(), data_dir.join("cache"), &format!("{tmdb}/3"), &format!("{tmdb}/img"));
    let catalog =
        Catalog::new(db.clone(), settings.clone(), &data_dir).with_tmdb(tmdb).with_libraries_root(root.clone());
    let jobs = Jobs::new(db.clone(), 1);
    let lifecycle = Lifecycle::new(db.clone(), settings.clone(), jobs.clone(), catalog.clone());
    let importer = Importer::new(db.clone(), jobs, catalog.clone(), lifecycle.clone());
    let servers = MediaServers::new(db.clone(), lifecycle.clone());
    let (sam, kim) = {
        let conn = db.write();
        for (name, role) in [("sam", "admin"), ("kim", "user")] {
            conn.execute(
                "INSERT INTO user (username, password_hash, role, created_at) VALUES (?1, 'x', ?2, ?3)",
                params![name, role, now()],
            )
            .unwrap();
        }
        (conn.last_insert_rowid() - 1, conn.last_insert_rowid())
    };
    let fake = Fake::default();
    let connections = ar_sources::Connections::new(db.clone());
    let radarr = connections.save(None, "radarr", "Radarr", &radarr(fake.clone()).await, "key").unwrap().id;
    let sonarr = connections.save(None, "sonarr", "Sonarr", &sonarr(fake.clone()).await, "key").unwrap().id;
    let plex = servers.create("plex", "Den", &plex(fake.clone()).await, "owner-token").unwrap().id;
    let jellyfin = servers.create("jellyfin", "Attic", &jellyfin(fake.clone()).await, "jelly-token").unwrap().id;
    servers.link_account(plex, sam, Some(("owner", "Server owner"))).unwrap();
    {
        let mut apps = fake.apps.lock().unwrap();
        apps.radarr = vec![
            radarr_movie(101, "Invented Film", Some(FILM)),
            radarr_movie(102, "Made Up Film", Some(FILM2)),
            radarr_movie(103, "Waiting Film", None),
        ];
        apps.sonarr =
            vec![json!({"id": 1, "title": "Invented Show", "tvdbId": 9001, "tmdbId": 0, "seriesType": "standard",
            "monitored": true, "rootFolderPath": "/tv", "statistics": {"episodeFileCount": 2}, "seasons": []})];
        let (files, episodes) = sonarr_files(&[(1, 1, E1), (1, 2, E2)]);
        apps.episode_files.insert(1, files);
        apps.episodes.insert(1, episodes);
    }
    let w = World {
        takeover: Takeover::new(db.clone(), catalog.clone(), lifecycle.clone(), importer.clone(), servers.clone()),
        runs: Runs::new(db.clone()),
        fake,
        db,
        settings,
        catalog,
        lifecycle,
        importer,
        servers,
        root,
        sam,
        kim,
        radarr,
        sonarr,
        plex,
        jellyfin,
    };
    w.file(&format!("Films/{FILM}"), 60);
    w.file(&format!("Films/{FILM2}"), 60);
    w.file(&format!("Shows/{E1}"), 20);
    w.file(&format!("Shows/{E2}"), 20);
    w.plex_has("owner-token", |item| item);
    w
}

/// Files and episodes as Sonarr lists them, under `/tv` there.
pub fn sonarr_files(all: &[(i64, i64, &str)]) -> (Vec<Value>, Vec<Value>) {
    let files = all.iter().enumerate().map(|(at, (_, _, path))| {
        json!({"id": at + 1, "path": format!("/tv/{path}"), "size": 20 * MIB, "dateAdded": "2018-03-01T00:00:00Z"})
    });
    let episodes = all.iter().enumerate().map(
        |(at, (season, number, _))| json!({"id": at + 1, "seasonNumber": season, "episodeNumber": number, "episodeFileId": at + 1}),
    );
    (files.collect(), episodes.collect())
}

impl World {
    /// A file of that many MiB, written in 2019. It takes no room on the disk.
    pub fn file(&self, path: &str, mib: u64) {
        let path = self.root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let file = std::fs::File::create(path).unwrap();
        file.set_len(mib * MIB).unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_secs(WRITTEN as u64)).unwrap();
    }

    /// What Plex answers to a token: the films and episodes of the household, each as `with` makes it.
    pub fn plex_has(&self, token: &str, with: impl Fn(Value) -> Value) {
        let mut apps = self.fake.apps.lock().unwrap();
        let mut put = |key: &str, kind: &str, list: Vec<Value>| {
            apps.plex.insert((token.into(), key.into(), kind.into()), list);
        };
        put("1", "1", vec![with(plex_movie(101, "Invented Film", FILM)), with(plex_movie(102, "Made Up Film", FILM2))]);
        put("2", "2", vec![plex_show(9001, "Invented Show")]);
        put("2", "4", vec![with(plex_episode(9001, 1, 1, E1)), with(plex_episode(9001, 1, 2, E2))]);
    }

    /// The owner's view of Plex with one film as given.
    pub fn plex_film(&self, film: Value) {
        self.plex_has("owner-token", |item| if item["ratingKey"] == film["ratingKey"] { film.clone() } else { item });
    }

    pub fn everything(&self) -> Choice {
        Choice { apps: vec![self.radarr, self.sonarr], servers: vec![self.plex] }
    }

    pub async fn preview_of(&self, choice: &Choice) -> Run {
        let run = self.runs.preview(self.sam, choice).unwrap();
        self.takeover.work(run.id).await.unwrap()
    }

    pub async fn preview(&self) -> Run {
        let run = self.preview_of(&self.everything()).await;
        assert_eq!(run.state, "previewed", "{:?}", run.error);
        run
    }

    pub async fn carry_out(&self, run: &Run) -> Run {
        self.runs.start(run.id).unwrap();
        self.takeover.work(run.id).await.unwrap()
    }

    /// Preview and import, both without a hitch.
    pub async fn import(&self) -> Run {
        let run = self.carry_out(&self.preview().await).await;
        assert_eq!(run.state, "done", "{:?}", run.error);
        let failed = self.lines(&run, |f| f.failed = true);
        assert!(failed.is_empty(), "{failed:?}");
        run
    }

    pub fn lines(&self, run: &Run, with: impl Fn(&mut Filter)) -> Vec<ShownLine> {
        let mut filter = Filter { limit: 500, ..Default::default() };
        with(&mut filter);
        self.runs.lines(run.id, &filter).unwrap()
    }

    /// Why a line of that name is not taken.
    pub fn skipped(&self, run: &Run, part: Part, label: &str) -> String {
        let lines = self.lines(run, |f| {
            f.part = Some(part);
            f.plan = Some(Plan::Skip);
        });
        lines.iter().find(|l| l.label.contains(label)).and_then(|l| l.why.clone()).unwrap_or_else(|| {
            panic!("{label} is not among what is left out: {lines:?}");
        })
    }

    pub fn title(&self, name: &str) -> ar_catalog::TitleDetail {
        let id = self.find(name).unwrap_or_else(|| panic!("{name} is not here"));
        self.catalog.title(id).unwrap()
    }

    pub fn find(&self, name: &str) -> Option<i64> {
        self.catalog.titles(None).unwrap().into_iter().find(|t| t.name == name).map(|t| t.id)
    }

    /// The item of a film, or of an episode.
    pub fn item(&self, name: &str, episode: Option<(i64, i64)>) -> i64 {
        let title = self.title(name);
        title.items.iter().find(|i| i.season_number.zip(i.episode_number) == episode).unwrap().id
    }

    /// The files AlphaReign has, as paths in the media folder, each with the day it was added.
    pub fn files(&self) -> BTreeMap<String, i64> {
        let conn = self.db.read().unwrap();
        let mut stmt = conn
            .prepare("SELECT l.folder || '/' || f.path, f.added_at FROM media_file f JOIN library l ON l.id = f.library_id WHERE f.deleted_at IS NULL")
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().collect::<Result<_, _>>().unwrap()
    }

    /// Every file on the disk with its size and date.
    pub fn on_the_disk(&self) -> BTreeMap<String, (u64, Option<std::time::SystemTime>)> {
        fn walk(dir: &std::path::Path, out: &mut BTreeMap<String, (u64, Option<std::time::SystemTime>)>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let about = entry.metadata().unwrap();
                if about.is_dir() {
                    walk(&entry.path(), out);
                } else {
                    out.insert(entry.path().display().to_string(), (about.len(), about.modified().ok()));
                }
            }
        }
        let mut all = BTreeMap::new();
        walk(&self.root, &mut all);
        all
    }

    /// When a person saw an item, and whether that is history.
    pub fn mark(&self, user: i64, item: i64) -> Option<(i64, bool)> {
        self.db
            .read()
            .unwrap()
            .query_row(
                "SELECT played_at, history_at IS NOT NULL FROM watch_state WHERE user_id = ?1 AND item_id = ?2",
                [user, item],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok()
    }

    /// Where a person stopped, and when.
    pub fn resume(&self, user: i64, item: i64) -> Option<(f64, i64)> {
        self.db
            .read()
            .unwrap()
            .query_row(
                "SELECT position, updated_at FROM play_position WHERE user_id = ?1 AND item_id = ?2",
                [user, item],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok()
    }

    pub fn count(&self, sql: &str) -> i64 {
        self.db.read().unwrap().query_row(sql, [], |r| r.get(0)).unwrap()
    }

    /// Everything in the database but the import's own plan, the jobs and the sign of life of a server.
    pub fn everything_known(&self) -> BTreeMap<String, Vec<String>> {
        let conn = self.db.read().unwrap();
        let tables: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE 'takeover_%'")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        tables
            .into_iter()
            .map(|table| {
                let mut stmt = conn.prepare(&format!("SELECT * FROM \"{table}\"")).unwrap();
                let many = stmt.column_count();
                let rows = stmt
                    .query_map([], |r| {
                        Ok((0..many)
                            .map(|at| match r.get_ref(at).unwrap() {
                                ValueRef::Text(text) => String::from_utf8_lossy(text).into_owned(),
                                other => format!("{other:?}"),
                            })
                            .collect::<Vec<_>>()
                            .join("|"))
                    })
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap();
                (table, rows)
            })
            .collect()
    }

    /// Link Kim to Plex with an account of their own.
    pub fn kim_on_plex(&self) {
        let identity = ServerIdentity {
            media_server_id: self.plex,
            server_user_id: "77".into(),
            username: "kim".into(),
            token: Some("kim-token".into()),
            owner: false,
        };
        self.servers.link_identity(self.kim, &identity).unwrap();
    }
}
