//! What docs/streaming/admin.md promises an app that an admin signed in to.

use std::collections::BTreeSet;
use std::time::Duration;

use super::*;

/// Every path of the API, from the source, so that a new one is looked at too.
fn paths() -> BTreeSet<String> {
    let mut paths = BTreeSet::new();
    for file in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src")).unwrap() {
        let text = std::fs::read_to_string(file.unwrap().path()).unwrap();
        for rest in text.split(".route(").skip(1) {
            let path = rest.trim_start().strip_prefix('"').and_then(|r| r.split('"').next()).unwrap();
            if !path.starts_with("/stream/") {
                paths.insert(path.to_string());
            }
        }
    }
    assert!(paths.len() > 150, "{}", paths.len());
    paths
}

/// The routes the page names: for an admin only, and for anyone.
fn written() -> (BTreeSet<String>, BTreeSet<String>) {
    let page = include_str!("../../../../docs/streaming/admin.md");
    let (mut admins, mut anyones) = (BTreeSet::new(), BTreeSet::new());
    let words: Vec<&str> = page.split('`').collect();
    for (n, word) in words.iter().enumerate().skip(1).step_by(2) {
        let Some((method, path)) = word.split_once(' ') else { continue };
        if ["GET", "POST", "PUT", "DELETE"].contains(&method) && path.starts_with('/') {
            let route = format!("{method} {}", path.split('?').next().unwrap());
            let anyone = words.get(n + 1).is_some_and(|after| after.starts_with(" (anyone)"));
            if anyone { &mut anyones } else { &mut admins }.insert(route);
        }
    }
    (admins, anyones)
}

/// A path with the id of nothing in it.
fn real(path: &str) -> String {
    path.split('/').map(|part| if part.starts_with('{') { "999999" } else { part }).collect::<Vec<_>>().join("/")
}

impl Server {
    /// Sign a device in as an app does, and give its token.
    async fn device(&self, username: &str, password: &str) -> String {
        let body = json!({"username": username, "password": password, "name": "A phone"});
        let (status, answer) = self.call("", "POST", "/auth/devices", body).await;
        assert_eq!(status, 201, "{answer}");
        answer["token"].as_str().unwrap().to_string()
    }

    async fn with_token(&self, token: &str, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let url = format!("{}/api/v1{path}", self.base);
        let request = self.http.request(method.parse().unwrap(), url).bearer_auth(token).json(body);
        let answer = request.send().await.unwrap();
        let status = answer.status().as_u16();
        if path == "/events" {
            return (status, Value::Null);
        }
        (status, serde_json::from_slice(&answer.bytes().await.unwrap()).unwrap_or(Value::Null))
    }

    async fn listen(&self, token: &str) -> Listener {
        let url = format!("{}/api/v1/events", self.base);
        let answer = self.http.get(url).bearer_auth(token).send().await.unwrap();
        assert_eq!(answer.status().as_u16(), 200);
        let mut listener = Listener { answer, text: String::new() };
        assert_eq!(listener.next().await.unwrap()["type"], "hello");
        listener
    }
}

struct Listener {
    answer: reqwest::Response,
    text: String,
}

impl Listener {
    /// The next message; none when the stream has ended.
    async fn next(&mut self) -> Option<Value> {
        let wait = Duration::from_secs(10);
        loop {
            if let Some((message, rest)) = self.text.split_once("\n\n") {
                let value = message.strip_prefix("data: ").map(|m| serde_json::from_str(m).unwrap());
                self.text = rest.to_string();
                if value.is_some() {
                    return value;
                }
                continue;
            }
            let more = tokio::time::timeout(wait, self.answer.chunk()).await.expect("a message or the end in time");
            self.text.push_str(std::str::from_utf8(&more.ok()??).unwrap());
        }
    }

    async fn wait_for(&mut self, kind: &str) -> Value {
        loop {
            let message = self.next().await.expect("the stream goes on");
            if message["type"] == kind {
                return message;
            }
        }
    }
}

const ADMIN: (&str, &str) = ("admin", "a made-up password");
const METHODS: [&str; 5] = ["GET", "POST", "PUT", "DELETE", "PATCH"];

#[tokio::test]
async fn every_route_for_admins_is_on_the_page_and_refuses_everybody_else() {
    let server = Server::start().await;
    server.admin().await;
    server.person("max").await;
    let user = server.device("max", "another made-up password").await;
    // The child is in a profile of an admin: that makes it no admin.
    let (cookie, profile) = server.child("sam").await;
    server.db.write().execute("UPDATE user SET role = 'admin' WHERE username = 'sam'", []).unwrap();
    let child = server.device("sam", "another made-up password").await;
    let (status, answer) = server.with_token(&child, "POST", &format!("/profiles/{profile}/enter"), &json!({})).await;
    assert_eq!(status, 200, "{answer}");

    let mut refused = BTreeSet::new();
    for path in paths() {
        for method in METHODS {
            let (status, answer) = server.with_token(&user, method, &real(&path), &json!({})).await;
            if status == 403 && answer["error"]["code"] == "forbidden" {
                refused.insert(format!("{method} {path}"));
            }
        }
    }
    let (admins, anyones) = written();
    // Somebody who is no admin may ask for a title from AniDB, but not add one; the page of api.md says so.
    refused.remove("POST /anidb/{aid}/add");
    let missing: Vec<_> = refused.difference(&admins).collect();
    let wrong: Vec<_> = admins.difference(&refused).collect();
    assert!(missing.is_empty() && wrong.is_empty(), "not on the page: {missing:#?}\nnot for admins only: {wrong:#?}");
    assert!(admins.len() > 140, "{}", admins.len());

    let known = paths();
    for route in &anyones {
        let (_, path) = route.split_once(' ').unwrap();
        assert!(known.contains(path) && !refused.contains(route), "{route}");
    }
    for route in &admins {
        let (method, path) = route.split_once(' ').unwrap();
        for (device, cookie) in [(child.as_str(), ""), ("", cookie.as_str())] {
            let (status, answer) = if cookie.is_empty() {
                server.with_token(device, method, &real(path), &json!({})).await
            } else {
                server.call(cookie, method, &real(path), json!({})).await
            };
            assert_eq!((status, &answer["error"]["code"]), (403, &json!("child_profile")), "{route}");
        }
        let (status, _) = server.with_token("nobody", method, &real(path), &json!({})).await;
        assert_eq!(status, 401, "{route}");
    }
}

#[tokio::test]
async fn an_app_that_an_admin_signed_in_to_may_call_every_one_of_them() {
    let server = Server::start().await;
    server.admin().await;
    let token = server.device(ADMIN.0, ADMIN.1).await;
    // These go out to the internet, or try the machine's graphics chip.
    let not_here = [
        "POST /anidb/test",
        "POST /subtitles/test",
        "POST /indexers/definitions",
        "POST /media-servers/plex/sign-in",
        "GET /media-servers/plex/sign-in/{pin}",
        "POST /media-servers/plex/sign-in/{pin}",
        "POST /play/capabilities",
    ];
    let mut wrong = Vec::new();
    for route in written().0.iter().filter(|route| !not_here.contains(&route.as_str())) {
        let (method, path) = route.split_once(' ').unwrap();
        let (status, answer) = server.with_token(&token, method, &real(path), &json!({})).await;
        // An id that is gone is never a mistake of the server's.
        if [401, 403, 405, 500].contains(&status) {
            wrong.push(format!("{route}: {status} {answer}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[tokio::test]
async fn only_an_admin_is_told_of_the_admins_parts() {
    let server = Server::start().await;
    server.admin().await;
    let (child, _) = server.child("sam").await;
    let person = server.person("max").await;
    let admin = server.device(ADMIN.0, ADMIN.1).await;
    let parts = |me: &Value| -> Vec<String> {
        let all = me["capabilities"].as_array().unwrap().iter().map(|c| c.as_str().unwrap().to_string());
        all.filter(|c| c.starts_with("admin_")).collect()
    };
    let told = parts(&server.with_token(&admin, "GET", "/auth/me", &json!({})).await.1);
    let page = include_str!("../../../../docs/streaming/admin.md");
    let rows = page.lines().filter_map(|l| l.strip_prefix("| `admin_")?.split('`').next());
    assert_eq!(told, rows.map(|name| format!("admin_{name}")).collect::<Vec<_>>());
    for cookie in [&person, &child] {
        let me = server.get(cookie, "/auth/me").await;
        assert!(parts(&me).is_empty() && me["capabilities"].as_array().unwrap().len() > 5, "{me}");
    }
}

#[tokio::test]
async fn an_app_hears_of_what_changed_also_when_nobody_asked_for_it() {
    let server = Server::start().await;
    server.admin().await;
    server.person("max").await;
    let admin = server.device(ADMIN.0, ADMIN.1).await;
    let user = server.device("max", "another made-up password").await;
    let (mut app, mut theirs) = (server.listen(&admin).await, server.listen(&user).await);
    for (kind, sql) in [
        ("history", "INSERT INTO history (at, kind, message) VALUES (1, 'imported', 'A made-up film arrived')"),
        (
            "notices",
            "INSERT INTO notice (user_id, at, kind, message) SELECT min(id), 1, 'ready', 'It is here' FROM user",
        ),
        ("history", "UPDATE history SET message = 'Another'"),
        (
            "takeover",
            "INSERT INTO takeover_list (state, created_at) VALUES ('ready', 1); INSERT INTO takeover_go (list_id, state, created_at) VALUES (1, 'going', 1)",
        ),
        (
            "takeover",
            "INSERT INTO takeover_go_title (go_id, title_id, title, state, changed_at) VALUES (1, 1, 'A made-up film', 'moving', 1)",
        ),
        ("takeover", "INSERT INTO takeover_done (at, report) VALUES (1, '{}')"),
    ] {
        // As the work in the background writes.
        server.db.write().execute_batch(sql).unwrap();
        app.wait_for(kind).await;
        // Others hear that something changed, and nothing of what.
        assert_eq!(theirs.wait_for(kind).await, json!({"type": kind}));
    }
}

#[tokio::test]
async fn a_lost_phone_hears_nothing_more_once_an_admin_signs_it_out() {
    let server = Server::start().await;
    server.admin().await;
    server.person("max").await;
    let admin = server.device(ADMIN.0, ADMIN.1).await;
    for with in ["the device", "a new password", "switched off"] {
        let _ = server.db.write().execute("UPDATE user SET disabled = 0", []);
        let password = if with == "switched off" { "a newer made-up password" } else { "another made-up password" };
        let phone = server.device("max", password).await;
        let mut stream = server.listen(&phone).await;
        let (_, all) = server.with_token(&admin, "GET", "/auth/devices", &json!({})).await;
        let theirs = all["devices"].as_array().unwrap().iter().find(|d| d["username"] == "max").unwrap();
        let (_, people) = server.with_token(&admin, "GET", "/users", &json!({})).await;
        let max = people["users"].as_array().unwrap().iter().find(|u| u["username"] == "max").unwrap()["id"].clone();
        let (method, path, body) = match with {
            "the device" => ("DELETE", format!("/auth/devices/{}", theirs["id"]), json!({})),
            "a new password" => ("PUT", format!("/users/{max}"), json!({"password": "a newer made-up password"})),
            _ => ("PUT", format!("/users/{max}"), json!({"disabled": true})),
        };
        let (status, answer) = server.with_token(&admin, method, &path, &body).await;
        assert_eq!(status, 200, "{with}: {answer}");
        // Nothing but the end, though it said nothing itself.
        while let Some(message) = stream.next().await {
            assert_ne!(message["type"], "users", "{with}");
        }
        assert_eq!(server.with_token(&phone, "GET", "/auth/me", &json!({})).await.0, 401, "{with}");
    }
}

#[tokio::test]
async fn an_app_can_draw_the_settings_from_what_the_server_says() {
    let server = Server::start().await;
    server.admin().await;
    let token = server.device(ADMIN.0, ADMIN.1).await;
    let (_, all) = server.with_token(&token, "GET", "/settings", &json!({})).await;
    let settings = all["settings"].as_array().unwrap();
    let groups: BTreeSet<&str> = all["sections"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|s| s["groups"].as_array().unwrap())
        .map(|g| g["name"].as_str().unwrap())
        .collect();
    assert!(settings.iter().all(|s| groups.contains(s["group"].as_str().unwrap())));
    // Each says itself in which section it is, and that one has its group.
    for s in settings {
        let section = all["sections"].as_array().unwrap().iter().find(|one| one["id"] == s["section"]);
        let groups = section.unwrap_or_else(|| panic!("no section for {}", s["key"]))["groups"].as_array().unwrap();
        assert!(groups.iter().any(|g| g["name"] == s["group"]), "{}", s["key"]);
    }
    let of =
        |all: &Value, key: &str| all["settings"].as_array().unwrap().iter().find(|s| s["key"] == key).unwrap().clone();
    // A secret never comes back, and what is shown in its place changes nothing.
    assert_eq!(of(&all, "metadata.tmdb_api_key")["value"], "********");
    let (status, _) =
        server.with_token(&token, "PUT", "/settings/metadata.tmdb_api_key", &json!({"value": "********"})).await;
    assert_eq!((status, server.settings.get_text("metadata.tmdb_api_key").as_str()), (200, "made-up-key"));
    // One that is made by the server says how.
    let action = of(&all, "general.api_key")["action"].clone();
    assert_eq!(action["label"], "Create key");
    let (method, path) = (action["method"].as_str().unwrap(), action["path"].as_str().unwrap());
    let (_, made) = server.with_token(&token, method, path, &json!({})).await;
    assert!(made["apiKey"].as_str().unwrap().len() > 20);
    // A choice: one that is not there is refused with the ones that are, and the answer is the whole page again.
    let put = async |value: &str| {
        server.with_token(&token, "PUT", "/settings/streaming.hardware", &json!({"value": value})).await
    };
    let (status, why) = put("steam").await;
    assert_eq!((status, &why["error"]["code"]), (400, &json!("bad_request")));
    assert!(why["error"]["message"].as_str().unwrap().contains("videotoolbox"), "{why}");
    let (status, now) = put("none").await;
    assert_eq!((status, &of(&now, "streaming.hardware")["value"]), (200, &json!("none")));
    assert_eq!(now["sections"], all["sections"]);
    assert_eq!(of(&now, "general.api_key")["action"]["label"], "Replace key");
}

#[tokio::test]
async fn an_app_can_draw_the_type_settings_of_a_library() {
    let server = Server::start().await;
    server.admin().await;
    let token = server.device(ADMIN.0, ADMIN.1).await;
    let (status, all) = server.with_token(&token, "GET", "/libraries/type-settings", &json!({})).await;
    assert_eq!(status, 200);
    let keys = |kind: &str| -> Vec<&str> {
        all["typeSettings"][kind].as_array().unwrap().iter().map(|f| f["key"].as_str().unwrap()).collect()
    };
    assert_eq!(keys("movie"), ["searchAfterDays", "maxGb"]);
    assert_eq!(keys("series"), ["maxGb"]);
    assert_eq!(keys("anime"), ["dualAudio", "anidb", "absoluteNumbers", "maxGb"]);
    assert_eq!(keys("music"), ["albumKinds", "checkComplete", "writeTags"]);
    let dual = &all["typeSettings"]["anime"][0];
    assert_eq!(dual["choices"][1], json!({"value": "prefer", "label": "Prefer dual audio"}));
    assert_eq!((&dual["default"], &dual["setting"]), (&json!("any"), &Value::Null));
    let size = &all["typeSettings"]["movie"][1];
    assert_eq!(
        (&size["min"], &size["max"], &size["setting"]),
        (&json!(0), &json!(1000), &json!("releases.max_movie_gb"))
    );
    assert!(size.as_object().unwrap().contains_key("format"));
}

#[tokio::test]
async fn a_device_finds_itself_in_the_list() {
    let server = Server::start().await;
    let cookie = server.admin().await;
    server.person("max").await;
    let first = server.device(ADMIN.0, ADMIN.1).await;
    let second = server.device(ADMIN.0, ADMIN.1).await;
    server.device("max", "another made-up password").await;
    let current = |all: &Value| -> Vec<i64> {
        let all = all["devices"].as_array().unwrap();
        all.iter().filter(|d| d["current"] == true).map(|d| d["id"].as_i64().unwrap()).collect()
    };
    let (_, a) = server.with_token(&first, "GET", "/auth/devices", &json!({})).await;
    let (_, b) = server.with_token(&second, "GET", "/auth/devices", &json!({})).await;
    assert_eq!((current(&a).len(), current(&b).len(), a["devices"].as_array().unwrap().len()), (1, 1, 3));
    assert!(current(&a)[0] < current(&b)[0]);
    // A browser is not one of them.
    assert_eq!(current(&server.get(&cookie, "/auth/devices").await), [0i64; 0]);
}

#[tokio::test]
async fn a_download_that_is_over_is_not_stopped_any_more() {
    let server = Server::start().await;
    server.admin().await;
    server.child("sam").await;
    let token = server.device(ADMIN.0, ADMIN.1).await;
    let id = {
        let conn = server.db.write();
        conn.execute(
            "INSERT INTO download (item_id, protocol, name, state, total_bytes, done_bytes, created_at)
             VALUES (1, 'usenet', 'A.Made.Up.Film', 'imported', 1, 1, 1)",
            [],
        )
        .unwrap();
        conn.last_insert_rowid()
    };
    // The list on the phone is older than the import.
    let (status, why) = server.with_token(&token, "POST", &format!("/downloads/{id}/cancel"), &json!({})).await;
    assert_eq!((status, &why["error"]["message"]), (400, &json!("That download is over already.")));
    let (state, item): (String, String) = server
        .db
        .read()
        .unwrap()
        .query_row("SELECT d.state, i.state FROM download d JOIN item i ON i.id = d.item_id", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!((state.as_str(), item.as_str()), ("imported", "on_disk"));
}

#[tokio::test]
async fn no_answer_holds_a_key_a_password_or_a_token_that_was_saved() {
    let server = Server::start().await;
    server.admin().await;
    server.child("sam").await;
    let person = server.person("max").await;
    for def in ar_db::settings::definitions().iter().filter(|def| def.kind == ar_db::SettingKind::Secret) {
        server.settings.set(def.key, json!(format!("hush-setting-{}", def.key))).unwrap();
    }
    for key in ["network.proxy_url", "indexers.flaresolverr_url"] {
        server.settings.set(key, json!("http://sample:hush-login-6@127.0.0.1:1")).unwrap();
    }
    server
        .db
        .write()
        .execute_batch(
            "INSERT INTO indexer (id, name, kind, url, api_key, created_at)
             VALUES (1, 'An indexer', 'newznab', 'http://sample:hush-login-1@127.0.0.1:1', 'hush-indexer', 1);
             INSERT INTO usenet_server (id, name, host, port, username, password, created_at)
             VALUES (1, 'A news server', '127.0.0.1', 1, 'sample', 'hush-news', 1);
             INSERT INTO media_server (id, kind, name, url, token, created_at)
             VALUES (1, 'jellyfin', 'A media server', 'http://sample:hush-login-2@127.0.0.1:1', 'hush-media-server', 1);
             INSERT INTO linked_account (user_id, media_server_id, server_user_id, token)
             SELECT min(id), 1, 'u1', 'hush-linked' FROM user;
             INSERT INTO import_source (id, kind, name, url, api_key, created_at)
             VALUES (1, 'radarr', 'An app', 'http://sample:hush-login-3@127.0.0.1:1', 'hush-app', 1);
             INSERT INTO notification (id, name, kind, url, created_at)
             VALUES (1, 'A place', 'discord', 'http://sample:hush-login-4@127.0.0.1:1/hush-place', 1);
             UPDATE user SET notify_url = 'http://hush-login-5@127.0.0.1:1/hush-own-place';
             INSERT INTO release (id, item_id, indexer_id, protocol, title, guid, download_url, found_at)
             VALUES (1, 1, 1, 'torrent', 'A.Made.Up.Film', 'g1', 'http://127.0.0.1:1/get?key=hush-release', 1);
             INSERT INTO download (id, item_id, release_id, protocol, name, state, created_at)
             VALUES (1, 1, 1, 'torrent', 'A.Made.Up.Film', 'failed', 1);",
        )
        .unwrap();
    let token = server.device(ADMIN.0, ADMIN.1).await;
    let (mut told, mut answered) = (Vec::new(), 0);
    for path in paths() {
        // Both go on for ever, or are the database itself.
        if path == "/events" || path.starts_with("/backups/") {
            continue;
        }
        let real: Vec<&str> = path.split('/').map(|part| if part.starts_with('{') { "1" } else { part }).collect();
        for cookie in ["", person.as_str()] {
            let url = format!("{}/api/v1{}", server.base, real.join("/"));
            let request = if cookie.is_empty() {
                server.http.get(url).bearer_auth(&token)
            } else {
                server.http.get(url).header("cookie", cookie)
            };
            let answer = request.send().await.unwrap();
            answered += usize::from(answer.status().is_success());
            let text = String::from_utf8_lossy(&answer.bytes().await.unwrap()).into_owned();
            let who = if cookie.is_empty() { "admin" } else { "person" };
            told.extend(
                text.match_indices("hush-")
                    .map(|(at, _)| format!("{who} {path}: {}", text[at..].chars().take(30).collect::<String>())),
            );
        }
    }
    // The takeover says why an app or a player does not answer: with a list, a Go that is paused, and a title that is held.
    server
        .db
        .write()
        .execute_batch(
            "INSERT INTO library (id, name, kind, folder, retention, quality_profile_id, created_at)
                 SELECT 70, 'Made up', 'movie', 'Made up', 'keep', min(id), 1 FROM quality_profile;
             INSERT INTO title (id, kind, library_id, name, sort_name, added_at) VALUES (70, 'movie', 70, 'Made Up Film', 'x', 1);
             INSERT INTO item (id, title_id, kind, state, state_changed_at) VALUES (70, 70, 'movie', 'on_disk', 1);
             INSERT INTO media_file (item_id, library_id, path, size_bytes, added_at) VALUES (70, 70, 'x.mkv', 1, 1);
             INSERT INTO hands_off_title (title_id, at) VALUES (70, 1);
             INSERT INTO hands_off_library (library_id, at) VALUES (70, 1);
             INSERT INTO takeover_run (id, state, sources, created_at, finished_at) VALUES (70, 'done', '{\"apps\": [1], \"servers\": [1]}', 1, 2);",
        )
        .unwrap();
    let data_dir = server.db.path().parent().unwrap().to_path_buf();
    let lists = ar_takeover::list::Lists::new(server.db.clone());
    let list = lists.begin(1, &Default::default()).unwrap().id;
    let made =
        ar_takeover::list::ListMaker::new(server.db.clone(), &data_dir, &data_dir.join("media")).work(list).await;
    assert_eq!(made.unwrap().state, "ready");
    server
        .db
        .write()
        .execute_batch(&format!(
            "INSERT INTO takeover_go (id, list_id, user_id, state, created_at) VALUES (70, {list}, 1, 'paused', 1);
             INSERT INTO takeover_go_title (go_id, title_id, library_id, title, state, why, changed_at)
                 VALUES (70, 70, 70, 'Made Up Film', 'held', 'Because.', 1);"
        ))
        .unwrap();
    let mut why = String::new();
    for (method, path, body) in [
        ("GET", "/takeover".to_string(), json!({})),
        ("GET", "/takeover-list".to_string(), json!({})),
        ("GET", format!("/takeover-list/{list}/titles"), json!({})),
        ("GET", format!("/takeover-list/{list}/titles/70"), json!({})),
        ("GET", format!("/takeover-list/{list}/titles/70/beside"), json!({})),
        ("GET", "/takeover-go".to_string(), json!({})),
        ("GET", format!("/takeover-go/check?listId={list}"), json!({})),
        ("GET", "/takeover-go/players".to_string(), json!({})),
        ("GET", "/takeover-go/70/titles".to_string(), json!({})),
        ("POST", "/takeover-go".to_string(), json!({"listId": list})),
        ("POST", "/takeover-go/70/resume".to_string(), json!({})),
        ("POST", "/takeover-go/70/stop".to_string(), json!({})),
        ("GET", "/takeover-done".to_string(), json!({})),
        ("POST", "/takeover-done/may-stay".to_string(), json!({})),
    ] {
        let (status, answer) = server.with_token(&token, method, &path, &body).await;
        let text = answer.to_string();
        assert!(status == 200 || method == "POST" && status == 400, "{method} {path} {status}: {text}");
        if text.contains("hush") {
            told.push(format!("{method} {path}: {text}"));
        }
        why.push_str(&text);
    }
    assert!(why.contains("An app") && why.contains("A media server"), "both were asked: {why}");
    assert!(told.is_empty(), "{told:#?}");
    assert!(answered > 80, "{answered}");
}

#[tokio::test]
async fn a_password_in_an_address_is_hidden_kept_and_sent_to_no_other_host() {
    let server = Server::start().await;
    server.admin().await;
    let token = server.device(ADMIN.0, ADMIN.1).await;
    const WHOLE: &str = "http://sample:hush@127.0.0.1:1";
    const SHOWN: &str = "http://sample:********@127.0.0.1:1";
    const ELSEWHERE: [&str; 3] = [
        "http://sample:********@127.0.0.1:2",
        "http://sample:********@localhost:1",
        "https://sample:********@127.0.0.1:1",
    ];
    server
        .db
        .write()
        .execute_batch(&format!(
            "INSERT INTO indexer (id, name, kind, url, api_key, created_at) VALUES (1, 'One', 'newznab', '{WHOLE}', 'k', 1);
             INSERT INTO media_server (id, kind, name, url, token, created_at) VALUES (1, 'jellyfin', 'One', '{WHOLE}', 'k', 1);
             INSERT INTO import_source (id, kind, name, url, api_key, created_at) VALUES (1, 'radarr', 'One', '{WHOLE}', 'k', 1);"
        ))
        .unwrap();
    for (path, list, table) in [
        ("/indexers", "indexers", "indexer"),
        ("/media-servers", "mediaServers", "media_server"),
        ("/import/sources", "sources", "import_source"),
    ] {
        let saved = || -> String {
            let conn = server.db.read().unwrap();
            conn.query_row(&format!("SELECT url FROM {table}"), [], |r| r.get(0)).unwrap()
        };
        let (_, all) = server.with_token(&token, "GET", path, &json!({})).await;
        assert_eq!(all[list][0]["url"], SHOWN, "{path}: {all}");
        // The form as it was opened, with another name.
        let form =
            |url: &str, key: &str| json!({"name": "Two", "url": url, "apiKey": key, "token": key, "enabled": true});
        let one = format!("{path}/1");
        let (status, answer) = server.with_token(&token, "PUT", &one, &form(SHOWN, "")).await;
        assert_eq!((status, saved().as_str()), (200, WHOLE), "{path}: {answer}");
        assert!(answer.to_string().contains("********") && !answer.to_string().contains("hush"), "{answer}");
        for url in ELSEWHERE {
            // Also when the key beside it is typed anew: that is another secret.
            let (status, answer) = server.with_token(&token, "PUT", &one, &form(url, "a new key")).await;
            assert_eq!(status, 400, "{path} {url}: {answer}");
            assert!(answer["error"]["message"].as_str().unwrap().contains("password in the address"), "{answer}");
            assert_eq!(saved(), WHOLE);
        }
    }
    // Trying an indexer before it is saved goes by the same rule.
    for url in ELSEWHERE {
        let body = json!({"name": "One", "url": url, "apiKey": "a new key", "indexerId": 1});
        let (status, answer) = server.with_token(&token, "POST", "/indexers/test", &body).await;
        assert_eq!(status, 400, "{answer}");
    }
    // One with the password typed is saved as it is.
    let body = json!({"name": "Two", "url": "http://sample:hush2@127.0.0.1:2", "apiKey": "k", "enabled": true});
    let (status, answer) = server.with_token(&token, "PUT", "/indexers/1", &body).await;
    assert_eq!((status, &answer["indexer"]["url"]), (200, &json!("http://sample:********@127.0.0.1:2")));

    // The settings that describe themselves: whatever says it is an address.
    let (_, all) = server.with_token(&token, "GET", "/settings", &json!({})).await;
    let addresses: Vec<String> = all["settings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["format"] == "address")
        .map(|s| s["key"].as_str().unwrap().to_string())
        .collect();
    assert!(addresses.iter().any(|key| key == "network.proxy_url"), "{addresses:?}");
    for key in &addresses {
        let path = format!("/settings/{key}");
        let put = async |value: &str| server.with_token(&token, "PUT", &path, &json!({"value": value})).await;
        let of = |all: &Value| {
            all["settings"].as_array().unwrap().iter().find(|s| s["key"] == **key).unwrap()["value"].clone()
        };
        let (status, now) = put(WHOLE).await;
        assert_eq!((status, of(&now)), (200, json!(SHOWN)));
        let (status, now) = put(SHOWN).await;
        assert_eq!((status, of(&now), server.settings.get_text(key).as_str()), (200, json!(SHOWN), WHOLE));
        for url in ELSEWHERE {
            let (status, why) = put(url).await;
            assert_eq!(status, 400, "{why}");
            assert_eq!(server.settings.get_text(key), WHOLE);
        }
        let (status, now) = put("").await;
        assert_eq!((status, of(&now)), (200, json!("")));
    }
}
