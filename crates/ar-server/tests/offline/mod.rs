//! Downloads for devices, with a made-up ffmpeg: a few lines of shell the test writes, which note
//! each run and then do what the test wants.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use super::*;

/// A server with a series of episodes in the library, and somebody signed in on a phone.
struct Home {
    server: Server,
    admin: String,
    token: String,
    title: i64,
    episodes: Vec<i64>,
    library: i64,
    root: PathBuf,
    dir: PathBuf,
}

/// A phone that plays MP4 only, so that an MKV has to be prepared.
fn phone() -> Value {
    json!({
        "containers": ["mp4"],
        "video": [{"codec": "h264", "bitDepth": [8]}],
        "audio": [{"codec": "aac", "maxChannels": 2}],
        "subtitles": {"text": ["webvtt"], "styled": [], "image": []},
        "maxBitrate": 0
    })
}

impl Home {
    async fn new(episodes: i64) -> Home {
        let server = Server::start().await;
        let admin = server.admin().await;
        server.person("sam").await;
        let token = Self::sign_in(&server, "Sam's phone").await;
        server.put(&admin, "/settings/streaming.enabled", json!({"value": true})).await;
        let lib = server.catalog.create_library("Series", "series", "keep", 2).unwrap();
        let root = server.catalog.library_path(&lib);
        let dir = server.db.path().parent().unwrap().to_path_buf();
        let title = {
            let conn = server.db.write();
            conn.execute(
                "INSERT INTO title (kind, library_id, name, sort_name, status, added_at)
                 VALUES ('series', ?1, 'Horizon', 'Horizon', 'Ended', 100)",
                [lib.id],
            )
            .unwrap();
            conn.last_insert_rowid()
        };
        let mut home = Home { server, admin, token, title, episodes: Vec::new(), library: lib.id, root, dir };
        for n in 1..=episodes {
            home.add_episode(n);
        }
        home.ffmpeg("exit 1");
        home
    }

    async fn sign_in(server: &Server, device: &str) -> String {
        let body = json!({"username": "sam", "password": "another made-up password", "name": device});
        server.call("", "POST", "/auth/devices", body).await.1["token"].as_str().unwrap().to_string()
    }

    fn add_episode(&mut self, n: i64) {
        let item = {
            let conn = self.server.db.write();
            conn.execute(
                "INSERT INTO item (title_id, kind, season_number, episode_number, name, air_date, state, state_changed_at)
                 VALUES (?1, 'episode', 1, ?2, ?3, '2024-01-01', 'on_disk', 100)",
                ar_db::rusqlite::params![self.title, n, format!("Part {n}")],
            )
            .unwrap();
            conn.last_insert_rowid()
        };
        self.episodes.push(item);
        self.add_file(item, &format!("Horizon/E{n}.mkv"), 200);
    }

    /// A made-up MKV of an item, with what ffprobe would say about it already stored.
    fn add_file(&self, item: i64, name: &str, added_at: i64) {
        let path = self.root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, vec![7u8; 4096]).unwrap();
        let stamp = ar_stream::facts::file_stamp(&path).unwrap();
        use ar_stream::facts::{MediaFacts, Stream};
        let facts = MediaFacts {
            container: "matroska,webm".into(),
            duration: 1200.0,
            start_time: 0.0,
            bit_rate: Some(2_000_000),
            streams: vec![
                Stream {
                    index: 0,
                    kind: "video".into(),
                    codec: "h264".into(),
                    width: Some(1920),
                    height: Some(1080),
                    bit_depth: Some(8),
                    default: true,
                    ..Default::default()
                },
                Stream {
                    index: 1,
                    kind: "audio".into(),
                    codec: "aac".into(),
                    channels: Some(2),
                    default: true,
                    ..Default::default()
                },
            ],
            chapters: vec![],
            begin_in: None,
        };
        let conn = self.server.db.write();
        conn.execute(
            "INSERT INTO media_file (item_id, library_id, path, size_bytes, added_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            ar_db::rusqlite::params![item, self.library, name, stamp.0, added_at],
        )
        .unwrap();
        let file = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO media_facts (media_file_id, size_bytes, modified_at, read_at, facts, keyframes_from)
             VALUES (?1, ?2, ?3, 200, ?4, 'none')",
            ar_db::rusqlite::params![file, stamp.0, stamp.1, serde_json::to_string(&facts).unwrap()],
        )
        .unwrap();
    }

    /// What ffmpeg does from now on; `$out` is the file it is to make.
    fn ffmpeg(&self, what: &str) {
        let path = self.dir.join("made-up-ffmpeg");
        let runs = self.dir.join("runs");
        let text = format!("#!/bin/sh\necho run >> '{}'\nfor out; do :; done\n{what}\n", runs.display());
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        self.server.settings.set("streaming.ffmpeg_path", json!(path.to_string_lossy())).unwrap();
    }

    fn runs(&self) -> usize {
        std::fs::read_to_string(self.dir.join("runs")).unwrap_or_default().lines().count()
    }

    async fn ask(&self, method: &str, path: &str, body: Value) -> (u16, Value) {
        self.ask_as(&self.token, method, path, body).await
    }

    async fn ask_as(&self, token: &str, method: &str, path: &str, body: Value) -> (u16, Value) {
        let url = format!("{}/api/v1{path}", self.server.base);
        let request = self.server.http.request(method.parse().unwrap(), url).bearer_auth(token).json(&body);
        let answer = request.send().await.unwrap();
        (answer.status().as_u16(), answer.json().await.unwrap_or(Value::Null))
    }

    /// The phone asks for downloads, in the words of the request.
    async fn want(&self, mut body: Value) -> Value {
        body["titleId"] = json!(self.title);
        body["profile"] = phone();
        let (status, answer) = self.ask("POST", "/play/downloads", body).await;
        assert_eq!(status, 200, "{answer}");
        answer
    }

    /// The phone's list, as it asks for it every few seconds.
    async fn list(&self) -> Vec<Value> {
        self.ask("GET", "/play/downloads", json!({})).await.1["downloads"].as_array().unwrap().clone()
    }

    async fn items(&self) -> Vec<i64> {
        self.list().await.iter().map(|d| d["itemId"].as_i64().unwrap()).collect()
    }

    /// The server looks at what is to be prepared.
    async fn prepare(&self) -> ar_stream::offline_queue::Prepared {
        ar_server::offline_routes::prepare(&self.server.db, &self.server.streaming, None, |_, _| {}).await.unwrap()
    }

    fn sql(&self, sql: &str) {
        self.server.db.write().execute_batch(sql).unwrap();
    }
}

/// The prepared files on the disk, unfinished ones too.
fn prepared(home: &Home) -> usize {
    std::fs::read_dir(home.server.streaming.offline_dir()).into_iter().flatten().count()
}

/// Let the prepared files be some minutes old: new ones are never removed.
fn age(home: &Home) {
    for file in std::fs::read_dir(home.server.streaming.offline_dir()).unwrap().flatten() {
        let then = std::time::SystemTime::now() - std::time::Duration::from_secs(600);
        std::fs::File::options().write(true).open(file.path()).unwrap().set_modified(then).unwrap();
    }
}

const MAKES: &str = "echo a prepared film > \"$out\"";

#[tokio::test]
async fn a_download_that_cannot_be_prepared_is_tried_a_few_times_and_then_given_up() {
    let home = Home::new(1).await;
    home.want(json!({"scope": "season", "seasonNumber": 1})).await;
    let pauses = [300, 1800, 7200];
    for (n, pause) in pauses.iter().enumerate() {
        home.prepare().await;
        assert_eq!(home.runs(), n + 1);
        // The phone asks every few seconds: nothing starts again before the pause is over.
        for _ in 0..3 {
            let one = home.list().await.remove(0);
            assert_eq!((one["state"].as_str(), one["attempts"].as_i64()), (Some("preparing"), Some(n as i64 + 1)));
            assert_eq!(one["error"], "The server could not convert this file.");
            let left = one["retryAt"].as_i64().unwrap() - ar_db::now();
            assert!((pause - 5..=*pause).contains(&left), "{left}");
            home.prepare().await;
        }
        assert_eq!(home.runs(), n + 1);
        home.sql("UPDATE offline_download SET retry_at = 1");
    }
    home.prepare().await;
    for _ in 0..3 {
        let one = home.list().await.remove(0);
        assert_eq!((one["state"].as_str(), one["retryAt"].is_null()), (Some("failed"), true), "{one}");
        assert_eq!(one["error"], "The server could not convert this file.");
        home.prepare().await;
    }
    assert_eq!(home.runs(), 4);

    // The web app shows it, and starts it again from there; so does asking for it on the phone.
    home.ffmpeg(MAKES);
    let all = home.ask("GET", "/play/downloads/devices", json!({})).await.1;
    assert_eq!(
        (&all["downloads"][0]["deviceName"], &all["downloads"][0]["state"]),
        (&json!("Sam's phone"), &json!("failed"))
    );
    let id = all["downloads"][0]["id"].as_i64().unwrap();
    assert_eq!(home.ask("POST", &format!("/play/downloads/{id}/retry"), json!({})).await.0, 200);
    home.prepare().await;
    let one = home.list().await.remove(0);
    assert_eq!(
        (one["state"].as_str(), one["attempts"].as_i64(), one["error"].is_null()),
        (Some("ready"), Some(0), true)
    );
}

#[tokio::test]
async fn what_was_given_up_starts_again_when_asked_for_or_when_the_item_has_another_file() {
    let home = Home::new(1).await;
    let asked = json!({"scope": "episode", "itemId": home.episodes[0]});
    home.want(asked.clone()).await;
    let given_up = "UPDATE offline_download SET state = 'failed', attempts = 4, error = 'no', updated_at = 1000";
    home.sql(given_up);
    assert_eq!(home.list().await[0]["state"], "failed");
    let again = home.want(asked).await;
    assert_eq!((&again["downloads"][0]["state"], &again["downloads"][0]["attempts"]), (&json!("preparing"), &json!(0)));

    home.sql(given_up);
    home.add_file(home.episodes[0], "Horizon/E1 better.mkv", 2000);
    assert_eq!(home.list().await[0]["state"], "preparing");

    // Somebody else's download is not there for anybody else.
    let id = home.list().await[0]["id"].as_i64().unwrap();
    let (status, _) = home.server.call(&home.admin, "POST", &format!("/play/downloads/{id}/retry"), json!({})).await;
    assert_eq!(status, 404);
}

#[tokio::test]
async fn prepared_files_have_a_limit_and_go_when_every_device_has_them() {
    let home = Home::new(2).await;
    home.server.settings.set("streaming.offline_gb", json!(1)).unwrap();
    // Two gigabytes, of which the disk keeps nothing.
    home.ffmpeg("dd if=/dev/zero of=\"$out\" bs=1 count=0 seek=2147483648 2>/dev/null");
    let tablet = Home::sign_in(&home.server, "Sam's tablet").await;
    let one = json!({"titleId": home.title, "scope": "episode", "itemId": home.episodes[0], "profile": phone()});
    assert_eq!(home.ask_as(&tablet, "POST", "/play/downloads", one).await.0, 200);
    home.want(json!({"scope": "season", "seasonNumber": 1})).await;

    // The first is larger than the limit, and made: there is nothing else. The second waits, however
    // often the phone asks, and that is not a failure.
    home.prepare().await;
    for _ in 0..3 {
        let list = home.list().await;
        assert_eq!((&list[0]["state"], &list[1]["state"]), (&json!("ready"), &json!("preparing")));
        assert_eq!((&list[1]["waitingFor"], &list[1]["attempts"]), (&json!("space"), &json!(0)), "{}", list[1]);
        home.prepare().await;
    }
    assert_eq!((home.runs(), prepared(&home)), (1, 1));

    // One device has it, the other not yet: it stays. Then it goes, and the second has its turn.
    age(&home);
    let id = home.list().await[0]["id"].as_i64().unwrap();
    home.ask("POST", &format!("/play/downloads/{id}/complete"), json!({})).await;
    home.server.streaming.prune_offline_cache();
    assert_eq!(prepared(&home), 1);
    let other =
        home.ask_as(&tablet, "GET", "/play/downloads", json!({})).await.1["downloads"][0]["id"].as_i64().unwrap();
    home.ask_as(&tablet, "POST", &format!("/play/downloads/{other}/complete"), json!({})).await;
    home.server.streaming.prune_offline_cache();
    assert_eq!(prepared(&home), 0);
    home.prepare().await;
    let list = home.list().await;
    assert_eq!((&list[1]["state"], &list[1]["waitingFor"]), (&json!("ready"), &Value::Null));

    // Without the rule nobody wants it.
    let rules = home.ask("GET", "/play/downloads", json!({})).await.1["rules"].clone();
    home.ask("DELETE", &format!("/play/downloads/rules/{}", rules[0]["id"]), json!({})).await;
    age(&home);
    home.server.streaming.prune_offline_cache();
    assert_eq!(prepared(&home), 0);
}

#[tokio::test]
async fn a_prepared_file_nobody_fetches_goes_after_some_days_and_is_made_again_when_asked_for() {
    let home = Home::new(1).await;
    home.ffmpeg(MAKES);
    home.want(json!({"scope": "season", "seasonNumber": 1})).await;
    home.prepare().await;
    age(&home);
    home.sql("UPDATE offline_download SET ready_at = ready_at - 6 * 86400");
    home.server.streaming.prune_offline_cache();
    assert_eq!(prepared(&home), 1);
    // The device fetches some of it: the days start again.
    let url = home.list().await[0]["urls"]["file"].as_str().unwrap().to_string();
    let answer = home.server.http.get(format!("{}{url}", home.server.base)).send().await.unwrap();
    assert_eq!(answer.text().await.unwrap(), "a prepared film\n");
    home.sql("UPDATE offline_download SET ready_at = ready_at - 6 * 86400");
    home.server.streaming.prune_offline_cache();
    assert_eq!(prepared(&home), 1);
    home.sql("UPDATE offline_download SET ready_at = ready_at - 2 * 86400");
    home.server.streaming.prune_offline_cache();
    assert_eq!(prepared(&home), 0);
    assert_eq!(home.list().await[0]["state"], "preparing");
    home.prepare().await;
    assert_eq!((home.list().await[0]["state"].as_str(), home.runs()), (Some("ready"), 2));
}

#[tokio::test]
async fn a_download_link_ends_with_the_right_to_see_the_film() {
    let home = Home::new(2).await;
    home.ffmpeg(MAKES);
    home.want(json!({"scope": "season", "seasonNumber": 1})).await;
    let first = "UPDATE offline_download SET state = CASE WHEN id = (SELECT min(id) FROM offline_download) THEN 'preparing' ELSE 'failed' END";
    home.sql(first);
    home.prepare().await;
    home.sql("UPDATE offline_download SET state = 'preparing', prepared_key = 'x' WHERE state = 'failed'");
    let url = format!("{}{}", home.server.base, home.list().await[0]["urls"]["file"].as_str().unwrap());
    let get = |url: String| {
        let http = home.server.http.clone();
        async move { http.get(url).send().await.unwrap().status().as_u16() }
    };
    let part = url.replace("/file", "/s/0.vtt");
    assert_eq!(get(url.clone()).await, 200);
    let sam: i64 = home
        .server
        .db
        .read()
        .unwrap()
        .query_row("SELECT id FROM user WHERE username = 'sam'", [], |r| r.get(0))
        .unwrap();

    // The library is taken away: no file, no subtitles, and nothing is prepared for them any more.
    let runs = home.runs();
    home.server.put(&home.admin, &format!("/users/{sam}"), json!({"allLibraries": false, "libraries": []})).await;
    assert_eq!((get(url.clone()).await, get(part.clone()).await), (404, 404));
    home.prepare().await;
    assert_eq!(home.runs(), runs);
    home.server.put(&home.admin, &format!("/users/{sam}"), json!({"allLibraries": true})).await;
    assert_eq!(get(url.clone()).await, 200);

    // The device is signed out, and the account switched off.
    home.sql(&format!("UPDATE user SET disabled = 1 WHERE id = {sam}"));
    assert_eq!(get(url.clone()).await, 401);
    home.sql(&format!("UPDATE user SET disabled = 0 WHERE id = {sam}; DELETE FROM device"));
    assert_eq!(get(url).await, 404);
}

#[tokio::test]
async fn a_transfer_that_runs_breaks_off_when_access_is_taken_away() {
    let home = Home::new(1).await;
    home.ffmpeg("dd if=/dev/zero of=\"$out\" bs=1 count=0 seek=1073741824 2>/dev/null");
    home.want(json!({"scope": "season", "seasonNumber": 1})).await;
    home.prepare().await;
    let url = format!("{}{}", home.server.base, home.list().await[0]["urls"]["file"].as_str().unwrap());
    let mut answer = home.server.http.get(url).send().await.unwrap();
    let item = home.episodes[0];
    assert!(answer.chunk().await.unwrap().is_some());
    assert!(home.server.streaming.has_active_session_for_item(item), "the file is held while it is sent");
    home.sql("UPDATE user SET all_libraries = 0 WHERE username = 'sam'");
    tokio::time::sleep(std::time::Duration::from_millis(2100)).await;
    let mut got = 0;
    let broke_off = loop {
        match answer.chunk().await {
            Ok(Some(piece)) => got += piece.len(),
            Ok(None) => break false,
            Err(_) => break true,
        }
    };
    assert!(broke_off && got < 1 << 29, "{got}");
    drop(answer);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert!(!home.server.streaming.has_active_session_for_item(item));
}

#[tokio::test]
async fn a_childs_link_ends_with_what_its_profile_allows() {
    let server = Server::start().await;
    let admin = server.admin().await;
    server.put(&admin, "/settings/streaming.enabled", json!({"value": true})).await;
    let (child, profile) = server.child("sam").await;
    let status = || async {
        server.http.get(format!("{}/stream/offline/link/file", server.base)).send().await.unwrap().status().as_u16()
    };
    // A download of the child with a file that is not there: 404 either way, so look at the state,
    // which is asked only of somebody who may have it.
    server
        .db
        .write()
        .execute_batch(&format!(
            "INSERT INTO offline_download (token, user_id, device_key, title_id, item_id, profile_json, state, created_at, updated_at)
             SELECT 'link', person_id, 'u:' || person_id, 1, 1, '{{}}', 'preparing', 1, 1 FROM profile WHERE id = {profile}"
        ))
        .unwrap();
    assert_eq!(status().await, 409);
    // "Try again" is for a child too, with its own downloads only.
    let retry = |id: i64| server.call(&child, "POST", format!("/play/downloads/{id}/retry").leak(), json!({}));
    assert_eq!((retry(1).await.0, retry(2).await.0), (200, 404));
    server.db.write().execute("UPDATE profile SET max_age = 0 WHERE id = ?1", [profile]).unwrap();
    assert_eq!(retry(1).await.0, 404);
    assert_eq!(status().await, 404, "too old for it now");
    let (_, list) = server.call(&child, "GET", "/play/downloads", json!({})).await;
    let withdrawn = &list["withdrawn"][0];
    assert_eq!((&withdrawn["reason"], &withdrawn["removeFromDevice"]), (&json!("age_limit"), &json!(true)), "{list}");
    server.db.write().execute("UPDATE profile SET max_age = 12 WHERE id = ?1", [profile]).unwrap();
    assert_eq!(status().await, 409);
    server.db.write().execute("UPDATE user SET disabled = 1 WHERE username = 'sam'", []).unwrap();
    assert_eq!(status().await, 401, "the account it is under");
}

#[tokio::test]
async fn an_old_mark_from_a_device_does_not_delete_what_was_done_after_it() {
    let home = Home::new(1).await;
    let (item, now) = (home.episodes[0], ar_db::now());
    let resume = |at: i64| {
        home.sql(&format!(
            "DELETE FROM play_position; INSERT INTO play_position (user_id, item_id, position, duration, updated_at)
             SELECT id, {item}, 300, 1200, {at} FROM user WHERE username = 'sam'"
        ))
    };
    let sync = |event: &str, watched: bool, at: i64| {
        let mark = json!({"eventId": event, "itemId": item, "watched": watched, "at": at});
        home.ask("POST", "/play/offline/sync", json!({"watched": [mark]}))
    };
    let place = || async {
        home.ask("GET", &format!("/play/positions/{item}"), json!({})).await.1["position"]["position"].as_f64()
    };
    // Marked on the plane an hour ago; watched some of it on the TV ten minutes ago; synced now.
    resume(now - 600);
    assert_eq!(sync("a", false, now - 3600).await.0, 200);
    assert_eq!(place().await, Some(300.0));
    assert_eq!(sync("b", true, now - 3600).await.0, 200);
    assert_eq!(place().await, Some(300.0));
    // The mark is the newer one: from the start again.
    assert_eq!(sync("c", false, now - 60).await.0, 200);
    assert_eq!(place().await, None);
}

#[tokio::test]
async fn an_episode_taken_off_the_device_stays_away_until_asked_for_again() {
    let home = Home::new(5).await;
    home.ffmpeg(MAKES);
    let e = home.episodes.clone();
    let remove = |item: i64| {
        let home = &home;
        async move {
            let one = home.list().await.into_iter().find(|d| d["itemId"] == item).unwrap();
            assert_eq!(home.ask("DELETE", &format!("/play/downloads/{}", one["id"]), json!({})).await.0, 204);
        }
    };
    let next_two = json!({"scope": "unwatched", "keepCount": 2});
    home.want(next_two.clone()).await;
    assert_eq!(home.items().await, [e[0], e[1]]);

    // Taken off by the person: the next one comes in its place, and it stays away.
    remove(e[0]).await;
    for _ in 0..3 {
        assert_eq!(home.items().await, [e[1], e[2]]);
    }

    // Watched and gone from the device, as the app does by itself: that is no wish to keep it away.
    let id = home.list().await[0]["id"].as_i64().unwrap();
    home.ask("POST", &format!("/play/downloads/{id}/complete"), json!({})).await;
    let mark = |watched: bool, n: i64| json!({"watched": [{"eventId": format!("m{n}"), "itemId": e[1], "watched": watched, "at": ar_db::now()}]});
    let synced = home.ask("POST", "/play/offline/sync", mark(true, 1)).await.1;
    assert_eq!(synced["downloads"][0]["removeFromDevice"], true);
    remove(e[1]).await;
    assert_eq!(home.items().await, [e[2], e[3]]);
    home.ask("POST", "/play/offline/sync", mark(false, 2)).await;
    assert_eq!(home.items().await, [e[2], e[1]], "not watched after all: it is among the next two again");

    // Asked for by itself, and by asking for the rule once more.
    let one = home.want(json!({"scope": "episode", "itemId": e[0]})).await;
    assert!(one["downloads"].as_array().unwrap().iter().any(|d| d["itemId"] == e[0]));
    remove(e[0]).await;
    assert!(!home.items().await.contains(&e[0]));
    home.want(next_two).await;
    assert!(home.items().await.contains(&e[0]));

    // A rule for the whole season does the same.
    let home = Home::new(3).await;
    let season = json!({"scope": "season", "seasonNumber": 1});
    home.want(season.clone()).await;
    let id = home.list().await[1]["id"].as_i64().unwrap();
    home.ask("DELETE", &format!("/play/downloads/{id}"), json!({})).await;
    assert_eq!(home.items().await, [home.episodes[0], home.episodes[2]]);
    home.want(season).await;
    assert_eq!(home.items().await.len(), 3);
}

/// A phone whose own player reads the file as it is: nothing has to be prepared for it.
fn reads_all() -> Value {
    let mut profile = phone();
    profile["containers"] = json!(["mp4", "mkv"]);
    profile
}

#[tokio::test]
async fn a_download_that_is_ready_leads_to_the_file_that_took_the_place_of_the_first() {
    let home = Home::new(1).await;
    let body = json!({"titleId": home.title, "itemId": home.episodes[0], "scope": "episode", "profile": reads_all()});
    let (status, answer) = home.ask("POST", "/play/downloads", body).await;
    assert_eq!((status, &answer["downloads"][0]["state"]), (200, &json!("ready")), "{answer}");
    // A better version comes before the phone has fetched this one.
    home.sql("UPDATE media_file SET deleted_at = 300");
    home.add_file(home.episodes[0], "Horizon/E1 better.mkv", 300);
    let download = home.list().await.remove(0);
    assert_eq!(download["state"], "ready");
    let url = format!("{}{}", home.server.base, download["urls"]["file"].as_str().unwrap());
    assert_eq!(home.server.http.get(url).send().await.unwrap().status(), 200);
}

#[tokio::test]
async fn a_try_that_fails_says_nothing_about_another_quality_asked_for_meanwhile() {
    let home = Home::new(1).await;
    home.ffmpeg("sleep 1; exit 1");
    let mut body = json!({"titleId": home.title, "itemId": home.episodes[0], "scope": "episode", "quality": "720p", "profile": reads_all()});
    assert_eq!(home.ask("POST", "/play/downloads", body.clone()).await.0, 200);
    let ask_again = async {
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        body["quality"] = json!("original");
        home.ask("POST", "/play/downloads", body).await
    };
    let (_, (_, answer)) = tokio::join!(home.prepare(), ask_again);
    assert_eq!(answer["downloads"][0]["state"], "ready", "{answer}");
    let download = home.list().await.remove(0);
    assert_eq!((&download["state"], &download["error"]), (&json!("ready"), &Value::Null), "{download}");
}

impl Home {
    /// A made-up version of an episode's file, as if a profile had made it.
    fn add_version(&self, item: i64) -> i64 {
        let conn = self.server.db.write();
        let (file, bytes): (i64, i64) = conn
            .query_row("SELECT id, size_bytes FROM media_file WHERE item_id = ?1", [item], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        let folder = format!(".alphareign-versions/{file}-1");
        let film = self.root.join(&folder).join("film.mp4");
        std::fs::create_dir_all(film.parent().unwrap()).unwrap();
        std::fs::write(&film, "a small version").unwrap();
        let styled = "[Script Info]\n[Events]\nFormat: Layer, Start, End, Style, Text\n";
        std::fs::write(film.with_file_name("s2.ass"), styled).unwrap();
        let stamp = ar_stream::facts::file_stamp(&film).unwrap();
        let stored = ar_stream::facts::load(&self.server.db, file).unwrap().unwrap().facts.unwrap();
        let mut facts = ar_stream::facts::MediaFacts { container: "mov,mp4".into(), ..stored };
        facts.streams.push(ar_stream::facts::Stream {
            index: 1002,
            kind: "subtitle".into(),
            codec: "ass".into(),
            filename: Some("s2.ass".into()),
            source_index: Some(2),
            ..Default::default()
        });
        conn.execute(
            "INSERT INTO media_version (media_file_id, item_id, library_id, profile_id, name, state, folder, source_bytes,
                                        size_bytes, modified_at, facts, created_at, updated_at)
             VALUES (?1, ?2, ?3, 1, 'For iPhone, iPad and Mac', 'ready', ?4, ?5, ?6, ?7, ?8, 1, 1)",
            ar_db::rusqlite::params![
                file,
                item,
                self.library,
                folder,
                bytes,
                stamp.0,
                stamp.1,
                serde_json::to_string(&facts).unwrap()
            ],
        )
        .unwrap();
        conn.last_insert_rowid()
    }
}

#[tokio::test]
async fn a_download_is_the_kept_version_when_the_device_plays_it_as_it_is() {
    let home = Home::new(2).await;
    home.ffmpeg(MAKES);
    let (first, second) = (home.episodes[0], home.episodes[1]);
    let version = home.add_version(first);
    let both = json!({"scope": "season", "seasonNumber": 1});
    home.want(both).await;
    let list = home.list().await;
    let of = |list: &[Value], item: i64| list.iter().find(|d| d["itemId"] == item).unwrap().clone();
    let (a, b) = (of(&list, first), of(&list, second));
    assert_eq!((&a["state"], &a["versionId"], &a["method"]), (&json!("ready"), &json!(version), &json!("direct")));
    assert_eq!((&b["state"], &b["versionId"]), (&json!("preparing"), &json!(0)));

    let fetch = async |path: &Value| {
        let url = format!("{}{}", home.server.base, path.as_str().unwrap());
        home.server.http.get(url).send().await.unwrap().text().await.unwrap()
    };
    assert_eq!(fetch(&a["urls"]["file"]).await, "a small version");
    let styled = &a["urls"]["subtitles"][0];
    assert_eq!((&styled["index"], &styled["format"]), (&json!(1002), &json!("ass")));

    // The person chooses the original, and then the version again.
    let choose = |version: i64| json!({"itemId": first, "versionId": version});
    home.want(choose(0)).await;
    let a = of(&home.list().await, first);
    assert_eq!((&a["state"], &a["versionId"]), (&json!("preparing"), &json!(0)));
    home.want(choose(version)).await;
    assert_eq!(of(&home.list().await, first)["versionId"], version);

    // It is removed: the download becomes something else, and does not lead nowhere.
    let (status, _) = home.server.call(&home.admin, "DELETE", &format!("/versions/{version}"), json!({})).await;
    assert_eq!(status, 200);
    let a = of(&home.list().await, first);
    assert_eq!((&a["state"], &a["versionId"]), (&json!("preparing"), &json!(0)));
    assert!(home.root.join("Horizon/E1.mkv").is_file(), "the original stays");
}

#[tokio::test]
async fn a_browser_gets_no_version_for_keeps_that_it_could_not_play() {
    let home = Home::new(2).await;
    home.ffmpeg(MAKES);
    let (first, second) = (home.episodes[0], home.episodes[1]);
    let version = home.add_version(first);
    let login = json!({"username": "sam", "password": "another made-up password"});
    let answer = home.server.http.post(format!("{}/api/v1/auth/login", home.server.base)).json(&login).send().await;
    let cookie = answer.unwrap().headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_string();
    let ask = async |browser: &str, method: &str, path: &str, body: Value| -> Value {
        let url = format!("{}/api/v1{path}", home.server.base);
        let request = home.server.http.request(method.parse().unwrap(), url).header("cookie", &cookie);
        let answer =
            request.header("user-agent", format!("{browser}/1.0 (Mac OS X)")).json(&body).send().await.unwrap();
        assert_eq!(answer.status(), 200, "{method} {path}");
        answer.json().await.unwrap()
    };
    // Chrome plays the version, and it fails.
    let start = |previous: Value| json!({"itemId": first, "profile": phone(), "previous": previous});
    let session = ask("Chrome", "POST", "/play/sessions", start(Value::Null)).await;
    assert_eq!(session["versionId"], version, "{session}");
    let previous = json!({"sessionId": session["sessionId"], "failed": "decode"});
    ask("Chrome", "POST", "/play/sessions", start(previous)).await;
    for (browser, gets) in [("Chrome", 0), ("Firefox", version)] {
        let answer = ask(browser, "POST", "/play/downloads", json!({"itemId": first, "profile": phone()})).await;
        let list = answer["downloads"].as_array().unwrap();
        assert_eq!((list.len(), &list[0]["versionId"]), (1, &json!(gets)), "{browser}: each browser has its own");
    }
    // What was kept while all browsers were one is not lost: the first that asks gets it.
    let keys = "UPDATE offline_download SET device_key = 'u:' || user_id, item_id =";
    home.sql(&format!("{keys} {second} WHERE device_key LIKE '%Firefox%'"));
    let count = async |browser: &str| {
        ask(browser, "GET", "/play/downloads", json!({})).await["downloads"].as_array().unwrap().len()
    };
    assert_eq!((count("Chrome").await, count("Firefox").await, count("Chrome").await), (2, 0, 2));
}

#[tokio::test]
async fn a_device_is_told_what_it_may_choose_from() {
    let home = Home::new(1).await;
    let item = home.episodes[0];
    let version = home.add_version(item);
    let (_, list) = home.ask("GET", &format!("/play/items/{item}/versions"), json!({})).await;
    let list = list["versions"].as_array().unwrap();
    let ids: Vec<_> = list.iter().map(|v| (v["versionId"].as_i64().unwrap(), v["name"].as_str())).collect();
    assert_eq!(ids, [(0, None), (version, Some("For iPhone, iPad and Mac"))]);
    let start = json!({"itemId": item, "profile": phone()});
    let (status, started) = home.ask("POST", "/play/sessions", start.clone()).await;
    assert_eq!(status, 200, "{started}");
    assert_eq!((&started["versionId"], &started["method"]), (&json!(version), &json!("direct")));
    assert_eq!(started["versions"].as_array().unwrap().len(), 2);
    let (_, now) = home.server.call(&home.admin, "GET", "/play/sessions", json!({})).await;
    assert_eq!(now["sessions"][0]["versionId"], version);
    assert!(now["sessions"][0]["mediaFileId"].as_i64().unwrap() > 0);
    // Not while somebody watches it.
    let (status, why) = home.server.call(&home.admin, "DELETE", &format!("/versions/{version}"), json!({})).await;
    assert_eq!(status, 400, "{why}");
}

#[tokio::test]
async fn what_plays_on_a_device_ends_when_an_admin_signs_it_out() {
    let home = Home::new(1).await;
    let item = home.episodes[0];
    home.add_version(item);
    let (status, started) = home.ask("POST", "/play/sessions", json!({"itemId": item, "profile": phone()})).await;
    assert_eq!(status, 200, "{started}");
    let playing = async || {
        home.server.call(&home.admin, "GET", "/play/sessions", json!({})).await.1["sessions"].as_array().unwrap().len()
    };
    assert_eq!(playing().await, 1);
    // Another device of the same person changes nothing for this one.
    Home::sign_in(&home.server, "Another").await;
    let other = home.number("SELECT max(id) FROM device");
    assert_eq!(home.server.call(&home.admin, "DELETE", &format!("/auth/devices/{other}"), json!({})).await.0, 200);
    assert_eq!(playing().await, 1);
    let this = home.number("SELECT id FROM device");
    assert_eq!(home.server.call(&home.admin, "DELETE", &format!("/auth/devices/{this}"), json!({})).await.0, 200);
    assert_eq!(playing().await, 0);
}

#[tokio::test]
async fn the_end_of_a_play_does_not_store_the_position_again_after_the_state_ended() {
    let home = Home::new(1).await;
    let start = json!({"itemId": home.episodes[0], "profile": phone()});
    for (state, kept) in [("ended", 40), ("playing", 30)] {
        let (_, started) = home.ask("POST", "/play/sessions", start.clone()).await;
        let session = format!("/play/sessions/{}", started["sessionId"].as_str().unwrap());
        let report = json!({"position": 40.0, "state": state});
        let (status, answer) = home.ask("POST", &format!("{session}/progress"), report).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(home.ask("DELETE", &format!("{session}?position=30"), json!({})).await.0, 204);
        assert_eq!(home.number("SELECT CAST(position AS INTEGER) FROM play_position"), kept, "{state}");
    }
}

impl Home {
    fn number(&self, sql: &str) -> i64 {
        self.server.db.read().unwrap().query_row(sql, [], |r| r.get(0)).unwrap()
    }

    /// The whole answer of the phone's list.
    async fn all(&self) -> Value {
        self.ask("GET", "/play/downloads", json!({})).await.1
    }

    /// What the phone is told it lost, as (item, reason, delete the file).
    async fn withdrawn(&self) -> Vec<(i64, String, bool)> {
        let all = self.all().await;
        let of = |w: &Value| {
            let reason = w["reason"].as_str().unwrap().to_string();
            (w["itemId"].as_i64().unwrap(), reason, w["removeFromDevice"].as_bool().unwrap())
        };
        all["withdrawn"].as_array().unwrap().iter().map(of).collect()
    }

    async fn libraries(&self, body: Value) {
        let sam = self.number("SELECT id FROM user WHERE username = 'sam'");
        self.server.put(&self.admin, &format!("/users/{sam}"), body).await;
    }
}

#[tokio::test]
async fn only_who_chooses_the_original_gets_it() {
    // An app before this one sends the quality it shows first, for every scope.
    for body in [
        json!({"scope": "season", "seasonNumber": 1, "quality": "original"}),
        json!({"scope": "unwatched", "keepCount": 2, "quality": "original"}),
        json!({"scope": "season", "seasonNumber": 1}),
    ] {
        let mut home = Home::new(1).await;
        home.ffmpeg(MAKES);
        let first = home.episodes[0];
        let version = home.add_version(first);
        let answer = home.want(body.clone()).await;
        let one = &answer["downloads"][0];
        assert_eq!(
            (&one["versionId"], &one["versionName"], &one["versionChosen"], &one["state"]),
            (&json!(version), &json!("For iPhone, iPad and Mac"), &json!(false), &json!("ready")),
            "{body}"
        );
        assert_eq!(answer["rules"][0]["versionId"], Value::Null);
        let (_, devices) = home.ask("GET", "/play/downloads/devices", json!({})).await;
        assert!(devices.to_string().contains("\"versionName\":\"For iPhone, iPad and Mac\""), "{devices}");

        // The original for all of it: the one that is there, and an episode that comes later.
        let mut chosen = body.clone();
        chosen["versionId"] = json!(0);
        let answer = home.want(chosen).await;
        let one = &answer["downloads"][0];
        assert_eq!(
            (&one["versionId"], &one["versionName"], &one["versionChosen"]),
            (&json!(0), &Value::Null, &json!(true)),
            "{body}"
        );
        assert_eq!(answer["rules"][0]["versionId"], 0);
        home.add_episode(2);
        home.add_version(home.episodes[1]);
        let list = home.list().await;
        assert_eq!(list.len(), 2);
        assert!(list.iter().all(|d| d["versionId"] == 0 && d["versionChosen"] == true), "{list:?}");

        // And back to what the server chooses.
        let answer = home.want(body.clone()).await;
        let list = answer["downloads"].as_array().unwrap();
        assert!(list.iter().all(|d| d["versionId"].as_i64() > Some(0) && d["versionChosen"] == false), "{list:?}");
    }

    // One episode by itself.
    let home = Home::new(1).await;
    let item = home.episodes[0];
    let version = home.add_version(item);
    let one = home.want(json!({"scope": "episode", "itemId": item, "quality": "original"})).await;
    assert_eq!(one["downloads"][0]["versionId"], version);
    let one = home.want(json!({"scope": "episode", "itemId": item, "quality": "original", "versionId": 0})).await;
    assert_eq!(one["downloads"][0]["versionId"], 0);
}

#[tokio::test]
async fn a_device_is_told_what_was_taken_away_and_why() {
    let home = Home::new(2).await;
    let (a, b) = (home.episodes[0], home.episodes[1]);
    home.add_version(a);
    home.add_version(b);
    home.want(json!({"scope": "season", "seasonNumber": 1})).await;
    assert_eq!(home.all().await["withdrawn"], json!([]));

    // The folder is out of reach for a moment, and a file is gone: nothing was taken away.
    let away = home.root.with_extension("away");
    std::fs::rename(&home.root, &away).unwrap();
    assert_eq!((home.withdrawn().await, home.items().await.len()), (vec![], 2));
    std::fs::rename(&away, &home.root).unwrap();
    home.sql(&format!("UPDATE media_file SET deleted_at = 5 WHERE item_id = {b}"));
    assert_eq!((home.withdrawn().await, home.items().await.len()), (vec![], 2));
    home.sql("UPDATE media_file SET deleted_at = NULL");

    // The library is taken away: the files go, without a name, and nothing else is listed.
    home.libraries(json!({"allLibraries": false, "libraries": []})).await;
    let taken = |item| (item, "library_taken_away".to_string(), true);
    assert_eq!((home.withdrawn().await, home.items().await), (vec![taken(a), taken(b)], vec![]));
    let all = home.all().await;
    assert_eq!((&all["withdrawn"][0]["titleName"], &all["rules"]), (&Value::Null, &json!([])));
    let (_, synced) = home.ask("POST", "/play/offline/sync", json!({})).await;
    assert_eq!(synced["withdrawn"], all["withdrawn"]);

    // The phone has deleted one of them. When the library comes back the rule brings both again.
    let id = all["withdrawn"][0]["downloadId"].as_i64().unwrap();
    assert_eq!(home.ask("DELETE", &format!("/play/downloads/{id}"), json!({})).await.0, 204);
    assert_eq!(home.withdrawn().await, [taken(b)]);
    home.libraries(json!({"allLibraries": true})).await;
    let mut items = home.items().await;
    items.sort();
    assert_eq!((home.withdrawn().await, items), (vec![], vec![a, b]));

    // Taken away, and the title removed after that: it is still one the person may not have.
    let title = home.title;
    home.libraries(json!({"allLibraries": false, "libraries": []})).await;
    assert_eq!(home.server.call(&home.admin, "DELETE", &format!("/titles/{title}"), json!({})).await.0, 200);
    let mut gone = home.withdrawn().await;
    gone.sort();
    assert_eq!(gone, [taken(a), taken(b)]);
    assert_eq!(home.all().await["withdrawn"][0]["titleName"], Value::Null);
    // Seen by somebody who may have it, it was only removed: the file may stay on the device.
    home.libraries(json!({"allLibraries": true})).await;
    let mut gone = home.withdrawn().await;
    gone.sort();
    let removed = |item| (item, "title_removed".to_string(), false);
    assert_eq!(gone, [removed(a), removed(b)]);
    let all = home.all().await;
    assert_eq!(all["withdrawn"][0]["titleName"], "Horizon");
    for one in all["withdrawn"].as_array().unwrap() {
        let path = format!("/play/downloads/{}", one["downloadId"]);
        assert_eq!(home.ask("DELETE", &path, json!({})).await.0, 204);
        assert_eq!(home.ask("DELETE", &path, json!({})).await.0, 404);
    }
    assert_eq!(home.withdrawn().await, []);
}

#[tokio::test]
async fn a_deleted_library_never_looks_like_one_that_was_taken_away() {
    // For somebody who sees all libraries, and for somebody who sees chosen ones.
    for all_libraries in [true, false] {
        let home = Home::new(1).await;
        let item = home.episodes[0];
        home.add_version(item);
        home.libraries(json!({"allLibraries": all_libraries, "libraries": [home.library]})).await;
        home.want(json!({"scope": "season", "seasonNumber": 1})).await;
        let last = home.number("SELECT max(id) FROM offline_download");
        let path = format!("/libraries/{}?withTitles=true", home.library);
        let (status, why) = home.server.call(&home.admin, "DELETE", &path, json!({})).await;
        assert_eq!(status, 200, "{why}");
        assert_eq!(home.withdrawn().await, [(item, "library_deleted".to_string(), false)]);
        assert!(home.root.join("Horizon/E1.mkv").is_file());

        // Another download never gets the number of that one.
        let mut other = Home { library: 0, episodes: vec![], ..home };
        let lib = other.server.catalog.create_library("Shows", "series", "keep", 2).unwrap();
        other.library = lib.id;
        other.root = other.server.catalog.library_path(&lib);
        other.libraries(json!({"allLibraries": true})).await;
        other.sql(&format!(
            "INSERT INTO title (id, kind, library_id, name, sort_name, added_at) VALUES (900, 'series', {}, 'Tide', 'Tide', 1)",
            lib.id
        ));
        other.title = 900;
        other.add_episode(1);
        let one = other.want(json!({"scope": "season", "seasonNumber": 1})).await;
        assert!(one["downloads"][0]["id"].as_i64().unwrap() > last, "{one}");
        assert_eq!(one["withdrawn"][0]["downloadId"], last);
    }
}

#[tokio::test]
async fn what_was_watched_offline_is_kept_when_the_library_was_taken_away_meanwhile() {
    let home = Home::new(3).await;
    let (a, b, never) = (home.episodes[0], home.episodes[1], home.episodes[2]);
    for item in [a, b] {
        home.want(json!({"scope": "episode", "itemId": item})).await;
    }
    home.libraries(json!({"allLibraries": false, "libraries": []})).await;
    let at = ar_db::now() - 60;
    let play = |event: &str, item: i64| {
        json!({"eventId": event, "itemId": item, "startedAt": at - 900, "endedAt": at, "seconds": 900,
               "fromPosition": 0, "toPosition": 1190, "duration": 1200, "finished": true})
    };
    let body = json!({
        "plays": [play("p1", a), play("p2", never)],
        "watched": [{"eventId": "w1", "itemId": never, "watched": true, "at": at}],
        "positions": [{"itemId": b, "position": 300, "duration": 1200, "updatedAt": at}]
    });
    let (status, answer) = home.ask("POST", "/play/offline/sync", body.clone()).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["withdrawn"].as_array().unwrap().len(), 2);
    let plays = home.number("SELECT count(*) FROM play");
    assert_eq!(plays, 1, "not of an episode they never had on a device");
    // Not to be seen as long as the library is away.
    assert_eq!(home.ask("GET", &format!("/play/positions/{b}"), json!({})).await.0, 404);

    home.libraries(json!({"allLibraries": true})).await;
    let (_, place) = home.ask("GET", &format!("/play/positions/{b}"), json!({})).await;
    assert_eq!(place["position"]["position"], 300.0);
    let (_, watched) = home.ask("GET", &format!("/titles/{}/watched", home.title), json!({})).await;
    let text = watched.to_string();
    assert!(text.contains(&a.to_string()) && !text.contains(&format!("{never}")), "{text}");
    // The same once more changes nothing for what was stored.
    home.ask("POST", "/play/offline/sync", json!({"plays": [play("p1", a)]})).await;
    assert_eq!(home.number("SELECT count(*) FROM play"), 1);
}

#[tokio::test]
async fn what_is_prepared_outlives_its_original_and_gives_way_to_a_new_file() {
    let home = Home::new(1).await;
    home.ffmpeg(MAKES);
    home.want(json!({"scope": "season", "seasonNumber": 1})).await;
    home.prepare().await;
    let before = home.list().await.remove(0);
    assert_eq!(before["state"], "ready");
    // The episode was watched on the television, and its file is gone. The phone has not fetched it yet.
    home.sql("UPDATE media_file SET deleted_at = 5");
    std::fs::remove_file(home.root.join("Horizon/E1.mkv")).unwrap();
    for _ in 0..2 {
        let now = home.list().await.remove(0);
        assert_eq!((&now["state"], &now["urls"]), (&before["state"], &before["urls"]));
    }
    assert_eq!(prepared(&home), 1);
    // A better file came: that one is prepared.
    home.add_file(home.episodes[0], "Horizon/E1 better.mkv", 300);
    assert_eq!(home.list().await.remove(0)["state"], "preparing");
    home.prepare().await;
    assert_eq!((home.list().await.remove(0)["state"].as_str(), home.runs()), (Some("ready"), 2));
}

/// A tap that came twice, or an app that asks again because the answer took long.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_same_season_asked_for_many_times_at_once_is_one_download() {
    let home = Home::new(20).await;
    for body in [json!({"scope": "season", "seasonNumber": 1}), json!({"itemIds": home.episodes})] {
        home.sql("DELETE FROM offline_download; DELETE FROM offline_rule;");
        let answers = futures_util::future::join_all((0..8).map(|_| home.want(body.clone()))).await;
        for answer in answers {
            assert_eq!(answer["downloads"].as_array().unwrap().len(), 20);
        }
        assert_eq!(home.number("SELECT count(*) FROM offline_download"), 20);
        let rules = if body["scope"] == "season" { 1 } else { 0 };
        assert_eq!(home.number("SELECT count(*) FROM offline_rule"), rules);
        // And once more when it is there already.
        home.want(body).await;
        assert_eq!(home.number("SELECT count(*) FROM offline_download"), 20);
    }
}

/// The film of `Home` as it goes out over a real connection, to a player that reads it slowly.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_line_that_is_too_slow_is_measured_while_the_film_goes_out() {
    let home = Home::new(1).await;
    let item = home.episodes[0];
    // 50 Mbit/s: 75 MB in 12 s.
    let path = home.root.join("Horizon/E1.mkv");
    std::fs::write(&path, vec![7u8; 75_000_000]).unwrap();
    let stamp = ar_stream::facts::file_stamp(&path).unwrap();
    home.server
        .db
        .write()
        .execute(
            "UPDATE media_facts SET size_bytes = ?1, modified_at = ?2,
                    facts = json_set(facts, '$.bitRate', 50000000)",
            ar_db::rusqlite::params![stamp.0, stamp.1],
        )
        .unwrap();
    let mut profile = phone();
    profile["containers"] = json!(["mp4", "mkv"]);
    let start = |previous: Value| json!({"itemId": item, "start": 1.0, "profile": profile, "previous": previous});
    for (mbit, slow) in [(24, true), (400, false)] {
        let (status, first) = home.ask("POST", "/play/sessions", start(Value::Null)).await;
        assert_eq!((status, &first["method"]), (200, &json!("direct")), "{first}");
        let url = format!("{}{}", home.server.base, first["urls"]["file"].as_str().unwrap());
        let mut body = home.server.http.get(url).send().await.unwrap().bytes_stream();
        let (begun, mut read) = (std::time::Instant::now(), 0);
        while let Some(part) = futures_util::StreamExt::next(&mut body).await {
            read += part.unwrap().len();
            let due = std::time::Duration::from_secs_f64(read as f64 * 8.0 / (mbit as f64 * 1e6));
            if begun.elapsed() > std::time::Duration::from_secs(9) {
                break;
            }
            tokio::time::sleep(due.saturating_sub(begun.elapsed())).await;
        }
        let id = first["sessionId"].as_str().unwrap();
        let limit = home.server.streaming.by_id(id).unwrap().limit(Some(1.0));
        let line = matches!(limit, ar_stream::line::Limit::Line { carried, .. } if (20_000_000..34_000_000).contains(&carried));
        assert_eq!(line, slow, "{mbit}: {limit:?}");
        // The report of a player of today, with one of the next: both are understood.
        let report = json!({"position": 2.0, "state": "playing", "stalls": 3, "stallMs": 900, "lineBits": 1e8});
        let (status, answer) = home.ask("POST", &format!("/play/sessions/{id}/progress"), report).await;
        assert_eq!((status, answer), (200, json!({"watched": false})));
        let (status, next) =
            home.ask("POST", "/play/sessions", start(json!({"sessionId": id, "failed": "stalled"}))).await;
        assert_eq!(status, 200, "{next}");
        let reasons = next["reasons"].to_string();
        assert_eq!(reasons.contains("line_slow"), slow, "{reasons}");
        assert!(reasons.contains("stalled") && !reasons.contains("previous_failed"), "{reasons}");
        assert_eq!(next["method"] == "direct", !slow);
    }
}

/// A device with 300 episodes. `cargo test -p ar-server --test routes how_long_the_list -- --ignored --nocapture`
#[tokio::test]
#[ignore = "a measurement"]
async fn how_long_the_list_of_a_device_takes() {
    let home = Home::new(300).await;
    // What a server has done and keeps in its list.
    home.sql(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 20000)
         INSERT INTO job (kind, payload, state, priority, run_at, created_at)
         SELECT 'made-up-kind', '{}', iif(i % 10 = 0, 'queued', 'done'), 0, 4000000000, 1 FROM n",
    );
    home.want(json!({"scope": "all"})).await;
    let missing = "UPDATE offline_download SET state = 'waiting_for_server'; UPDATE item SET state = 'wanted';
                   UPDATE media_file SET deleted_at = 1";
    for (change, what) in [
        ("SELECT 1", "waiting to be prepared"),
        ("UPDATE offline_download SET state = 'downloaded'", "downloaded"),
        (missing, "not on the server yet"),
    ] {
        home.sql(change);
        for _ in 0..3 {
            let begun = std::time::Instant::now();
            assert_eq!(home.list().await.len(), 300);
            println!("300 {what}: {:?}", begun.elapsed());
        }
    }
}
