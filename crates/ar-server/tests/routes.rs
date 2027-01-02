//! The HTTP routes, called the way the page calls them: a real server on a free port, a made-up
//! TMDB, and a person signed in with a session cookie.

use std::net::SocketAddr;

use ar_catalog::Tmdb;
use ar_db::{Db, Settings};
use ar_jobs::Jobs;
use ar_server::AppState;
use axum::extract::Query;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};

type Params = Query<std::collections::HashMap<String, String>>;

/// Twenty made-up movies a page, ids counted from 1 on page 1, 21 on page 2, and so on.
fn movie_page(q: &Params) -> Json<Value> {
    let page: i64 = q.get("page").and_then(|p| p.parse().ok()).unwrap_or(1);
    let first = (page - 1) * 20 + 1;
    let results: Vec<Value> = (first..first + 20)
        .map(|id| json!({"id": id, "title": format!("Made Up Film {id}"), "release_date": "2020-01-01"}))
        .collect();
    Json(json!({"page": page, "total_pages": 3, "results": results}))
}

async fn serve(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>()).await.unwrap();
    });
    format!("http://{address}")
}

#[cfg(unix)]
#[path = "offline/mod.rs"]
mod offline;

#[path = "admin/mod.rs"]
mod admin;
#[path = "discover/mod.rs"]
mod discover;
#[path = "takeover/mod.rs"]
mod takeover;
mod tracks;

struct Server {
    db: Db,
    settings: Settings,
    streaming: ar_stream::Streaming,
    catalog: ar_catalog::Catalog,
    base: String,
    http: reqwest::Client,
}

impl Server {
    async fn start() -> Self {
        let list = || get(|q: Params| async move { movie_page(&q) });
        Self::start_with(Router::new().route("/3/trending/movie/week", list()).route("/3/search/movie", list())).await
    }

    /// With this in place of TMDB.
    async fn start_with(tmdb: Router) -> Self {
        let db = Db::open_temp().unwrap();
        let data_dir = db.path().parent().unwrap().to_path_buf();
        let settings = Settings::load(db.clone()).unwrap();
        settings.set("metadata.tmdb_api_key", json!("made-up-key")).unwrap();
        // Whatever the disk of the machine that tests has left.
        settings.set("storage.min_free_gb", json!(0)).unwrap();
        let tmdb_url = serve(tmdb).await;
        let jobs = Jobs::new(db.clone(), 1);
        let mut state =
            AppState::new(db.clone(), settings.clone(), jobs, data_dir.clone(), None, data_dir.join("media"));
        let tmdb = Tmdb::with_bases(
            settings.clone(),
            data_dir.join("cache"),
            &format!("{tmdb_url}/3"),
            &format!("{tmdb_url}/img"),
        );
        state.catalog = state.catalog.clone().with_tmdb(tmdb);
        let (catalog, streaming) = (state.catalog.clone(), state.streaming.clone());
        ar_server::forward_changes(&state);
        let base = serve(ar_server::router(state)).await;
        Self { db, settings, streaming, catalog, base, http: reqwest::Client::new() }
    }

    /// Make the first account, which is the admin, and return its session cookie.
    async fn admin(&self) -> String {
        let answer = self
            .http
            .post(format!("{}/api/v1/setup", self.base))
            .json(&json!({"username": "admin", "password": "a made-up password"}))
            .send()
            .await
            .unwrap();
        assert!(answer.status().is_success(), "{}", answer.status());
        cookie_of(&answer)
    }

    /// Another person, signed in.
    async fn person(&self, name: &str) -> String {
        ar_server::auth::create_user(&self.db, name, "another made-up password", "user").unwrap();
        let answer = self
            .http
            .post(format!("{}/api/v1/auth/login", self.base))
            .json(&json!({"username": name, "password": "another made-up password"}))
            .send()
            .await
            .unwrap();
        assert!(answer.status().is_success(), "{}", answer.status());
        cookie_of(&answer)
    }

    async fn get(&self, cookie: &str, path: &str) -> Value {
        let answer =
            self.http.get(format!("{}/api/v1{path}", self.base)).header("cookie", cookie).send().await.unwrap();
        assert!(answer.status().is_success(), "{path}: {}", answer.status());
        answer.json().await.unwrap()
    }

    async fn put(&self, cookie: &str, path: &str, body: Value) -> Value {
        let answer = self
            .http
            .put(format!("{}/api/v1{path}", self.base))
            .header("cookie", cookie)
            .json(&body)
            .send()
            .await
            .unwrap();
        assert!(answer.status().is_success(), "{path}: {}", answer.status());
        answer.json().await.unwrap()
    }

    /// Put made-up movies with these TMDB ids in the catalogue.
    fn own(&self, tmdb_ids: &[i64]) {
        let conn = self.db.write();
        for id in tmdb_ids {
            conn.execute(
                "INSERT INTO title (kind, name, sort_name, added_at) VALUES ('movie', ?1, ?1, 1)",
                [format!("Made Up Film {id}")],
            )
            .unwrap();
            let title = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO external_id (title_id, source, value) VALUES (?1, 'tmdb_movie', ?2)",
                ar_db::rusqlite::params![title, id.to_string()],
            )
            .unwrap();
        }
    }
}

fn cookie_of(answer: &reqwest::Response) -> String {
    answer
        .headers()
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .map(|v| v.split(';').next().unwrap().to_string())
        .find(|v| v.starts_with(ar_server::auth::SESSION_COOKIE))
        .expect("a session cookie")
}

fn owned_count(page: &Value) -> usize {
    page["results"].as_array().unwrap().iter().filter(|card| !card["titleId"].is_null()).count()
}

#[tokio::test]
async fn a_typed_search_shows_titles_already_in_the_library_and_the_lists_hide_them() {
    let server = Server::start().await;
    let admin = server.admin().await;
    server.own(&[2, 5, 7]);

    // A typed search shows every title, the owned ones with their title, whatever the switch says.
    for owned in ["", "&owned=hide", "&owned=show"] {
        let page = server.get(&admin, &format!("/search?kind=movie&q=made+up&page=1{owned}")).await;
        assert_eq!(page["results"].as_array().unwrap().len(), 20, "{owned}");
        assert_eq!(owned_count(&page), 3, "{owned}");
    }

    // A list to browse hides them by default and fills the page from the next one.
    let page = server.get(&admin, "/search?kind=movie&list=trending&page=1").await;
    assert_eq!(owned_count(&page), 0);
    assert_eq!(page["hidden"], 3);
    assert_eq!(page["results"].as_array().unwrap().len(), 37);
    assert_eq!(page["page"], 2);

    // A title added during this visit stays, so its card does not vanish when the list loads again.
    let page = server.get(&admin, "/search?kind=movie&list=trending&page=1&keep=5").await;
    assert_eq!((owned_count(&page), page["hidden"].as_i64()), (1, Some(2)));

    // With the switch on, they show.
    let page = server.get(&admin, "/search?kind=movie&list=trending&page=1&owned=show").await;
    assert_eq!((owned_count(&page), page["results"].as_array().unwrap().len()), (3, 20));
}

#[tokio::test]
async fn the_choice_to_show_owned_titles_is_kept_for_each_person() {
    let server = Server::start().await;
    let admin = server.admin().await;
    let other = server.person("someone").await;

    let saved = server.put(&admin, "/auth/preferences", json!({"discoverShowOwned": true})).await;
    assert_eq!(saved["preferences"]["discoverShowOwned"], true);
    assert_eq!(server.get(&admin, "/auth/preferences").await["preferences"]["discoverShowOwned"], true);
    // Another person keeps the default: nothing saved.
    assert!(server.get(&other, "/auth/preferences").await["preferences"]["discoverShowOwned"].is_null());

    // Saving another choice leaves this one as it was.
    server.put(&admin, "/auth/preferences", json!({"theme": "dark"})).await;
    let saved = server.get(&admin, "/auth/preferences").await;
    assert_eq!(
        (saved["preferences"]["discoverShowOwned"].clone(), saved["preferences"]["theme"].clone()),
        (json!(true), json!("dark"))
    );
}

#[tokio::test]
async fn what_is_skipped_is_chosen_by_each_person_for_each_part() {
    let server = Server::start().await;
    let admin = server.admin().await;
    let other = server.person("someone").await;

    server.put(&admin, "/auth/preferences", json!({"skip": {"intro": "always", "credits": "never"}})).await;
    // Only what is named changes.
    let saved = server.put(&admin, "/auth/preferences", json!({"skip": {"credits": "ask"}})).await;
    assert_eq!(saved["preferences"]["skip"], json!({"intro": "always", "credits": "ask"}));
    server.put(&admin, "/auth/preferences", json!({"theme": "dark"})).await;
    let saved = server.get(&admin, "/auth/preferences").await;
    assert_eq!(saved["preferences"]["skip"], json!({"intro": "always", "credits": "ask"}));
    assert!(server.get(&other, "/auth/preferences").await["preferences"]["skip"].is_null());

    // A part or a choice that is not known changes nothing at all.
    for wrong in [json!({"intro": "never", "advert": "always"}), json!({"recap": "always", "intro": "maybe"})] {
        let answer = server
            .http
            .put(format!("{}/api/v1/auth/preferences", server.base))
            .header("cookie", &admin)
            .json(&json!({"skip": wrong}))
            .send()
            .await
            .unwrap();
        assert_eq!(answer.status(), 400, "{wrong}");
    }
    let saved = server.get(&admin, "/auth/preferences").await;
    assert_eq!(saved["preferences"]["skip"], json!({"intro": "always", "credits": "ask"}));
}

#[tokio::test]
async fn sort_and_filters_are_remembered_for_each_library_and_person() {
    let server = Server::start().await;
    let (admin, other) = (server.admin().await, server.person("someone").await);
    let films = server.catalog.create_library("Films", "movie", "keep", 1).unwrap().id.to_string();
    let views = |saved: Value| saved["preferences"]["libraryViews"].clone();

    let one = json!({"sort": "added", "genre": "Comedy|Drama", "year": "1990-1999", "rating": "7", "watched": "no"});
    server.put(&admin, "/auth/preferences", json!({"libraryViews": {&films: &one}})).await;
    let saved = server.put(&admin, "/auth/preferences", json!({"libraryViews": {"all": {"sort": "year"}}})).await;
    assert_eq!(views(saved), json!({&films: &one, "all": {"sort": "year"}}), "the others stay");
    // The new view of a library takes the place of the old one as a whole; null forgets it.
    let saved = server.put(&admin, "/auth/preferences", json!({"libraryViews": {&films: {"order": "desc"}}})).await;
    assert_eq!(views(saved)[&films], json!({"order": "desc"}));
    server.put(&admin, "/auth/preferences", json!({"theme": "dark"})).await;
    let saved = server.put(&admin, "/auth/preferences", json!({"libraryViews": {&films: null}})).await;
    assert_eq!(views(saved), json!({"all": {"sort": "year"}}));
    assert_eq!(views(server.get(&other, "/auth/preferences").await), Value::Null);

    for (wrong, status) in [
        (json!({"all": {"sort": "size"}}), 400),
        (json!({"all": {"colour": "red"}}), 400),
        (json!({"all": {"rating": "12"}}), 400),
        (json!({"some": {"sort": "name"}}), 400),
        (json!({"999": {"sort": "name"}}), 404),
    ] {
        let answer = server.call(&admin, "PUT", "/auth/preferences", json!({"libraryViews": wrong})).await;
        assert_eq!(answer.0, status, "{wrong}");
    }
    for (path, status) in [("year=19x", 400), ("rating=-1", 400), ("year=1990-&rating=6.5&genre=A%7CB", 200)] {
        for list in ["", "/letters"] {
            let answer = server.call(&admin, "GET", &format!("/play/library{list}?{path}"), json!({})).await;
            assert_eq!(answer.0, status, "{list} {path}: {}", answer.1);
        }
    }
    assert_eq!(server.get(&admin, "/play/library/filters").await["decades"], json!([]));
}

#[tokio::test]
async fn an_add_from_anidb_goes_to_the_anime_library_asked_for_and_never_to_another_kind() {
    let server = Server::start().await;
    let admin = server.admin().await;
    let movies = server.catalog.create_library("Movies", "movie", "keep", 1).unwrap();
    let answer = server
        .http
        .post(format!("{}/api/v1/anidb/9001/add", server.base))
        .header("cookie", &admin)
        .json(&json!({"request": false, "libraryId": movies.id}))
        .send()
        .await
        .unwrap();
    assert_eq!(answer.status(), 400);
    let body: Value = answer.json().await.unwrap();
    assert!(body.to_string().contains("Movies is not an anime library"), "{body}");
}

#[tokio::test]
async fn a_title_can_have_its_own_quality_profile_and_go_back_to_its_librarys() {
    let server = Server::start().await;
    let admin = server.admin().await;
    let movies = server.catalog.create_library("Movies", "movie", "keep", 1).unwrap();
    server.own(&[7]);
    let title: i64 = server.db.read().unwrap().query_row("SELECT id FROM title LIMIT 1", [], |r| r.get(0)).unwrap();
    server.db.write().execute("UPDATE title SET library_id = ?1 WHERE id = ?2", [movies.id, title]).unwrap();
    let profile = |body: Value| body["title"]["qualityProfileId"].as_i64();

    // At first it follows the library.
    let shown = server.get(&admin, &format!("/titles/{title}")).await;
    assert_eq!(
        (shown["title"]["qualityProfileId"].as_i64(), shown["title"]["ownQualityProfileId"].as_i64()),
        (Some(1), None)
    );
    // Its own profile.
    let saved = server.put(&admin, &format!("/titles/{title}/quality-profile"), json!({"qualityProfileId": 2})).await;
    assert_eq!(profile(saved), Some(2));
    // A profile used by a title cannot be deleted.
    let answer = server
        .http
        .delete(format!("{}/api/v1/quality-profiles/2", server.base))
        .header("cookie", &admin)
        .send()
        .await
        .unwrap();
    assert_eq!(answer.status(), 400);
    // Back to the library's.
    let saved =
        server.put(&admin, &format!("/titles/{title}/quality-profile"), json!({"qualityProfileId": null})).await;
    assert_eq!(profile(saved), Some(1));
}

#[tokio::test]
async fn a_collection_is_requested_into_a_movie_library_and_never_another_kind() {
    let server = Server::start().await;
    let admin = server.admin().await;
    let shows = server.catalog.create_library("Shows", "series", "keep", 1).unwrap();
    let answer = server
        .http
        .post(format!("{}/api/v1/collections/10/request?libraryId={}", server.base, shows.id))
        .header("cookie", &admin)
        .send()
        .await
        .unwrap();
    assert_eq!(answer.status(), 400);
    let body: Value = answer.json().await.unwrap();
    assert!(body.to_string().contains("Shows is not a movie library"), "{body}");
}

#[tokio::test]
async fn a_file_that_cannot_be_read_shows_on_its_title_and_in_health() {
    let server = Server::start().await;
    let admin = server.admin().await;
    let movies = server.catalog.create_library("Movies", "movie", "keep", 1).unwrap();
    server.own(&[7]);
    let title: i64 = server.db.read().unwrap().query_row("SELECT id FROM title LIMIT 1", [], |r| r.get(0)).unwrap();
    {
        let conn = server.db.write();
        conn.execute("UPDATE title SET library_id = ?1 WHERE id = ?2", [movies.id, title]).unwrap();
        conn.execute(
            "INSERT INTO item (title_id, kind, state, state_changed_at) VALUES (?1, 'movie', 'on_disk', 1)",
            [title],
        )
        .unwrap();
        let item = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO media_file (item_id, library_id, path, size_bytes, added_at)
             VALUES (?1, ?2, 'Made Up Film 7/Made Up Film 7 Bluray-1080p.mkv', 7000, 1)",
            [item, movies.id],
        )
        .unwrap();
        let file = conn.last_insert_rowid();
        // The facts job read it, and ffprobe could not.
        conn.execute(
            "INSERT INTO media_facts (media_file_id, read_at, size_bytes, modified_at, facts, error)
             VALUES (?1, 1, 7000, 1, NULL, 'the file cannot be read: Invalid data found when processing input')",
            [file],
        )
        .unwrap();
    }
    let shown = server.get(&admin, &format!("/titles/{title}")).await;
    assert_eq!(
        shown["title"]["items"][0]["unplayable"],
        "the file cannot be read: Invalid data found when processing input"
    );
    let health = server.get(&admin, "/system/health").await;
    let problem = health["problems"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["message"].as_str().unwrap().contains("cannot be played"))
        .expect("health names the file");
    assert_eq!(problem["message"], "A file in the library cannot be played: Made Up Film 7.");
    assert_eq!(problem["link"], format!("/titles/{title}"));

    // Once read well, it is no longer marked.
    server.db.write().execute("UPDATE media_facts SET facts = '{}', error = NULL", []).unwrap();
    let shown = server.get(&admin, &format!("/titles/{title}")).await;
    assert!(shown["title"]["items"][0]["unplayable"].is_null());
}

#[tokio::test]
async fn a_file_copied_into_the_series_folder_is_listed_with_its_guess_and_imported() {
    let server = Server::start().await;
    let admin = server.admin().await;
    let shows = server.catalog.create_library("Shows", "series", "keep", 1).unwrap();
    let episode = {
        let conn = server.db.write();
        conn.execute(
            "INSERT INTO title (kind, library_id, name, sort_name, year, added_at) VALUES ('series', ?1, 'Made Up Show', 'made up show', 2019, 1)",
            [shows.id],
        )
        .unwrap();
        let title = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO item (title_id, kind, season_number, episode_number, state, state_changed_at) VALUES (?1, 'episode', 1, 1, 'wanted', 1)",
            [title],
        )
        .unwrap();
        conn.last_insert_rowid()
    };
    let title: i64 = server
        .db
        .read()
        .unwrap()
        .query_row("SELECT title_id FROM item WHERE id = ?1", [episode], |r| r.get(0))
        .unwrap();
    // A real clip when ffmpeg is here, else bytes that only look like one by name.
    let have_ffmpeg = std::process::Command::new("ffmpeg").arg("-version").output().is_ok_and(|o| o.status.success());
    let video: Vec<u8> = if have_ffmpeg {
        let dir = std::env::temp_dir().join(format!("ar-import-clip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let clip = dir.join("clip.mkv");
        let made = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=25:duration=4"])
            // Lossless, so the clip is over the 1 MB below which a video is not listed.
            .args(["-c:v", "libx264", "-preset", "ultrafast", "-qp", "0"])
            .arg(&clip)
            .status()
            .unwrap();
        assert!(made.success());
        let bytes = std::fs::read(&clip).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        bytes
    } else {
        vec![0; 2 * 1024 * 1024]
    };
    // Copied into the series' folder on disk, under a sub-folder of its own.
    let folder = server.catalog.library_path(&shows).join("Made Up Show (2019)/copied");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("Made.Up.Show.S01E01.1080p.WEB-DL.x264-GRP.mkv"), &video).unwrap();
    // There is no upload from the browser.
    let upload = server
        .http
        .put(format!("{}/api/v1/titles/{title}/upload?name=x.mkv", server.base))
        .header("cookie", &admin)
        .body(video.clone())
        .send()
        .await
        .unwrap();
    assert!(upload.status().is_client_error(), "{}", upload.status());

    let found = server.get(&admin, &format!("/titles/{title}/import-files")).await;
    let files = found["scan"]["files"].as_array().unwrap();
    assert_eq!(files.len(), 1, "{found}");
    assert_eq!(files[0]["name"], "copied/Made.Up.Show.S01E01.1080p.WEB-DL.x264-GRP.mkv");
    assert_eq!(files[0]["guess"], json!([episode]));
    assert!(found["scan"]["folder"].as_str().unwrap().ends_with("Made Up Show (2019)"));

    let answer = server
        .http
        .post(format!("{}/api/v1/titles/{title}/import-files", server.base))
        .header("cookie", &admin)
        .json(&json!({"files": [{"path": files[0]["path"], "itemIds": [episode]}]}))
        .send()
        .await
        .unwrap();
    assert!(answer.status().is_success());
    let outcomes: Value = answer.json().await.unwrap();
    let outcome = &outcomes["outcomes"][0];
    if have_ffmpeg {
        assert_eq!(outcome["imported"], true, "{outcome}");
        // The quality is read from the picture (640x360), the source from the name.
        assert_eq!(outcome["placedAs"], "Made Up Show (2019)/Season 01/Made Up Show (2019) - S01E01 WEB-480p.mkv");
    }
}

#[tokio::test]
async fn only_an_admin_may_list_or_import_a_titles_files() {
    let server = Server::start().await;
    let _admin = server.admin().await;
    let shows = server.catalog.create_library("Shows", "series", "keep", 1).unwrap();
    server
        .db
        .write()
        .execute(
            "INSERT INTO title (kind, library_id, name, sort_name, year, added_at) VALUES ('series', ?1, 'Made Up Show', 'made up show', 2019, 1)",
            [shows.id],
        )
        .unwrap();
    let person = server.person("ana").await;
    // Limited to this very library, a person who is not an admin is still refused.
    server.db.write().execute("UPDATE user SET all_libraries = 0 WHERE username = 'ana'", []).unwrap();
    server
        .db
        .write()
        .execute(
            "INSERT INTO user_library (user_id, library_id) SELECT id, ?1 FROM user WHERE username = 'ana'",
            [shows.id],
        )
        .unwrap();
    let listed = server
        .http
        .get(format!("{}/api/v1/titles/1/import-files", server.base))
        .header("cookie", &person)
        .send()
        .await
        .unwrap();
    assert_eq!(listed.status(), 403);
    let imported = server
        .http
        .post(format!("{}/api/v1/titles/1/import-files", server.base))
        .header("cookie", &person)
        .json(&json!({"files": []}))
        .send()
        .await
        .unwrap();
    assert_eq!(imported.status(), 403);
    let made = server
        .http
        .post(format!("{}/api/v1/titles/1/import-folders", server.base))
        .header("cookie", &person)
        .send()
        .await
        .unwrap();
    assert_eq!(made.status(), 403);
    assert_eq!(std::fs::read_dir(server.catalog.library_path(&shows)).unwrap().count(), 0);
}

#[tokio::test]
async fn an_admin_makes_the_folders_of_a_series_to_put_files_in() {
    let server = Server::start().await;
    let admin = server.admin().await;
    let shows = server.catalog.create_library("Shows", "series", "keep", 1).unwrap();
    {
        let conn = server.db.write();
        conn.execute(
            "INSERT INTO title (kind, library_id, name, sort_name, year, added_at) VALUES ('series', ?1, 'Made Up Show', 'made up show', 2019, 1)",
            [shows.id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO item (title_id, kind, season_number, episode_number, state, state_changed_at) VALUES (1, 'episode', 1, 1, 'wanted', 1)",
            [],
        )
        .unwrap();
    }
    let before = server.get(&admin, "/titles/1/import-files").await;
    let wanted = |exists: bool| {
        json!({
            "path": "Shows/Made Up Show (2019)",
            "folders": [
                {"path": "Shows/Made Up Show (2019)", "season": null, "exists": exists},
                {"path": "Shows/Made Up Show (2019)/Season 01", "season": 1, "exists": exists},
            ],
            "complete": exists,
        })
    };
    assert_eq!(before["scan"]["titleFolders"], wanted(false));
    let make = |title: i64| {
        server
            .http
            .post(format!("{}/api/v1/titles/{title}/import-folders", server.base))
            .header("cookie", &admin)
            .send()
    };
    for made in [2, 0] {
        let answer: Value = make(1).await.unwrap().json().await.unwrap();
        assert_eq!(answer, json!({"made": made, "titleFolders": wanted(true)}));
    }
    let after = server.get(&admin, "/titles/1/import-files").await;
    assert_eq!(after["scan"]["titleFolders"], wanted(true));
    assert_eq!(make(99).await.unwrap().status(), 404);

    // Without the library's folder: a sentence, and nothing is made.
    let root = server.catalog.library_path(&shows);
    std::fs::remove_dir_all(&root).unwrap();
    let answer = make(1).await.unwrap();
    assert_eq!(answer.status(), 400);
    assert!(answer.text().await.unwrap().contains("Its disk may not be connected."));
    assert!(!root.exists());
}

#[tokio::test]
async fn renaming_to_the_current_naming_shows_its_plan_first_and_is_for_admins() {
    let server = Server::start().await;
    let admin = server.admin().await;
    let films = server.catalog.create_library("Films", "movie", "keep", 1).unwrap();
    let old = "Mission- Impossible (1996)/Mission- Impossible (1996) Bluray-1080p.mkv";
    {
        let conn = server.db.write();
        conn.execute(
            "INSERT INTO title (kind, library_id, name, sort_name, year, added_at) VALUES ('movie', ?1, 'Mission: Impossible', 'mission impossible', 1996, 1)",
            [films.id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO item (title_id, kind, state, state_changed_at) VALUES (1, 'movie', 'on_disk', 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO media_file (item_id, library_id, path, size_bytes, quality, added_at) VALUES (1, ?1, ?2, 1, 'Bluray-1080p', 1)",
            ar_db::rusqlite::params![films.id, old],
        )
        .unwrap();
    }
    let root = server.catalog.library_path(&films);
    std::fs::create_dir_all(root.join("Mission- Impossible (1996)")).unwrap();
    std::fs::write(root.join(old), b"film").unwrap();

    let preview = server.get(&admin, &format!("/libraries/{}/rename", films.id)).await;
    assert_eq!(preview["plans"][0]["steps"][0]["to"], "Mission - Impossible (1996)");
    assert!(root.join(old).is_file(), "a preview moves nothing");
    let person = server.person("ana").await;
    let refused = server
        .http
        .post(format!("{}/api/v1/titles/1/rename", server.base))
        .header("cookie", &person)
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status(), 403);
    let done: Value = server
        .http
        .post(format!("{}/api/v1/titles/1/rename", server.base))
        .header("cookie", &admin)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(done["report"]["done"].as_array().unwrap().len(), 2, "{done}");
    assert!(root.join("Mission - Impossible (1996)/Mission - Impossible (1996) Bluray-1080p.mkv").is_file());
}

#[tokio::test]
async fn csrf_secure_cookies_ssrf_secret_reuse_and_library_visibility_are_enforced() {
    let server = Server::start().await;
    let admin = server.admin().await;
    let films = server.catalog.create_library("Films", "movie", "keep", 1).unwrap();
    let kids = server.catalog.create_library("Kids", "movie", "keep", 1).unwrap();

    // 1. A change from a page of another app on this machine is refused; from our own it passes.
    let cross_origin = server
        .http
        .put(format!("{}/api/v1/auth/preferences", server.base))
        .header("cookie", &admin)
        .header("origin", "http://127.0.0.1:9")
        .json(&json!({"theme": "dark"}))
        .send()
        .await
        .unwrap();
    assert_eq!(cross_origin.status(), 403);
    let same_origin = server
        .http
        .put(format!("{}/api/v1/auth/preferences", server.base))
        .header("cookie", &admin)
        .header("origin", &server.base)
        .json(&json!({"theme": "dark"}))
        .send()
        .await
        .unwrap();
    assert!(same_origin.status().is_success());

    // 2. Behind HTTPS (X-Forwarded-Proto: https), session cookies carry Secure.
    ar_server::auth::create_user(&server.db, "ana", "another made-up password", "user").unwrap();
    let https_login = server
        .http
        .post(format!("{}/api/v1/auth/login", server.base))
        .header("x-forwarded-proto", "https")
        .json(&json!({"username": "ana", "password": "another made-up password"}))
        .send()
        .await
        .unwrap();
    assert!(https_login.status().is_success());
    let set_cookie = https_login
        .headers()
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|v| v.starts_with(ar_server::auth::SESSION_COOKIE))
        .unwrap()
        .to_string();
    assert!(set_cookie.contains("Secure"), "expected Secure flag on HTTPS login: {set_cookie}");
    let ana_cookie = cookie_of(&https_login);

    // 3. Non-admin personal webhook blocks loopback, link-local metadata, and IPv4-mapped IPv6 SSRF.
    for bad_url in [
        "http://127.0.0.1:9999/hook",
        "http://169.254.169.254/latest/meta-data",
        "http://[::ffff:127.0.0.1]:9999/hook",
        "http://localhost:8484/api/v1/system/status",
    ] {
        let resp = server
            .http
            .put(format!("{}/api/v1/account/notify", server.base))
            .header("cookie", &ana_cookie)
            .json(&json!({"kind": "webhook", "url": bad_url}))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 400, "SSRF URL must be rejected: {bad_url}");
    }

    // 4. Saved indexer API key is not sent to a different origin during /indexers/test.
    let indexer_id = {
        let conn = server.db.write();
        conn.execute(
            "INSERT INTO indexer (name, kind, url, api_key, enabled, created_at)
             VALUES ('Example', 'newznab', 'https://indexer.example/api', 'top-secret-key', 1, 1)",
            [],
        )
        .unwrap();
        conn.last_insert_rowid()
    };
    let exfil = server
        .http
        .post(format!("{}/api/v1/indexers/test", server.base))
        .header("cookie", &admin)
        .json(&json!({
            "kind": "newznab",
            "name": "Example",
            "url": "http://127.0.0.1:9/api",
            "apiKey": "",
            "indexerId": indexer_id,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(exfil.status(), 400);

    // 5. Library-restricted user does not see notices/requests/titles from hidden libraries, and
    // narrowing a user's libraries cancels open requests on libraries they lost access to.
    let ana_id: i64 =
        server.db.read().unwrap().query_row("SELECT id FROM user WHERE username = 'ana'", [], |r| r.get(0)).unwrap();
    let (restricted_title, allowed_title) = {
        let conn = server.db.write();
        conn.execute(
            "INSERT INTO title (kind, library_id, name, sort_name, added_at) VALUES ('movie', ?1, 'Grown Up Film', 'grown up film', 1)",
            [films.id],
        )
        .unwrap();
        let t1 = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO item (title_id, kind, state, state_changed_at) VALUES (?1, 'movie', 'wanted', 1)",
            [t1],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO title (kind, library_id, name, sort_name, added_at) VALUES ('movie', ?1, 'Kids Film', 'kids film', 1)",
            [kids.id],
        )
        .unwrap();
        let t2 = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO item (title_id, kind, state, state_changed_at) VALUES (?1, 'movie', 'wanted', 1)",
            [t2],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO request (user_id, title_id, state, created_at) VALUES (?1, ?2, 'active', 1)",
            [ana_id, t1],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO notice (user_id, at, kind, title_id, message) VALUES (?1, 1, 'imported', ?2, 'Grown Up Film arrived')",
            [ana_id, t1],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO notice (user_id, at, kind, title_id, message) VALUES (?1, 2, 'imported', ?2, 'Kids Film arrived')",
            [ana_id, t2],
        )
        .unwrap();
        (t1, t2)
    };
    server
        .put(
            &admin,
            &format!("/users/{ana_id}"),
            json!({"allLibraries": false, "libraries": [kids.id], "titleLimit": 4}),
        )
        .await;
    let notices = server.get(&ana_cookie, "/notices").await;
    assert_eq!(notices["notices"].as_array().unwrap().len(), 1);
    assert_eq!(notices["notices"][0]["titleId"], allowed_title);
    assert_eq!(notices["unread"], 1);

    let reqs = server.get(&ana_cookie, "/requests").await;
    assert!(reqs["requests"].as_array().unwrap().is_empty(), "revoked-library request was cancelled: {reqs}");
    assert_eq!(reqs["activeTitleLimit"], 4, "personal title_limit is returned: {reqs}");

    let cancel_hidden = server
        .http
        .delete(format!("{}/api/v1/titles/{restricted_title}/requests", server.base))
        .header("cookie", &ana_cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(cancel_hidden.status(), 404);
}

/// A page on another site cannot make the first account: a form cannot send JSON, a script that
/// sends JSON is asked for first (and nothing here says yes), and another app on this machine is
/// refused by its address.
#[tokio::test]
async fn the_first_account_is_made_only_from_our_own_page() {
    let server = Server::start().await;
    let url = format!("{}/api/v1/setup", server.base);
    let body = json!({"username": "admin", "password": "a made-up password"}).to_string();
    for kind in ["text/plain", "application/x-www-form-urlencoded"] {
        let form = server.http.post(&url).header("content-type", kind).body(body.clone()).send().await.unwrap();
        assert_eq!(form.status(), 415, "{kind}");
    }
    let asked = server
        .http
        .request(reqwest::Method::OPTIONS, &url)
        .header("origin", "http://elsewhere.example")
        .header("access-control-request-method", "POST")
        .header("access-control-request-headers", "content-type")
        .send()
        .await
        .unwrap();
    assert!(!asked.headers().contains_key("access-control-allow-origin"));
    for (name, value) in
        [("sec-fetch-site", "cross-site"), ("sec-fetch-site", "same-site"), ("origin", "http://127.0.0.1:9")]
    {
        let other = server
            .http
            .post(&url)
            .header("content-type", "application/json")
            .header(name, value)
            .body(body.clone())
            .send()
            .await
            .unwrap();
        assert_eq!(other.status(), 403, "{name}: {value}");
    }
    assert_eq!(server.get("", "/setup").await["needsSetup"], true);
    server.admin().await;
}

/// The server has an id that stays, and proves to a device that it is the one it signed in to.
#[tokio::test]
async fn the_server_proves_itself_to_a_device() {
    let server = Server::start().await;
    server.admin().await;
    let sign_in = json!({"username": "admin", "password": "a made-up password", "name": "Test phone"});
    let answer: Value = server
        .http
        .post(format!("{}/api/v1/auth/devices", server.base))
        .json(&sign_in)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let (id, key) = (answer["deviceId"].as_i64().unwrap(), answer["serverKey"].as_str().unwrap().to_string());
    let setup = server.get("", "/setup").await;
    assert_eq!(setup["serverId"], answer["serverId"]);
    assert!(setup["proof"].is_null());
    let challenge = "0123456789abcdef0123";
    let ask = |id: i64| format!("/setup?deviceId={id}&challenge={challenge}");
    let proof = server.get("", &ask(id)).await["proof"].as_str().unwrap().to_string();
    assert_eq!(proof.len(), 64);
    assert_ne!(proof, key);
    assert_eq!(server.get("", &ask(id)).await["proof"], proof.as_str());
    assert_ne!(server.get("", &ask(id + 1)).await["proof"], proof.as_str());
    let short = server.http.get(format!("{}/api/v1/setup?deviceId={id}&challenge=short", server.base)).send();
    assert_eq!(short.await.unwrap().status(), 400);
    // A device from before asks for its key; the cookie of a browser has none.
    let own: Value = server
        .http
        .get(format!("{}/api/v1/auth/devices/key", server.base))
        .bearer_auth(answer["token"].as_str().unwrap())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(own["serverKey"], key.as_str());
    let other = Server::start().await;
    other.admin().await;
    assert_ne!(other.get("", "/setup").await["serverId"], setup["serverId"]);
    assert_ne!(other.get("", &ask(id)).await["proof"], proof.as_str());
}

#[tokio::test]
async fn the_watch_history_is_filtered_and_everyone_sees_only_their_own() {
    let server = Server::start().await;
    let admin = server.admin().await;
    let sam = server.person("sam").await;
    let id = |name: &str| -> i64 {
        server.db.read().unwrap().query_row("SELECT id FROM user WHERE username = ?1", [name], |r| r.get(0)).unwrap()
    };
    let (admin_id, sam_id) = (id("admin"), id("sam"));
    server
        .db
        .write()
        .execute_batch(&format!(
            "INSERT INTO title (id, kind, name, sort_name, added_at) VALUES (1, 'movie', 'Harbour', 'harbour', 1);
             INSERT INTO play (user_id, title_id, title_name, item_name, started_at, ended_at, seconds, from_position,
                               to_position, duration, finished, device, method) VALUES
               ({admin_id}, 1, 'Harbour', NULL, 1000, 2000, 900, 0, 950, 1000, 1, 'TV', 'direct'),
               ({sam_id}, NULL, 'Lost Show', 'S01E02 The =Sum', 3000, 4000, 600, 0, 500, 1000, 0, '=1+1, phone', 'transcode'),
               ({sam_id}, 1, 'Harbour', NULL, 5000, 6000, 300, 0, 300, 1000, 0, 'TV', 'remux');"
        ))
        .unwrap();
    let names = |page: &Value| -> Vec<String> {
        page["plays"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| format!("{} {}", p["userName"].as_str().unwrap(), p["titleName"].as_str().unwrap()))
            .collect()
    };
    let all = server.get(&admin, "/play/history").await;
    assert_eq!(names(&all), ["sam Harbour", "sam Lost Show", "admin Harbour"]);
    assert_eq!((all["total"].as_i64(), all["seconds"].as_i64()), (Some(3), Some(1800)));
    for (query, count) in [
        (format!("user={sam_id}"), 2),
        ("q=sum".into(), 1),
        ("q=%25".into(), 0),
        ("device=TV".into(), 2),
        ("method=original".into(), 2),
        ("method=transcode".into(), 1),
        ("finished=true".into(), 1),
        ("from=2001&to=5000".into(), 1),
        ("title=1&finished=false".into(), 1),
    ] {
        let page = server.get(&admin, &format!("/play/history?{query}")).await;
        assert_eq!(page["plays"].as_array().unwrap().len(), count, "{query}");
        assert_eq!(page["total"], count, "{query}");
    }
    // In pages.
    let first = server.get(&admin, "/play/history?limit=2").await;
    let rest = server.get(&admin, &format!("/play/history?limit=2&cursor={}", first["nextCursor"])).await;
    assert_eq!((names(&first).len(), names(&rest)), (2, vec!["admin Harbour".to_string()]));
    assert!(rest["nextCursor"].is_null());

    // Sam gets their own, also when asking for the admin's.
    assert_eq!(server.get(&sam, "/play/history").await["total"], 2);
    assert_eq!(server.get(&sam, &format!("/play/history?user={admin_id}")).await["total"], 0);
    let filters = server.get(&sam, "/play/history/filters").await;
    assert_eq!(filters["users"].as_array().unwrap().len(), 1);
    assert_eq!(filters["devices"], json!(["=1+1, phone", "TV"]));

    let file = |cookie: String| {
        let request = server.http.get(format!("{}/api/v1/play/history.csv", server.base)).header("cookie", cookie);
        async move { request.send().await.unwrap().text().await.unwrap() }
    };
    assert_eq!(file(admin.clone()).await.lines().count(), 4);
    let mine = file(sam).await;
    assert!(mine.contains("1970-01-01 00:50:00,1970-01-01 01:06:40,sam,Lost Show,S01E02 The =Sum,10.0,no,\"'=1+1, phone\",no,converted"), "{mine}");
    assert!(!mine.contains("admin"));
    let nobody = server.http.get(format!("{}/api/v1/play/history", server.base)).send().await.unwrap();
    assert_eq!(nobody.status(), 401);
}

#[tokio::test]
async fn one_episode_is_asked_for_and_the_admin_sees_which() {
    let server = Server::start().await;
    let admin = server.admin().await;
    let sam = server.person("sam").await;
    server
        .db
        .write()
        .execute_batch(
            "INSERT INTO library (id, name, kind, folder, quality_profile_id, created_at)
               SELECT 1, 'Shows', 'series', 'shows', id, 0 FROM quality_profile LIMIT 1;
             INSERT INTO title (id, kind, library_id, name, sort_name, added_at) VALUES (1, 'series', 1, 'Dates', 'dates', 1);
             INSERT INTO item (id, title_id, kind, season_number, episode_number, air_date, state, state_changed_at) VALUES
               (11, 1, 'episode', 1, 1, '2010-01-01', 'not_on_disk', 0), (12, 1, 'episode', 1, 2, '2010-01-02', 'not_on_disk', 0);",
        )
        .unwrap();
    let post = |cookie: String, path: &str, body: Value| {
        let request = server.http.post(format!("{}/api/v1{path}", server.base)).header("cookie", cookie).json(&body);
        async move {
            let answer = request.send().await.unwrap();
            (answer.status().as_u16(), answer.json::<Value>().await.unwrap())
        }
    };
    let me = server.get(&sam, "/auth/me").await;
    assert_eq!(
        me["capabilities"],
        json!([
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
            "embedded_subtitles"
        ])
    );
    server.put(&admin, "/settings/requests.need_approval", json!({"value": true})).await;

    let (status, answer) = post(sam.clone(), "/requests", json!({"titleId": 1, "itemIds": [12]})).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!((&answer["request"]["state"], &answer["request"]["onlyItems"]), (&json!("pending"), &json!(true)));
    let pending = server.get(&admin, "/requests/pending").await;
    assert_eq!(pending["requests"][0]["episodes"], json!(["S01E02"]));
    let states = |title: &Value| -> Vec<String> {
        title["title"]["items"].as_array().unwrap().iter().map(|i| i["state"].as_str().unwrap().to_string()).collect()
    };
    assert_eq!(states(&server.get(&sam, "/titles/1").await), ["not_on_disk", "not_on_disk"]);
    let id = answer["request"]["id"].as_i64().unwrap();
    assert_eq!(post(sam.clone(), &format!("/requests/{id}/approve"), json!({})).await.0, 403);
    assert_eq!(post(admin.clone(), &format!("/requests/{id}/approve"), json!({})).await.0, 200);
    assert_eq!(states(&server.get(&sam, "/titles/1").await), ["not_on_disk", "wanted"]);

    // Searching for one by hand is the admin's, and starts from an episode nobody asked for.
    assert_eq!(post(sam, "/items/11/search", json!({})).await.0, 403);
    assert_eq!(post(admin.clone(), "/items/11/search", json!({})).await.1["searching"], 1);
    server.db.write().execute("UPDATE item SET state = 'on_disk' WHERE id = 11", []).unwrap();
    assert_eq!(post(admin.clone(), "/items/11/search", json!({})).await.1["searching"], 0);

    // How far a download is, for whoever sees the title.
    server
        .db
        .write()
        .execute_batch(
            "UPDATE item SET state = 'downloading' WHERE id = 12;
             INSERT INTO download (item_id, protocol, name, state, total_bytes, done_bytes, created_at)
               VALUES (12, 'usenet', 'x', 'downloading', 1000, 250, 1);",
        )
        .unwrap();
    let title = server.get(&admin, "/titles/1").await;
    assert_eq!(title["title"]["items"][1]["progress"], 0.25);
    assert!(title["title"]["items"][0].get("progress").is_none());
}

impl Server {
    /// Any call; the status and the answer (null when it is not JSON).
    async fn call(&self, cookie: &str, method: &str, path: &str, body: Value) -> (u16, Value) {
        let answer = self
            .http
            .request(method.parse().unwrap(), format!("{}/api/v1{path}", self.base))
            .header("cookie", cookie)
            .json(&body)
            .send()
            .await
            .unwrap();
        let status = answer.status().as_u16();
        // The event stream does not end.
        if path == "/events" {
            return (status, Value::Null);
        }
        (status, serde_json::from_slice(&answer.bytes().await.unwrap()).unwrap_or(Value::Null))
    }

    /// Two libraries with films rated 6, 16 and not at all, and a person with a child's profile that
    /// sees the first library up to 12. Gives the cookie, in the child's profile, and its id.
    async fn child(&self, name: &str) -> (String, i64) {
        self.db
            .write()
            .execute_batch(
                "INSERT INTO library (id, name, kind, folder, quality_profile_id, created_at)
                   SELECT 1, 'Kids Movies', 'movie', 'kids', id, 0 FROM quality_profile LIMIT 1;
                 INSERT INTO library (id, name, kind, folder, quality_profile_id, created_at)
                   SELECT 2, 'Movies', 'movie', 'movies', id, 0 FROM quality_profile LIMIT 1;
                 INSERT INTO title (id, kind, library_id, name, sort_name, added_at) VALUES
                   (1, 'movie', 1, 'Small', 'small', 1), (2, 'movie', 1, 'Scary', 'scary', 1),
                   (3, 'movie', 1, 'Unknown', 'unknown', 1), (4, 'movie', 2, 'Elsewhere', 'elsewhere', 1);
                 INSERT INTO title_details (title_id, age, fetched_at) VALUES (1, 6, 1), (2, 16, 1), (3, NULL, 1), (4, 6, 1);
                 INSERT INTO item (id, title_id, kind, state, state_changed_at)
                   SELECT id, id, 'movie', 'on_disk', 0 FROM title;
                 INSERT INTO media_file (item_id, library_id, path, size_bytes, added_at)
                   SELECT t.id, t.library_id, t.name, 1, strftime('%s', 'now') FROM title t;",
            )
            .unwrap();
        let cookie = self.person(name).await;
        let new = json!({"name": "Kim", "maxAge": 12, "libraries": [1]});
        assert_eq!(self.call(&cookie, "POST", "/profiles", new.clone()).await.1["error"]["code"], "pin_not_set");
        assert_eq!(self.call(&cookie, "PUT", "/profiles/pin", json!({"pin": "12a4"})).await.0, 400);
        assert_eq!(self.call(&cookie, "PUT", "/profiles/pin", json!({"pin": "2468"})).await.0, 200);
        let (status, made) = self.call(&cookie, "POST", "/profiles", new).await;
        assert_eq!(status, 201, "{made}");
        let id = made["profiles"][1]["id"].as_i64().unwrap();
        let (status, entered) = self.call(&cookie, "POST", &format!("/profiles/{id}/enter"), json!({})).await;
        assert_eq!((status, &entered["leavePinNeeded"]), (200, &json!(true)), "{entered}");
        (cookie, id)
    }
}

#[tokio::test]
async fn conversion_profiles_are_made_changed_and_used_by_admins_and_nothing_starts_by_itself() {
    let server = Server::start().await;
    let admin = server.admin().await;
    let sam = server.person("sam").await;
    let list = server.get(&admin, "/conversion-profiles").await;
    let names: Vec<_> = list["profiles"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["For iPhone, iPad and Mac", "Smaller library"]);
    // A copy with other settings.
    let mut copy = json!({"name": "For the train", "settings": list["profiles"][0]["settings"]});
    copy["settings"]["maxHeight"] = json!(720);
    let (status, made) = server.call(&admin, "POST", "/conversion-profiles", copy.clone()).await;
    assert_eq!((status, &made["profile"]["settings"]["maxHeight"]), (200, &json!(720)), "{made}");
    let id = made["profile"]["id"].as_i64().unwrap();
    assert_eq!(server.call(&admin, "POST", "/conversion-profiles", copy.clone()).await.0, 400, "the name is taken");
    copy["settings"]["quality"] = json!(17);
    assert_eq!(server.call(&admin, "PUT", &format!("/conversion-profiles/{id}"), copy).await.0, 400);

    let library = server.catalog.create_library("Films", "movie", "keep", 2).unwrap().id;
    server.db.write().execute_batch(&format!(
        "INSERT INTO title (id, kind, library_id, name, sort_name, added_at) VALUES (1, 'movie', {library}, 'Film', 'film', 1);
         INSERT INTO item (id, title_id, kind, state, state_changed_at) VALUES (1, 1, 'movie', 'on_disk', 0);
         INSERT INTO media_file (id, item_id, library_id, path, size_bytes, added_at) VALUES (1, 1, {library}, 'film.mkv', 6, 1);",
    )).unwrap();
    let of_library = format!("/libraries/{library}/versions");
    server.put(&admin, &of_library, json!({"profileIds": [1, id]})).await;
    assert_eq!(server.get(&admin, "/titles/1/versions").await["profileIds"], json!([1, id]));
    let (status, why) = server.call(&admin, "DELETE", &format!("/conversion-profiles/{id}"), json!({})).await;
    assert_eq!((status, why["error"]["message"].as_str().unwrap().contains("1 library")), (400, true), "{why}");
    server.streaming.look_at_versions().unwrap();
    assert_eq!(server.get(&admin, "/versions").await["waiting"], json!([]));
    let estimate = server.get(&admin, &format!("{of_library}/estimate?profileId=1")).await;
    assert_eq!((&estimate["estimate"]["files"], &estimate["estimate"]["unread"]), (&json!(1), &json!(1)));

    let (_, begun) = server.call(&admin, "POST", &of_library, json!({"profileId": 1})).await;
    assert_eq!(begun["files"], 1);
    server.put(&admin, "/versions/paused", json!({"paused": true})).await;
    let now = server.get(&admin, "/versions").await;
    assert_eq!((&now["waitsFor"], &now["waiting"][0]["titleName"]), (&json!("paused"), &json!("Film")));
    let rest = server.get(&admin, "/conversion-profiles/1/estimate?files=waiting").await;
    assert_eq!((&rest["estimate"]["files"], &rest["estimate"]["testing"]), (&json!(1), &json!(null)));
    // A version of another time: it is told, counted, and made again only when asked for.
    server
        .db
        .write()
        .execute_batch("UPDATE media_version SET state = 'ready', settings = '{}', size_bytes = 5")
        .unwrap();
    assert_eq!(server.get(&admin, "/conversion-profiles").await["profiles"][0]["older"], 1);
    let older = server.get(&admin, "/conversion-profiles/1/estimate?files=older").await;
    assert_eq!((&older["estimate"]["files"], &older["estimate"]["replacesBytes"]), (&json!(1), &json!(5)));
    assert_eq!(server.call(&admin, "POST", "/conversion-profiles/1/again", json!({})).await.1["files"], 1);
    let now = server.get(&admin, "/versions").await;
    assert_eq!((&now["waiting"][0]["again"], &now["counts"]["waiting"]["files"]), (&json!(true), &json!(1)));
    assert_eq!(now["ready"][0]["state"], "ready", "in use until then");
    server.db.write().execute_batch("UPDATE media_version SET state = 'waiting', again = 0").unwrap();
    // The title does without: nothing waits any more. And back to what its library does.
    server.put(&admin, "/titles/1/versions", json!({"profileIds": []})).await;
    assert_eq!(server.get(&admin, "/versions").await["waiting"], json!([]));
    server.put(&admin, "/titles/1/versions", json!({"profileIds": null})).await;
    assert_eq!(server.get(&admin, "/titles/1/versions").await["own"], false);
    server.put(&admin, &of_library, json!({"profileIds": []})).await;
    assert_eq!(server.call(&admin, "DELETE", &format!("/conversion-profiles/{id}"), json!({})).await.0, 200);

    for (method, path) in [
        ("GET", "/versions"),
        ("GET", "/conversion-profiles"),
        ("PUT", of_library.as_str()),
        ("POST", of_library.as_str()),
        ("PUT", "/titles/1/versions"),
        ("DELETE", "/versions/1"),
        ("POST", "/conversion-profiles/1/again"),
        ("POST", "/conversion-profiles/1/estimate?files=older"),
        ("POST", "/libraries/1/versions/estimate?profileId=1"),
    ] {
        let body = json!({"profileIds": [], "profileId": 1});
        assert_eq!(server.call(&sam, method, path, body).await.0, 403, "{method} {path}");
    }
    // The old way of converting is not switched on any more, for a library that did not have it.
    let old =
        json!({"convert": {"container": "mkv", "video": "h264", "audio": "aac", "maxHeight": 0, "quality": "high"}});
    assert_eq!(server.call(&admin, "PUT", &format!("/libraries/{library}/convert"), old).await.0, 400);
}

#[tokio::test]
async fn a_child_sees_only_what_is_for_it() {
    let server = Server::start().await;
    let admin = server.admin().await;
    let (cookie, _) = server.child("sam").await;
    let me = server.get(&cookie, "/auth/me").await;
    assert_eq!((&me["profile"]["name"], &me["user"]["role"]), (&json!("Kim"), &json!("user")));
    let kim = me["user"]["id"].as_i64().unwrap();

    let ids = |list: &Value, key: &str| -> Vec<i64> {
        list.as_array().unwrap().iter().map(|t| t[key].as_i64().unwrap()).collect()
    };
    assert_eq!(ids(&server.get(&cookie, "/titles").await["titles"], "id"), [1]);
    assert_eq!(ids(&server.get(&cookie, "/play/library?show=all").await["tiles"], "titleId"), [1]);
    assert_eq!(ids(&server.get(&cookie, "/libraries").await["libraries"], "id"), [1]);
    let rows = server.get(&cookie, "/play/home").await;
    assert!(!rows["rows"].as_array().unwrap().is_empty());
    for row in rows["rows"].as_array().unwrap() {
        assert_eq!(ids(&row["tiles"], "titleId"), [1], "{}", row["id"]);
    }
    for title in [2, 3, 4] {
        for (method, path) in [
            ("GET", format!("/titles/{title}")),
            ("GET", format!("/titles/{title}/watched")),
            ("GET", format!("/play/titles/{title}/play")),
            ("GET", format!("/play/positions/{title}")),
            ("PUT", format!("/play/positions/{title}")),
            ("POST", format!("/items/{title}/watched")),
        ] {
            let body = json!({"position": 5.0});
            assert_eq!(server.call(&cookie, method, &path, body).await.0, 404, "{method} {path}");
        }
        let start = json!({"itemId": title, "profile": {}});
        assert_eq!(server.call(&cookie, "POST", "/play/sessions", start).await.0, 404, "{title}");
    }
    assert_eq!(server.call(&cookie, "GET", "/play/library?library=2", json!({})).await.0, 404);

    // Letters and what it may filter by come from its own titles alone, and it keeps its own view.
    let letters = server.get(&cookie, "/play/library/letters?show=all").await;
    let all: i64 = letters["letters"].as_array().unwrap().iter().map(|l| l["count"].as_i64().unwrap()).sum();
    assert_eq!(all, 1, "{letters}");
    assert_eq!(server.call(&cookie, "GET", "/play/library/letters?library=2", json!({})).await.0, 404);
    let view = json!({"libraryViews": {"all": {"sort": "added", "watched": "no"}}});
    assert_eq!(
        server.put(&cookie, "/auth/preferences", view.clone()).await["preferences"]["libraryViews"],
        view["libraryViews"]
    );
    assert!(server.get(&admin, "/auth/preferences").await["preferences"]["libraryViews"].is_null());
    let other = json!({"libraryViews": {"2": {"sort": "added"}}});
    assert_eq!(server.call(&cookie, "PUT", "/auth/preferences", other).await.0, 404, "a library it cannot see");

    // Its own place in a film, not the grown-up's.
    let place = json!({"position": 50.0, "duration": 100.0});
    assert_eq!(server.call(&cookie, "PUT", "/play/positions/1", place).await.0, 204);
    assert_eq!(server.get(&cookie, "/play/positions/1").await["position"]["position"], 50.0);
    // It is no account: nobody can sign in as it, and it is not in the list of users.
    let name: String =
        server.db.read().unwrap().query_row("SELECT username FROM user WHERE id = ?1", [kim], |r| r.get(0)).unwrap();
    let try_it = json!({"username": name, "password": ""});
    assert_eq!(server.call("", "POST", "/auth/login", try_it).await.0, 401);
    assert_eq!(server.get(&admin, "/users").await["users"].as_array().unwrap().len(), 2);

    // The account loses the library: the child loses it too, though it was chosen for it.
    server.db.write().execute("UPDATE user SET all_libraries = 0 WHERE username = 'sam'", []).unwrap();
    assert!(ids(&server.get(&cookie, "/titles").await["titles"], "id").is_empty());
}

#[tokio::test]
async fn a_child_cannot_call_anything_that_is_not_on_its_list() {
    let server = Server::start().await;
    server.admin().await;
    let (cookie, _) = server.child("sam").await;
    // Every route there is, from the source, so that a new one is looked at too.
    let mut paths = std::collections::BTreeSet::new();
    for file in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src")).unwrap() {
        let text = std::fs::read_to_string(file.unwrap().path()).unwrap();
        let mut rest = text.as_str();
        while let Some(at) = rest.find(".route(") {
            rest = &rest[at + 7..];
            let path = rest.trim_start().strip_prefix('"').and_then(|r| r.split('"').next()).unwrap();
            if !path.starts_with("/stream/") {
                paths.insert(path.to_string());
            }
        }
    }
    assert!(paths.len() > 150, "{}", paths.len());
    // What needs no sign-in, so it is the same for anybody. (Signing out ends at the sign-in page.)
    let open = [
        ("GET", "/health"),
        ("GET", "/setup"),
        ("POST", "/setup"),
        ("POST", "/auth/login"),
        ("POST", "/auth/logout"),
        ("GET", "/auth/providers"),
        ("POST", "/auth/jellyfin"),
        ("POST", "/auth/plex"),
        ("GET", "/auth/plex/{ticket}"),
        ("POST", "/auth/devices"),
        ("POST", "/auth/devices/code"),
        ("POST", "/auth/devices/code/poll"),
        ("GET", "/calendar/feed/{token}"),
        ("POST", "/webhooks/played/{token}"),
    ];
    let mut answered = Vec::new();
    for path in &paths {
        let real: String =
            path.split('/').map(|part| if part.starts_with('{') { "1" } else { part }).collect::<Vec<_>>().join("/");
        for method in ["GET", "POST", "PUT", "DELETE", "PATCH"] {
            if open.contains(&(method, path.as_str())) {
                continue;
            }
            let (status, answer) = server.call(&cookie, method, &real, json!({})).await;
            if status != 405 && answer["error"]["code"] != "child_profile" {
                answered.push(format!("{method} {path}"));
            }
        }
    }
    let allowed: std::collections::BTreeSet<String> =
        ar_server::for_a_child().iter().map(|(method, path)| format!("{method} {path}")).collect();
    let answered: std::collections::BTreeSet<String> = answered.into_iter().collect();
    assert_eq!(answered, allowed);
}

#[tokio::test]
async fn leaving_a_childs_profile_needs_the_pin() {
    let server = Server::start().await;
    server.admin().await;
    let (cookie, id) = server.child("sam").await;
    let leave = |pin: &str| json!({"pin": pin});
    assert_eq!(server.call(&cookie, "POST", "/profiles/0/enter", json!({})).await.1["error"]["code"], "pin_needed");
    for left in [4, 3, 2, 1] {
        let (status, answer) = server.call(&cookie, "POST", "/profiles/0/enter", leave("0000")).await;
        assert_eq!((status, &answer["triesLeft"]), (403, &json!(left)));
        assert!(answer["lockedUntil"].is_null());
    }
    assert!(server.call(&cookie, "POST", "/profiles/0/enter", leave("0000")).await.1["lockedUntil"].is_i64());
    // Now the right one waits too, and the profile is still the child's.
    assert_eq!(server.call(&cookie, "POST", "/profiles/0/enter", leave("2468")).await.0, 403);
    assert_eq!(server.get(&cookie, "/auth/me").await["profile"]["id"], id);

    // The way out for a grown-up who is locked out: signing in with the password. The right PIN
    // changes the PIN only from there, and somebody else's profile is nobody's.
    let login = json!({"username": "sam", "password": "another made-up password"});
    let answer = server.http.post(format!("{}/api/v1/auth/login", server.base)).json(&login).send().await.unwrap();
    let grown_up = cookie_of(&answer);
    assert!(server.get(&grown_up, "/auth/me").await["profile"].is_null());
    let other = server.person("ben").await;
    assert_eq!(server.call(&other, "POST", &format!("/profiles/{id}/enter"), json!({})).await.0, 404);
    assert_eq!(server.call(&other, "DELETE", &format!("/profiles/{id}"), json!({})).await.0, 404);

    // Removing the profile signs out what is in it; it never becomes the grown-up's.
    let (status, left) = server.call(&grown_up, "DELETE", &format!("/profiles/{id}"), json!({})).await;
    assert_eq!((status, left["profiles"].as_array().unwrap().len()), (200, 1));
    assert_eq!(server.call(&cookie, "GET", "/auth/me", json!({})).await.0, 401);
    let people: i64 = server
        .db
        .read()
        .unwrap()
        .query_row("SELECT count(*) FROM user WHERE parent_id IS NOT NULL", [], |r| r.get(0))
        .unwrap();
    assert_eq!(people, 0);
}

#[tokio::test]
async fn a_device_keeps_its_profile_and_the_right_pin_leaves_it() {
    let server = Server::start().await;
    server.admin().await;
    let (_, id) = server.child("sam").await;
    let sign_in = json!({"username": "sam", "password": "another made-up password", "name": "Living room TV"});
    let token = server.call("", "POST", "/auth/devices", sign_in).await.1["token"].as_str().unwrap().to_string();
    let ask = |method: &str, path: &str, body: Value| {
        let url = format!("{}/api/v1{path}", server.base);
        let request = server.http.request(method.parse().unwrap(), url).bearer_auth(&token).json(&body);
        async move {
            let answer = request.send().await.unwrap();
            (answer.status().as_u16(), answer.json::<Value>().await.unwrap_or(Value::Null))
        }
    };
    assert!(ask("GET", "/auth/me", json!({})).await.1["profile"].is_null());
    assert_eq!(ask("POST", &format!("/profiles/{id}/enter"), json!({})).await.0, 200);
    assert_eq!(ask("GET", "/auth/me", json!({})).await.1["profile"]["name"], "Kim");
    assert_eq!(ask("POST", "/requests", json!({"tmdbId": 1})).await.1["error"]["code"], "child_profile");
    let (status, answer) = ask("POST", "/profiles/0/enter", json!({"pin": "2468"})).await;
    assert_eq!((status, &answer["profiles"][0]["current"]), (200, &json!(true)));
    assert!(ask("GET", "/auth/me", json!({})).await.1["profile"].is_null());
    // Back at the account the limits can be changed, and they hold at once.
    let wider = json!({"name": "Kim", "maxAge": 16, "showUnrated": true, "libraries": null});
    assert_eq!(ask("PUT", &format!("/profiles/{id}"), wider).await.0, 200);
    ask("POST", &format!("/profiles/{id}/enter"), json!({})).await;
    assert_eq!(ask("GET", "/titles", json!({})).await.1["titles"].as_array().unwrap().len(), 4);
}

#[tokio::test]
async fn offline_downloads_fetch_missing_episodes_serve_ranges_and_sync_offline_watching() {
    let server = Server::start().await;
    let admin = server.admin().await;
    let _ = server.person("sam").await;
    let sign_in = json!({"username": "sam", "password": "another made-up password", "name": "Sam iPhone"});
    let token = server.call("", "POST", "/auth/devices", sign_in).await.1["token"].as_str().unwrap().to_string();

    let ask = |method: &str, path: &str, body: Value| {
        let url = format!("{}/api/v1{path}", server.base);
        let request = server.http.request(method.parse().unwrap(), url).bearer_auth(&token).json(&body);
        async move {
            let answer = request.send().await.unwrap();
            (answer.status().as_u16(), answer.json::<Value>().await.unwrap_or(Value::Null))
        }
    };

    let me = ask("GET", "/auth/me", json!({})).await.1;
    assert!(me["capabilities"].as_array().unwrap().contains(&json!("offline_downloads")));
    server.put(&admin, "/settings/jit.enabled", json!({"value": true})).await;
    server.put(&admin, "/settings/streaming.enabled", json!({"value": true})).await;

    // Create a series library with 4 aired episodes and no files on disk yet.
    let lib = server.catalog.create_library("Series", "series", "jit", 2).unwrap();
    let title_id: i64 = {
        let conn = server.db.write();
        conn.execute(
            "INSERT INTO title (kind, library_id, name, sort_name, status, added_at)
             VALUES ('series', ?1, 'Horizon', 'Horizon', 'Returning Series', 100)",
            [lib.id],
        )
        .unwrap();
        conn.last_insert_rowid()
    };
    let mut eps = Vec::new();
    for ep in 1..=4i64 {
        let id = {
            let conn = server.db.write();
            conn.execute(
                "INSERT INTO item (title_id, kind, season_number, episode_number, name, air_date, state, state_changed_at)
                 VALUES (?1, 'episode', 1, ?2, ?3, '2024-01-01', 'not_on_disk', 100)",
                ar_db::rusqlite::params![title_id, ep, format!("Part {ep}")],
            )
            .unwrap();
            conn.last_insert_rowid()
        };
        eps.push(id);
    }

    // Device asks for a smart "Next 2 unwatched" rule; neither episode has a file yet, so the
    // server immediately marks both wanted and reports waiting_for_server.
    let profile = json!({
        "containers": ["mp4", "mkv"],
        "video": [{"codec": "h264", "bitDepth": [8]}],
        "audio": [{"codec": "aac", "maxChannels": 2}],
        "subtitles": {"text": ["webvtt"], "styled": ["ass"], "image": ["pgs"]},
        "maxBitrate": 0
    });
    let (status, created) = ask(
        "POST",
        "/play/downloads",
        json!({"titleId": title_id, "scope": "unwatched", "keepCount": 2, "quality": "original", "profile": profile}),
    )
    .await;
    assert_eq!(status, 200, "{created}");
    assert_eq!(created["rules"].as_array().unwrap().len(), 1);
    let dls = created["downloads"].as_array().unwrap();
    assert_eq!(dls.len(), 2);
    assert_eq!(dls[0]["state"], "waiting_for_server");
    assert_eq!(dls[0]["serverState"], "wanted");

    // Simulate episode 1 arriving on disk with pre-stored MediaFacts so ffprobe isn't required.
    let lib_root = server.catalog.library_path(&lib);
    let ep1_rel = "Horizon/Season 01/S01E01.mp4";
    let ep1_path = lib_root.join(ep1_rel);
    std::fs::create_dir_all(ep1_path.parent().unwrap()).unwrap();
    let payload_bytes: Vec<u8> = (0..4096u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(&ep1_path, &payload_bytes).unwrap();
    let stamp = ar_stream::facts::file_stamp(&ep1_path).unwrap();
    let media_file_id: i64 = {
        let conn = server.db.write();
        conn.execute(
            "INSERT INTO media_file (item_id, library_id, path, size_bytes, added_at)
             VALUES (?1, ?2, ?3, ?4, 200)",
            ar_db::rusqlite::params![eps[0], lib.id, ep1_rel, stamp.0],
        )
        .unwrap();
        let fid = conn.last_insert_rowid();
        let facts = ar_stream::facts::MediaFacts {
            container: "mov,mp4,m4a,3gp,3g2,mj2".into(),
            duration: 1200.0,
            start_time: 0.0,
            bit_rate: Some(2_000_000),
            streams: vec![
                ar_stream::facts::Stream {
                    index: 0,
                    kind: "video".into(),
                    codec: "h264".into(),
                    width: Some(1920),
                    height: Some(1080),
                    bit_depth: Some(8),
                    default: true,
                    ..Default::default()
                },
                ar_stream::facts::Stream {
                    index: 1,
                    kind: "audio".into(),
                    codec: "aac".into(),
                    channels: Some(2),
                    language: Some("eng".into()),
                    default: true,
                    ..Default::default()
                },
            ],
            chapters: vec![],
            begin_in: None,
        };
        conn.execute(
            "INSERT INTO media_facts (media_file_id, size_bytes, modified_at, read_at, facts, keyframes_from)
             VALUES (?1, ?2, ?3, 200, ?4, 'mp4-index')",
            ar_db::rusqlite::params![fid, stamp.0, stamp.1, serde_json::to_string(&facts).unwrap()],
        )
        .unwrap();
        conn.execute("UPDATE item SET state = 'on_disk' WHERE id = ?1", [eps[0]]).unwrap();
        fid
    };
    let _ = media_file_id;

    // Listing downloads reconciles episode 1 to `ready` and provides a byte-range file URL.
    let (_, listed) = ask("GET", "/play/downloads", json!({})).await;
    let ep1_dl = listed["downloads"].as_array().unwrap().iter().find(|d| d["itemId"] == eps[0]).unwrap();
    assert_eq!(ep1_dl["state"], "ready", "{ep1_dl}");
    let file_url = ep1_dl["urls"]["file"].as_str().unwrap();
    let dl_id = ep1_dl["id"].as_i64().unwrap();

    let range_res = server
        .http
        .get(format!("{}{file_url}", server.base))
        .bearer_auth(&token)
        .header("Range", "bytes=100-199")
        .send()
        .await
        .unwrap();
    assert_eq!(range_res.status().as_u16(), 206);
    assert_eq!(range_res.bytes().await.unwrap().as_ref(), &payload_bytes[100..200]);

    assert_eq!(ask("POST", &format!("/play/downloads/{dl_id}/complete"), json!({})).await.0, 200);

    // Watch episode 1 to completion offline and stop partway through episode 2 offline, then sync!
    let now_ts = ar_db::now();
    let sync_payload = json!({
        "plays": [{
            "eventId": "offline-sitting-1",
            "itemId": eps[0],
            "startedAt": now_ts - 1200,
            "endedAt": now_ts - 10,
            "seconds": 1180,
            "fromPosition": 0.0,
            "toPosition": 1180.0,
            "duration": 1200.0,
            "finished": true,
            "method": "direct"
        }],
        "positions": [{
            "itemId": eps[1],
            "position": 420.0,
            "duration": 1200.0,
            "updatedAt": now_ts - 5
        }]
    });
    let (status, synced) = ask("POST", "/play/offline/sync", sync_payload.clone()).await;
    assert_eq!(status, 200, "{synced}");
    assert_eq!(synced["syncedPlays"], 1);
    // Sending the exact same offline batch again on a flaky network is idempotent!
    let (_, replay) = ask("POST", "/play/offline/sync", sync_payload).await;
    assert_eq!(replay["syncedPlays"], 0);

    // Watch history recorded the offline sitting once with `offline: true`, episode 1 is marked
    // removeFromDevice by the smart rule, and episode 3 was rotated in and requested on the server!
    let (_, history) = ask("GET", "/play/history", json!({})).await;
    assert_eq!(history["total"], 1);
    assert_eq!(history["plays"][0]["offline"], true);
    assert_eq!(history["plays"][0]["seconds"], 1180);

    let after_dls = synced["downloads"].as_array().unwrap();
    let old_ep1 = after_dls.iter().find(|d| d["itemId"] == eps[0]).unwrap();
    assert_eq!(old_ep1["removeFromDevice"], true);
    assert!(after_dls.iter().any(|d| d["itemId"] == eps[2]), "episode 3 rotated into next-2-unwatched");
    assert_eq!(ask("GET", &format!("/play/positions/{}", eps[1]), json!({})).await.1["position"]["position"], 420.0);
}

#[tokio::test]
async fn a_child_downloads_the_episodes_that_are_there_and_is_told_which_are_not() {
    let server = Server::start().await;
    let admin = server.admin().await;
    server.put(&admin, "/settings/streaming.enabled", json!({"value": true})).await;
    let (cookie, _) = server.child("sam").await;
    server
        .db
        .write()
        .execute_batch(
            "INSERT INTO title (id, kind, library_id, name, sort_name, added_at) VALUES
               (5, 'series', 1, 'Small Show', 'small show', 1), (6, 'series', 1, 'Scary Show', 'scary show', 1);
             INSERT INTO title_details (title_id, age, fetched_at) VALUES (5, 6, 1), (6, 16, 1);
             INSERT INTO item (id, title_id, kind, season_number, episode_number, name, air_date, state, state_changed_at)
               SELECT t.id * 10 + e.value, t.id, 'episode', 1 + e.value / 4, 1 + (e.value - 1) % 3, 'Part ' || e.value,
                      '2024-01-01', iif(e.value IN (1, 3), 'on_disk', 'not_on_disk'), 1
                 FROM title t JOIN json_each('[1,2,3,4]') e WHERE t.id IN (5, 6);
             INSERT INTO media_file (item_id, library_id, path, size_bytes, added_at)
               SELECT id, 1, 'x' || id, 1, strftime('%s', 'now') FROM item WHERE title_id IN (5, 6) AND state = 'on_disk';",
        )
        .unwrap();
    let ask = |body: Value| server.call(&cookie, "POST", "/play/downloads", body);
    let numbers = |list: &Value| -> Vec<i64> {
        let mut ids: Vec<i64> = list.as_array().unwrap().iter().map(|d| d["itemId"].as_i64().unwrap()).collect();
        ids.sort();
        ids
    };
    let requests = || -> i64 {
        let sql = "SELECT count(*) FROM item WHERE state IN ('wanted', 'downloading')";
        server.db.read().unwrap().query_row(sql, [], |r| r.get(0)).unwrap()
    };

    let (status, got) = ask(json!({"titleId": 5, "scope": "season", "seasonNumber": 1, "profile": {}})).await;
    assert_eq!(status, 200, "{got}");
    assert_eq!((numbers(&got["downloads"]), numbers(&got["leftOut"])), (vec![51, 53], vec![52]));
    let left =
        json!({"itemId": 52, "itemName": "Part 2", "seasonNumber": 1, "episodeNumber": 2, "reason": "not_on_server"});
    assert_eq!(got["leftOut"][0], left);
    let (_, got) = ask(json!({"titleId": 5, "scope": "all", "profile": {}})).await;
    assert_eq!((numbers(&got["downloads"]), numbers(&got["leftOut"])), (vec![51, 53], vec![52, 54]));
    let (_, got) = ask(json!({"itemIds": [51, 52], "profile": {}})).await;
    assert_eq!(numbers(&got["leftOut"]), [52]);

    // Nothing of it is there: refused as before, and no rule is kept for it.
    let rules = "SELECT count(*) FROM offline_rule WHERE season_number = 2 OR title_id = 6";
    for nothing in [json!({"titleId": 5, "scope": "season", "seasonNumber": 2}), json!({"itemId": 52})] {
        let mut body = nothing;
        body["profile"] = json!({});
        let (status, why) = ask(body).await;
        assert_eq!((status, &why["error"]["code"]), (403, &json!("child_profile")));
    }
    // What the age limit does not allow is not there for it, also when all of it is on the server.
    server.db.write().execute("UPDATE item SET state = 'on_disk' WHERE title_id = 6", []).unwrap();
    for body in [json!({"titleId": 6, "scope": "all", "profile": {}}), json!({"itemIds": [61, 51], "profile": {}})] {
        let (status, answer) = ask(body).await;
        assert_eq!(status, 404, "{answer}");
    }
    // Named with a title that is allowed, it is of no title.
    let (status, answer) = ask(json!({"titleId": 5, "itemIds": [61], "profile": {}})).await;
    assert!(status >= 400, "{answer}");
    let count: i64 = server.db.read().unwrap().query_row(rules, [], |r| r.get(0)).unwrap();
    assert_eq!((count, requests()), (0, 0), "a child asks the server for nothing");
}

#[tokio::test(flavor = "multi_thread")]
async fn pictures_while_seeking_reach_players_devices_and_the_admin() {
    if !std::process::Command::new("ffmpeg").arg("-version").output().is_ok_and(|o| o.status.success()) {
        eprintln!("ffmpeg is not installed; skipped");
        return;
    }
    let server = Server::start().await;
    let admin = server.admin().await;
    let person = server.person("sam").await;
    server.put(&admin, "/settings/streaming.enabled", json!({"value": true})).await;
    server.put(&admin, "/settings/streaming.hardware", json!({"value": "none"})).await;
    let films = server.catalog.create_library("Films", "movie", "keep", 2).unwrap();
    let folder = server.catalog.library_path(&films);
    std::fs::create_dir_all(&folder).unwrap();
    let made = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=320x180:rate=5:duration=60"])
        .args(["-f", "lavfi", "-i", "sine=duration=60", "-c:v", "libx264", "-g", "10", "-c:a", "aac"])
        .arg(folder.join("film.mkv"))
        .status()
        .unwrap();
    assert!(made.success());
    let size = std::fs::metadata(folder.join("film.mkv")).unwrap().len();
    server
        .db
        .write()
        .execute_batch(&format!(
            "INSERT INTO title (id, kind, library_id, name, sort_name, added_at) VALUES (1, 'movie', {lib}, 'Made Up Film', 'made up film', 1);
             INSERT INTO item (id, title_id, kind, state, state_changed_at) VALUES (1, 1, 'movie', 'on_disk', 1);
             INSERT INTO media_file (id, item_id, library_id, path, size_bytes, added_at) VALUES (1, 1, {lib}, 'film.mkv', {size}, 1);",
            lib = films.id
        ))
        .unwrap();
    server.streaming.read_facts(1, false).await.unwrap();

    let profile = json!({"containers": ["mkv"], "video": [{"codec": "h264"}], "audio": [{"codec": "aac"}]});
    let play = json!({"itemId": 1, "profile": profile});
    let (_, before) = server.call(&person, "POST", "/play/sessions", play.clone()).await;
    assert_eq!(before["previews"], Value::Null, "{before}");
    server
        .call(&person, "DELETE", &format!("/play/sessions/{}", before["sessionId"].as_str().unwrap()), json!({}))
        .await;
    let told = server.get(&admin, "/previews").await;
    assert_eq!((&told["files"], &told["done"]), (&json!(1), &json!(0)), "{told}");
    assert!(server.streaming.picture_now().await.unwrap());

    let (_, started) = server.call(&person, "POST", "/play/sessions", play).await;
    let pictures = &started["previews"];
    assert_eq!((&pictures["count"], &pictures["interval"]), (&json!(6), &json!(10.0)), "{started}");
    let fetch = |url: &str| {
        let request = server.http.get(format!("{}{url}", server.base)).header("cookie", &person);
        async move {
            let answer = request.send().await.unwrap();
            let kind = answer.headers().get("content-type").map(|v| v.to_str().unwrap().to_string());
            (answer.status().as_u16(), kind.unwrap_or_default(), answer.bytes().await.unwrap())
        }
    };
    let sheet = fetch(&pictures["url"].as_str().unwrap().replace("{n}", "0")).await;
    assert_eq!((sheet.0, sheet.1.as_str(), &sheet.2[..2]), (200, "image/jpeg", &[0xFF, 0xD8][..]));
    for wrong in ["1", "x", ".."] {
        assert_eq!(fetch(&pictures["url"].as_str().unwrap().replace("{n}", wrong)).await.0, 404, "{wrong}");
    }
    let list = pictures["playlist"].as_str().unwrap();
    let text = String::from_utf8(fetch(list).await.2.to_vec()).unwrap();
    assert!(text.contains("#EXT-X-I-FRAMES-ONLY") && text.matches("#EXTINF:10.000,").count() == 6, "{text}");
    let film = fetch(&list.replace("index.m3u8", "pictures.mp4")).await;
    assert_eq!((film.0, film.1.as_str()), (200, "video/mp4"));

    // For a device that takes the film along.
    let sign_in = json!({"username": "sam", "password": "another made-up password", "name": "A phone"});
    let token = server.call("", "POST", "/auth/devices", sign_in).await.1["token"].as_str().unwrap().to_string();
    let request = server.http.post(format!("{}/api/v1/play/downloads", server.base)).bearer_auth(&token);
    let body = json!({"itemId": 1, "scope": "movie", "quality": "original", "profile": profile});
    let answer: Value = request.json(&body).send().await.unwrap().json().await.unwrap();
    let of = &answer["downloads"][0]["previews"];
    assert_eq!((&of["count"], &of["playlist"]), (&json!(6), &Value::Null), "{answer}");
    let url = of["url"].as_str().unwrap();
    assert!(url.starts_with("/stream/offline/") && url.ends_with("/previews/{n}.jpg"), "{url}");
    let answer = server.http.get(format!("{}{}", server.base, url.replace("{n}", "0"))).bearer_auth(&token);
    assert_eq!(answer.send().await.unwrap().bytes().await.unwrap(), sheet.2);

    // The admin sees the space, and switches a library off; nobody else does.
    let told = server.get(&admin, "/previews").await;
    assert_eq!((&told["done"], &told["waitsFor"]), (&json!(1), &Value::Null), "{told}");
    assert!(told["bytes"].as_i64().unwrap() > 0);
    assert_eq!(told["libraries"][0]["on"], true);
    let switch = format!("/libraries/{}/previews", films.id);
    assert_eq!(server.call(&person, "GET", "/previews", json!({})).await.0, 403);
    assert_eq!(server.call(&person, "PUT", &switch, json!({"on": false})).await.0, 403);
    assert_eq!(server.call(&admin, "PUT", "/libraries/999/previews", json!({"on": false})).await.0, 404);
    server.put(&admin, &switch, json!({"on": false})).await;
    let told = server.get(&admin, "/previews").await;
    assert_eq!((&told["files"], &told["done"], &told["bytes"]), (&json!(0), &json!(0), &json!(0)), "{told}");
    assert_eq!(fetch(list).await.0, 404);
}

#[tokio::test]
async fn the_api_key_opens_the_event_stream_whatever_else_comes_with_it() {
    let server = Server::start().await;
    server.admin().await;
    server.settings.set("general.api_key", json!("a-made-up-key")).unwrap();
    let ask = async |key: &str, other: (&'static str, &'static str)| {
        let url = format!("{}/api/v1/events", server.base);
        let request = server.http.get(url).header("x-api-key", key).header(other.0, other.1);
        request.send().await.unwrap().status().as_u16()
    };
    for other in [("authorization", "Bearer nobody"), ("cookie", "alphareign_session=nobody")] {
        assert_eq!(ask("a-made-up-key", other).await, 200, "{other:?}");
        assert_eq!(ask("another", other).await, 401, "{other:?}");
    }
}
