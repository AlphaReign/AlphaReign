//! Watch sync and library scans against fake Plex and Jellyfin servers.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use ar_catalog::Catalog;
use ar_db::rusqlite::params;
use ar_db::{Db, Settings, now};
use ar_jobs::Jobs;
use ar_lifecycle::{ItemState, Lifecycle};
use ar_mediaservers::{Client, Kind, MediaServerError, MediaServers};
use std::collections::HashMap;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};

#[derive(Clone, Default)]
struct Fake {
    /// TMDB ids the user has played.
    played: Arc<Mutex<Vec<&'static str>>>,
    unplayed: Arc<Mutex<Vec<&'static str>>>,
    /// When Plex says the movies were watched.
    viewed_at: Arc<std::sync::atomic::AtomicI64>,
    scans: Arc<AtomicUsize>,
    /// How often the whole film library of Plex was listed, not only what was played.
    listed: Arc<AtomicUsize>,
    /// The list of the whole library cannot be read.
    no_list: Arc<std::sync::atomic::AtomicBool>,
}

fn authorised(headers: &HeaderMap, header: &str) -> Result<(), StatusCode> {
    let value = headers.get(header).and_then(|v| v.to_str().ok());
    let ok = match header {
        "authorization" => value.is_some_and(|v| v.starts_with("MediaBrowser ") && v.contains("Token=\"good-token\"")),
        _ => value == Some("good-token"),
    };
    if ok { Ok(()) } else { Err(StatusCode::UNAUTHORIZED) }
}

async fn start(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

async fn plex(fake: Fake) -> String {
    let app = Router::new()
        .route(
            "/",
            get(|h: HeaderMap| async move {
                authorised(&h, "x-plex-token")?;
                Ok::<_, StatusCode>(Json(json!({"MediaContainer": {"friendlyName": "Den", "version": "1.40"}})))
            }),
        )
        .route(
            "/library/sections",
            get(|h: HeaderMap| async move {
                authorised(&h, "x-plex-token")?;
                Ok::<_, StatusCode>(Json(json!({"MediaContainer": {"Directory": [
                {"key": "3", "title": "Films", "type": "movie"}, {"key": "4", "title": "TV", "type": "show"}]}})))
            }),
        )
        .route(
            "/library/sections/{key}/all",
            get(|State(fake): State<Fake>, h: HeaderMap, Path(key): Path<String>, Query(q): Query<HashMap<String, String>>| async move {
                authorised(&h, "x-plex-token")?;
                if key == "4" {
                    // The series library: shows when asked for type 2, played episodes for type 4.
                    return Ok(Json(match q.get("type").map(String::as_str) {
                        Some("2") => json!({"MediaContainer": {"Metadata": [
                            {"ratingKey": "77", "title": "Dark", "Guid": [{"id": "tvdb://334824"}]},
                            {"ratingKey": "78", "title": "Other", "Guid": [{"id": "tvdb://1"}]}]}}),
                        _ => json!({"MediaContainer": {"Metadata": [
                            {"grandparentRatingKey": "77", "parentIndex": 1, "index": 1, "viewCount": 2, "lastViewedAt": 1_700_000_000},
                            {"grandparentRatingKey": "77", "parentIndex": 1, "index": 3, "viewCount": 0},
                            {"grandparentRatingKey": "78", "parentIndex": 1, "index": 2, "viewCount": 1}]}}),
                    }));
                }
                assert_eq!(key, "3");
                if !q.contains_key("unwatched") {
                    fake.listed.fetch_add(1, Ordering::SeqCst);
                    if fake.no_list.load(Ordering::SeqCst) {
                        return Err(StatusCode::BAD_GATEWAY);
                    }
                }
                let played = fake.played.lock().unwrap().clone();
                let metadata: Vec<Value> = played
                    .iter()
                    .map(|id| {
                        json!({
                "title": "x", "viewCount": 1, "lastViewedAt": fake.viewed_at.load(Ordering::SeqCst),
                "Guid": [{"id": "imdb://tt0000000"}, {"id": format!("tmdb://{id}")}]})
                    })
                    .collect::<Vec<_>>();
                // Asked for everything, it also tells what is there and not played.
                let unplayed = fake.unplayed.lock().unwrap().clone();
                let more = unplayed.iter().filter(|_| !q.contains_key("unwatched"));
                let metadata: Vec<Value> = metadata
                    .into_iter()
                    .chain(more.map(|id| json!({"title": "x", "Guid": [{"id": format!("tmdb://{id}")}]})))
                    .collect();
                Ok::<_, StatusCode>(Json(json!({"MediaContainer": {"Metadata": metadata}})))
            }),
        )
        .route(
            "/library/sections/{key}/refresh",
            get(|State(fake): State<Fake>| async move {
                fake.scans.fetch_add(1, Ordering::SeqCst);
            }),
        )
        .with_state(fake);
    start(app).await
}

async fn jellyfin(fake: Fake) -> String {
    let app = Router::new()
        .route(
            "/System/Info",
            get(|h: HeaderMap| async move {
                authorised(&h, "authorization")?;
                Ok::<_, StatusCode>(Json(json!({"ServerName": "Attic", "Version": "10.10"})))
            }),
        )
        .route(
            "/Library/VirtualFolders",
            get(|| async { Json(json!([{"Name": "Movies", "ItemId": "lib-m", "CollectionType": "movies"}])) }),
        )
        .route(
            "/Users",
            get(|| async { Json(json!([{"Id": "u-ana", "Name": "ana"}, {"Id": "u-ben", "Name": "ben"}])) }),
        )
        .route(
            "/Users/{user}/Items",
            get(|State(fake): State<Fake>, Path(user): Path<String>| async move {
                // Only ana has played anything.
                let played = if user == "u-ana" { fake.played.lock().unwrap().clone() } else { vec![] };
                let items: Vec<Value> = played
                    .iter()
                    .map(|id| {
                        json!({
                "Name": "x", "ProviderIds": {"Tmdb": id},
                "UserData": {"Played": true, "LastPlayedDate": "2099-01-21T10:00:00.0000000Z"}})
                    })
                    .collect();
                Json(json!({"Items": items}))
            }),
        )
        .route(
            "/Library/Refresh",
            post(|State(fake): State<Fake>| async move {
                fake.scans.fetch_add(1, Ordering::SeqCst);
                StatusCode::NO_CONTENT
            }),
        )
        .with_state(fake);
    start(app).await
}

struct World {
    db: Db,
    lifecycle: Lifecycle,
    servers: MediaServers,
    library: i64,
    ana: i64,
    /// Item ids of the movies with TMDB ids 100 and 200.
    items: (i64, i64),
}

impl World {
    fn servers_db(&self) -> Db {
        self.db.clone()
    }
}

fn world() -> World {
    let db = Db::open_temp().unwrap();
    let data_dir = db.path().parent().unwrap().to_path_buf();
    let settings = Settings::load(db.clone()).unwrap();
    settings.set("jit.enabled", json!(true)).unwrap();
    let jobs = Jobs::new(db.clone(), 1);
    let catalog = Catalog::new(db.clone(), settings.clone(), &data_dir);
    let lifecycle = Lifecycle::new(db.clone(), settings, jobs, catalog.clone());
    let library = catalog.create_library("Now", "movie", "jit", 1).unwrap().id;
    let mut items = vec![];
    {
        let conn = db.write();
        conn.execute("INSERT INTO user (username, role, created_at) VALUES ('ana', 'user', 1)", []).unwrap();
        for (name, tmdb) in [("A", "100"), ("B", "200")] {
            conn.execute(
                "INSERT INTO title (kind, library_id, name, sort_name, added_at) VALUES ('movie', ?1, ?2, ?2, ?3)",
                params![library, name, now()],
            )
            .unwrap();
            let title = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO external_id (title_id, source, value) VALUES (?1, 'tmdb_movie', ?2)",
                params![title, tmdb],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO item (title_id, kind, state_changed_at) VALUES (?1, 'movie', ?2)",
                params![title, now()],
            )
            .unwrap();
            items.push(conn.last_insert_rowid());
        }
    }
    // Both movies were requested by ana and are on disk.
    for (title, item) in [(1, items[0]), (2, items[1])] {
        lifecycle.request_title(1, false, title).unwrap();
        lifecycle.transition(item, ItemState::Downloading, None).unwrap();
        lifecycle.transition(item, ItemState::OnDisk, None).unwrap();
    }
    World {
        servers: MediaServers::new(db.clone(), lifecycle.clone()),
        db,
        lifecycle,
        library,
        ana: 1,
        items: (items[0], items[1]),
    }
}

#[tokio::test]
async fn plex_played_marks_reach_the_lifecycle_and_scans_are_sent() {
    let fake = Fake::default();
    let url = plex(fake.clone()).await;
    let w = world();

    let info = w.servers.probe("plex", &url, "good-token").await.unwrap();
    assert_eq!((info.name.as_str(), info.libraries.len(), info.users[0].id.as_str()), ("Den", 2, "owner"));
    assert_eq!(info.libraries[0].kind, "movie");
    assert!(matches!(w.servers.probe("plex", &url, "bad").await, Err(MediaServerError::Refused(_))));

    let server = w.servers.create("plex", "Den", &url, "good-token").unwrap();
    // Nothing is linked yet, so a sync has nothing to ask.
    assert_eq!(w.servers.sync_watched().await.unwrap().servers, 0);
    w.servers.link_library(server.id, w.library, Some("3")).unwrap();
    w.servers.link_account(server.id, w.ana, Some(("owner", "Server owner"))).unwrap();

    assert_eq!(w.servers.sync_watched().await.unwrap().newly_watched, 0);
    fake.played.lock().unwrap().push("100");
    fake.viewed_at.store(now(), Ordering::SeqCst);
    let report = w.servers.sync_watched().await.unwrap();
    assert_eq!((report.servers, report.newly_watched, report.errors.len()), (1, 1, 0));
    assert_eq!(w.lifecycle.item_state(w.items.0).unwrap(), ItemState::Watched);
    assert_eq!(w.lifecycle.item_state(w.items.1).unwrap(), ItemState::OnDisk);
    // The same mark is not counted twice.
    assert_eq!(w.servers.sync_watched().await.unwrap().newly_watched, 0);

    // Marking it unplayed in Plex takes the item back out of the delete queue.
    fake.played.lock().unwrap().clear();
    fake.unplayed.lock().unwrap().push("100");
    assert_eq!(w.servers.sync_watched().await.unwrap().no_longer_watched, 1);
    assert_eq!(w.lifecycle.item_state(w.items.0).unwrap(), ItemState::OnDisk);

    assert_eq!(w.servers.library_changed(w.library).await.unwrap(), 1);
    assert_eq!(fake.scans.load(Ordering::SeqCst), 1);
    assert_eq!(w.servers.library_changed(999).await.unwrap(), 0);
}

#[tokio::test]
async fn a_mark_stays_when_the_server_no_longer_has_the_item() {
    let fake = Fake::default();
    let url = plex(fake.clone()).await;
    let w = world();
    let server = w.servers.create("plex", "Den", &url, "good-token").unwrap();
    w.servers.link_library(server.id, w.library, Some("3")).unwrap();
    w.servers.link_account(server.id, w.ana, Some(("owner", "Server owner"))).unwrap();
    fake.played.lock().unwrap().push("100");
    fake.viewed_at.store(now(), Ordering::SeqCst);
    assert_eq!(w.servers.sync_watched().await.unwrap().newly_watched, 1);

    // The film is gone from the server: that says nothing about who saw it.
    fake.played.lock().unwrap().clear();
    let report = w.servers.sync_watched().await.unwrap();
    assert_eq!((report.no_longer_watched, report.errors.len()), (0, 0));
    assert_eq!(w.lifecycle.item_state(w.items.0).unwrap(), ItemState::Watched);
}

#[tokio::test]
async fn the_whole_library_is_listed_only_when_another_mark_is_missing() {
    let fake = Fake::default();
    let url = plex(fake.clone()).await;
    let w = world();
    let server = w.servers.create("plex", "Den", &url, "good-token").unwrap();
    w.servers.link_library(server.id, w.library, Some("3")).unwrap();
    w.servers.link_account(server.id, w.ana, Some(("owner", "Server owner"))).unwrap();
    let played = |ids: &[&'static str]| *fake.played.lock().unwrap() = ids.to_vec();
    let look = async |times: usize| {
        for _ in 0..times {
            w.servers.sync_watched().await.unwrap();
        }
        fake.listed.load(Ordering::SeqCst)
    };
    fake.viewed_at.store(now(), Ordering::SeqCst);
    played(&["100", "200"]);
    assert_eq!(look(3).await, 0);

    // One film is gone from the server for good: asked about once, not every minute.
    played(&["200"]);
    assert_eq!(look(5).await, 1);

    // The other one is marked as not played: asked at once, and the mark goes.
    played(&[]);
    fake.unplayed.lock().unwrap().push("200");
    assert_eq!(w.servers.sync_watched().await.unwrap().no_longer_watched, 1);
    assert_eq!(look(5).await, 2);
    assert_eq!(w.lifecycle.item_state(w.items.0).unwrap(), ItemState::Watched);

    // The first comes back, and is then marked as not played.
    played(&["100"]);
    assert_eq!(look(2).await, 2);
    played(&[]);
    fake.unplayed.lock().unwrap().push("100");
    assert_eq!(w.servers.sync_watched().await.unwrap().no_longer_watched, 1);
    assert_eq!(look(3).await, 3);

    // A list that cannot be read takes nothing back and is not tried every minute either.
    fake.viewed_at.store(now() + 5, Ordering::SeqCst);
    played(&["100"]);
    w.servers.sync_watched().await.unwrap();
    played(&[]);
    fake.no_list.store(true, Ordering::SeqCst);
    assert_eq!(w.servers.sync_watched().await.unwrap().errors.len(), 1);
    assert_eq!(look(3).await, 4);
}

#[tokio::test]
async fn the_look_every_minute_reads_old_marks_as_history() {
    let fake = Fake::default();
    let url = plex(fake.clone()).await;
    let w = world();
    let server = w.servers.create("plex", "Den", &url, "good-token").unwrap();
    w.servers.link_library(server.id, w.library, Some("3")).unwrap();
    w.servers.link_account(server.id, w.ana, Some(("owner", "Server owner"))).unwrap();
    fake.played.lock().unwrap().push("100");
    fake.viewed_at.store(now() - 1000, Ordering::SeqCst);
    let db = w.servers_db();
    db.write().execute("INSERT INTO hands_off_item (item_id, at) VALUES (?1, ?2)", [w.items.0, now() - 10]).unwrap();
    let history = || -> Option<bool> {
        let sql = "SELECT max(history_at IS NOT NULL) FROM watch_state WHERE item_id = ?1";
        db.read().unwrap().query_row(sql, [w.items.0], |r| r.get(0)).unwrap()
    };

    // It waits while an import runs.
    db.write()
        .execute("INSERT INTO takeover_run (state, sources, created_at) VALUES ('importing', '{}', 1)", [])
        .unwrap();
    w.servers.sync_watched().await.unwrap();
    assert_eq!(history(), None);

    // Linked later than the import: what was seen before it is history.
    db.write().execute("UPDATE takeover_run SET state = 'done'", []).unwrap();
    w.servers.sync_watched().await.unwrap();
    assert_eq!(history(), Some(true));

    // Seen since: a mark like every other, and still no delete delay while it is left alone.
    fake.viewed_at.store(now(), Ordering::SeqCst);
    w.servers.sync_watched().await.unwrap();
    assert_eq!(history(), Some(false));
    assert_eq!(w.lifecycle.item_state(w.items.0).unwrap(), ItemState::OnDisk);
}

#[tokio::test]
async fn jellyfin_users_are_kept_apart() {
    let fake = Fake::default();
    let url = jellyfin(fake.clone()).await;
    let w = world();
    let info = w.servers.probe("jellyfin", &url, "good-token").await.unwrap();
    assert_eq!((info.name.as_str(), info.users.len(), info.libraries[0].key.as_str()), ("Attic", 2, "lib-m"));

    let server = w.servers.create("jellyfin", "Attic", &url, "good-token").unwrap();
    w.servers.link_library(server.id, w.library, Some("lib-m")).unwrap();
    // AlphaReign's ana is linked to Jellyfin's ben, who has played nothing.
    w.servers.link_account(server.id, w.ana, Some(("u-ben", "ben"))).unwrap();
    fake.played.lock().unwrap().push("200");
    assert_eq!(w.servers.sync_watched().await.unwrap().newly_watched, 0);
    assert_eq!(w.lifecycle.item_state(w.items.1).unwrap(), ItemState::OnDisk);

    // Linked to the right account, the mark arrives.
    w.servers.link_account(server.id, w.ana, Some(("u-ana", "ana"))).unwrap();
    assert_eq!(w.servers.sync_watched().await.unwrap().newly_watched, 1);
    assert_eq!(w.lifecycle.item_state(w.items.1).unwrap(), ItemState::Watched);

    assert_eq!(w.servers.library_changed(w.library).await.unwrap(), 1);
    assert_eq!(fake.scans.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_server_that_is_down_is_reported_and_does_not_stop_the_others() {
    let fake = Fake::default();
    let good = plex(fake.clone()).await;
    let w = world();
    let down = w.servers.create("jellyfin", "Down", "http://127.0.0.1:9", "t").unwrap();
    w.servers.link_library(down.id, w.library, Some("x")).unwrap();
    w.servers.link_account(down.id, w.ana, Some(("u", "u"))).unwrap();
    let up = w.servers.create("plex", "Up", &good, "good-token").unwrap();
    w.servers.link_library(up.id, w.library, Some("3")).unwrap();
    // One account on a server belongs to one AlphaReign user, but the same user can be on several servers.
    w.servers.link_account(up.id, w.ana, Some(("owner", "Server owner"))).unwrap();
    fake.played.lock().unwrap().push("100");

    let report = w.servers.sync_watched().await.unwrap();
    assert_eq!((report.servers, report.newly_watched), (2, 1));
    assert!(report.errors[0].starts_with("Down:"), "{:?}", report.errors);
    assert!(w.servers.get(down.id).unwrap().last_error.is_some());
    assert!(w.servers.get(up.id).unwrap().last_error.is_none());

    assert!(matches!(w.servers.create("plex", "up", &good, "t"), Err(MediaServerError::Invalid(_))));
    assert!(matches!(w.servers.create("emby", "E", &good, "t"), Err(MediaServerError::Invalid(_))));
    // A Jellyfin server may have the name of a Plex server.
    let twin = w.servers.create("jellyfin", "Up", &good, "t").unwrap();
    w.servers.delete(twin.id).unwrap();
    w.servers.delete(down.id).unwrap();
    assert_eq!(w.servers.list().unwrap().len(), 1);
}

#[tokio::test]
async fn watched_episodes_are_matched_by_series_id_season_and_number() {
    let fake = Fake::default();
    let url = plex(fake.clone()).await;
    let w = world();
    // A series library with "Dark": episodes 1 and 2 of season 1 are on disk.
    let db = w.servers_db();
    let (shows, e1, e2) = {
        let conn = db.write();
        conn.execute("INSERT INTO library (name, kind, folder, retention, quality_profile_id, created_at) VALUES ('Shows', 'series', 'Shows', 'jit', 1, 1)", []).unwrap();
        let library = conn.last_insert_rowid();
        conn.execute("INSERT INTO title (kind, library_id, name, sort_name, status, added_at) VALUES ('series', ?1, 'Dark', 'dark', 'Ended', 1)", [library]).unwrap();
        let title = conn.last_insert_rowid();
        conn.execute("INSERT INTO external_id (title_id, source, value) VALUES (?1, 'tvdb', '334824')", [title])
            .unwrap();
        let mut ids = vec![];
        for number in [1, 2] {
            conn.execute(
                "INSERT INTO item (title_id, kind, season_number, episode_number, air_date, state_changed_at) VALUES (?1, 'episode', 1, ?2, '2017-12-01', 1)",
                params![title, number],
            ).unwrap();
            ids.push(conn.last_insert_rowid());
        }
        (library, ids[0], ids[1])
    };
    w.lifecycle.request_title(w.ana, false, 3).unwrap();
    for item in [e1, e2] {
        w.lifecycle.transition(item, ItemState::Downloading, None).unwrap();
        w.lifecycle.transition(item, ItemState::OnDisk, None).unwrap();
    }

    let server = w.servers.create("plex", "Den", &url, "good-token").unwrap();
    w.servers.link_library(server.id, shows, Some("4")).unwrap();
    w.servers.link_account(server.id, w.ana, Some(("owner", "Server owner"))).unwrap();

    // Plex says S01E01 of Dark was played; an episode of another show and an unplayed one are ignored.
    let report = w.servers.sync_watched().await.unwrap();
    assert_eq!((report.newly_watched, report.errors.len()), (1, 0), "{report:?}");
    assert_eq!(w.lifecycle.item_state(e1).unwrap(), ItemState::Watched);
    assert_eq!(w.lifecycle.item_state(e2).unwrap(), ItemState::OnDisk);
}

#[tokio::test]
async fn historical_pre_import_plex_play_does_not_wipe_newly_imported_file() {
    let fake = Fake::default();
    fake.played.lock().unwrap().push("100");
    fake.viewed_at.store(1_700_000_000, Ordering::SeqCst);
    let url = plex(fake.clone()).await;
    let w = world();

    // Record a newly imported media_file on disk whose added_at is newer than Plex's 2023 lastViewedAt.
    w.servers_db()
        .write()
        .execute(
            "INSERT INTO media_file (item_id, library_id, path, size_bytes, added_at) VALUES (?1, ?2, 'A.mkv', 1024, ?3)",
            params![w.items.0, w.library, now()],
        )
        .unwrap();

    let server = w.servers.create("plex", "Den", &url, "good-token").unwrap();
    w.servers.link_library(server.id, w.library, Some("3")).unwrap();
    // Linking a non-owner Plex user without a personal token is refused.
    assert!(w.servers.link_account(server.id, w.ana, Some(("guest", "Guest"))).is_err());
    w.servers.link_account(server.id, w.ana, Some(("owner", "Server owner"))).unwrap();

    let report = w.servers.sync_watched().await.unwrap();
    // The viewing of 2023 is on record, but it was before the movie was asked for.
    assert_eq!(report.newly_watched, 1);
    assert_eq!(w.lifecycle.item_state(w.items.0).unwrap(), ItemState::OnDisk);
    assert_eq!(w.servers.sync_watched().await.unwrap().newly_watched, 0);

    // Watched now: this one counts.
    fake.viewed_at.store(now() + 1, Ordering::SeqCst);
    w.servers.sync_watched().await.unwrap();
    assert_eq!(w.lifecycle.item_state(w.items.0).unwrap(), ItemState::Watched);
}

/// Jellyfin has one item for a file that holds two episodes.
#[tokio::test]
async fn both_episodes_of_one_file_on_jellyfin_are_watched() {
    let app = Router::new().route(
        "/Users/{user}/Items",
        get(|Query(q): Query<HashMap<String, String>>| async move {
            let series = q.get("IncludeItemTypes").is_some_and(|kind| kind == "Series");
            Json(match series {
                true => json!({"Items": [{"Id": "s", "Name": "Made Up Show", "ProviderIds": {"Tvdb": "7"}}]}),
                false => json!({"Items": [{"Id": "e", "SeriesId": "s", "ParentIndexNumber": 1, "IndexNumber": 3,
                    "IndexNumberEnd": 4, "Path": "/tv/Made Up Show/S01E03E04.mkv",
                    "UserData": {"Played": true, "PlaybackPositionTicks": 3_000_000_000_i64,
                                 "LastPlayedDate": "2021-05-07T20:00:00Z"}}]}),
            })
        }),
    );
    let client = Client::new(Kind::Jellyfin, &start(app).await, "good-token");
    let played = client.played_episodes("tv", "ana").await.unwrap();
    assert_eq!(played.iter().map(|one| one.episode).collect::<Vec<_>>(), [Some((1, 3)), Some((1, 4))]);
    let items = client.items("tv", true, Some("ana")).await.unwrap();
    assert!(items.iter().all(|item| item.played && item.files[0].0.ends_with("S01E03E04.mkv")));
    let points: Vec<_> = items.iter().map(|item| (item.episode, item.resume)).collect();
    assert_eq!(points, [(Some((1, 3)), Some(300.0)), (Some((1, 4)), None)]);
}
