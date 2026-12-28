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

    /// The server looks at what is to be prepared.
    async fn prepare(&self) -> ar_stream::offline_queue::Prepared {
        self.server.streaming.prepare_downloads(None, |_, _| {}).await.unwrap()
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
