//! The page of the import from Plex, Sonarr and Radarr (docs/takeover.md): who may use it, what it starts and shows.
//! What the import itself does is tested in ar-takeover.

use ar_db::rusqlite::params;
use serde_json::{Value, json};

use super::Server;

#[tokio::test]
async fn only_an_admin_sees_and_starts_the_import() {
    let server = Server::start().await;
    let admin = server.admin().await;
    let person = server.person("ana").await;
    for (method, path) in [
        ("GET", "/takeover"),
        ("POST", "/takeover/preview"),
        ("GET", "/takeover/1"),
        ("GET", "/takeover/1/lines"),
        ("POST", "/takeover/1/import"),
        ("POST", "/takeover/1/stop"),
        ("GET", "/takeover-list"),
        ("POST", "/takeover-list"),
        ("POST", "/takeover-list/1/stop"),
        ("GET", "/takeover-list/1/titles"),
        ("GET", "/takeover-list/1/titles/1"),
        ("GET", "/takeover-list/1/titles/1/beside"),
        ("GET", "/takeover-go"),
        ("POST", "/takeover-go"),
        ("GET", "/takeover-go/check?listId=1"),
        ("GET", "/takeover-go/players"),
        ("GET", "/takeover-go/1/titles"),
        ("POST", "/takeover-go/1/pause"),
        ("POST", "/takeover-go/1/resume"),
        ("POST", "/takeover-go/1/stop"),
        ("POST", "/takeover-go/1/undo"),
        ("GET", "/takeover-done"),
        ("POST", "/takeover-done/may-stay"),
    ] {
        assert_eq!(server.call(&person, method, path, json!({"apps": [1]})).await.0, 403, "{method} {path}");
    }
    assert_eq!(server.call(&admin, "GET", "/takeover/1", json!({})).await.0, 404);
    assert_eq!(server.call(&admin, "POST", "/takeover/preview", json!({})).await.0, 400);
}

#[tokio::test]
async fn a_preview_is_started_read_carried_out_and_stopped_from_the_page() {
    let server = Server::start().await;
    let admin = server.admin().await;
    server
        .db
        .write()
        .execute_batch(
            "INSERT INTO import_source (kind, name, url, api_key, created_at)
             VALUES ('radarr', 'Films', 'http://127.0.0.1:1', 'made-up-key', 1), ('shoko', 'Anime', 'http://127.0.0.1:1', 'made-up-key', 1);
             INSERT INTO media_server (kind, name, url, token, created_at) VALUES ('plex', 'Living room', 'http://127.0.0.1:1', 'made-up', 1)",
        )
        .unwrap();
    let page = server.get(&admin, "/takeover").await;
    // Shoko has no files to tell of, and no key goes to the page.
    assert_eq!(page["apps"], json!([{"id": 1, "kind": "radarr", "name": "Films"}]));
    assert_eq!(page["servers"][0]["name"], "Living room");
    assert_eq!(page["run"], Value::Null);
    assert!(!page.to_string().contains("made-up"), "{page}");

    let (status, made) = server.call(&admin, "POST", "/takeover/preview", json!({"apps": [1]})).await;
    assert_eq!((status, &made["run"]["state"]), (200, &json!("previewing")), "{made}");
    let id = made["run"]["id"].as_i64().unwrap();
    let jobs = || -> i64 {
        let conn = server.db.read().unwrap();
        conn.query_row("SELECT count(*) FROM job WHERE kind = 'takeover_import'", [], |r| r.get(0)).unwrap()
    };
    assert_eq!(jobs(), 1);
    // One at a time, and no import before its preview is there.
    assert_eq!(server.call(&admin, "POST", "/takeover/preview", json!({"apps": [1]})).await.0, 400);
    assert_eq!(server.call(&admin, "POST", &format!("/takeover/{id}/import"), json!({})).await.0, 400);
    assert_eq!(jobs(), 1);

    {
        let conn = server.db.write();
        conn.execute("UPDATE takeover_run SET state = 'previewed', previewed_at = 2 WHERE id = ?1", [id]).unwrap();
        for (part, plan, label, why, data) in [
            ("file", "take", "One.mkv", None, r#"{"file": {"size": 700, "added_at": 5}}"#),
            ("file", "take", "Two.mkv", None, r#"{"file": {"size": 300, "added_at": 6}}"#),
            ("file", "skip", "Three.mkv", Some("no title fits"), "\"none\""),
        ] {
            conn.execute(
                "INSERT INTO takeover_line (run_id, part, plan, label, why, shown, data) VALUES (?1, ?2, ?3, ?4, ?5, 'Films', ?6)",
                params![id, part, plan, label, why, data],
            )
            .unwrap();
        }
    }
    let page = server.get(&admin, "/takeover").await;
    let take = page["run"]["counts"].as_array().unwrap().iter().find(|c| c["plan"] == "take").unwrap();
    assert_eq!((&take["lines"], &take["bytes"], &take["shown"]), (&json!(2), &json!(1000), &json!("Films")));
    let first = server.get(&admin, &format!("/takeover/{id}/lines?part=file&plan=take&limit=1")).await;
    assert_eq!((&first["lines"][0]["label"], &first["lines"][0]["size"]), (&json!("One.mkv"), &json!(700)));
    let rest = server.get(&admin, &format!("/takeover/{id}/lines?part=file&plan=take&after={}", first["next"])).await;
    assert_eq!((rest["lines"].as_array().unwrap().len(), &rest["next"]), (1, &Value::Null));
    let skipped = server.get(&admin, &format!("/takeover/{id}/lines?plan=skip")).await;
    assert_eq!(skipped["lines"][0]["why"], "no title fits");
    assert_eq!(server.call(&admin, "GET", &format!("/takeover/{id}/lines?part=other"), json!({})).await.0, 400);

    let (status, started) = server.call(&admin, "POST", &format!("/takeover/{id}/import"), json!({})).await;
    assert_eq!((status, &started["run"]["state"]), (200, &json!("importing")), "{started}");
    assert_eq!(jobs(), 2);
    let (_, stopped) = server.call(&admin, "POST", &format!("/takeover/{id}/stop"), json!({})).await;
    assert_eq!(stopped["run"]["state"], "stopped");
    // It goes on from there.
    let (_, again) = server.call(&admin, "POST", &format!("/takeover/{id}/import"), json!({})).await;
    assert_eq!((&again["run"]["state"], jobs()), (&json!("importing"), 3));
}

#[tokio::test]
async fn the_list_is_begun_looked_through_and_stopped_from_the_page() {
    let server = Server::start().await;
    let admin = server.admin().await;
    let page = server.get(&admin, "/takeover-list").await;
    assert_eq!(page, json!({"list": null, "newest": null, "waits": false, "outdated": false}));
    let (status, made) = server.call(&admin, "POST", "/takeover-list", json!({"choices": {"names": "theirs"}})).await;
    assert_eq!((status, &made["newest"]["state"]), (200, &json!("making")), "{made}");
    assert_eq!(made["newest"]["choices"], json!({"names": "theirs"}));
    let id = made["newest"]["id"].as_i64().unwrap();
    assert_eq!(server.call(&admin, "POST", "/takeover-list", json!({})).await.0, 400, "one at a time");
    let wrong = json!({"choices": {"names": "nobody's"}});
    assert!(matches!(server.call(&admin, "POST", "/takeover-list", wrong).await.0, 400 | 422));
    {
        let conn = server.db.write();
        let jobs: i64 =
            conn.query_row("SELECT count(*) FROM job WHERE kind = 'takeover_list'", [], |r| r.get(0)).unwrap();
        assert_eq!(jobs, 1);
        conn.execute("UPDATE takeover_list SET state = 'ready', finished_at = 5, summary = '{}' WHERE id = ?1", [id])
            .unwrap();
        for (title, what, bytes) in [(1, "renamed", 10), (1, "better", 10), (1, "stays", 20), (2, "stays", 30)] {
            conn.execute(
                "INSERT INTO takeover_list_file (list_id, library, title_id, title, label, what, rule, why, path, bytes)
                 VALUES (?1, 'Films', ?2, 'Title ' || ?2, 'One', ?3, 'names', 'Because.', 'a.mkv', ?4)",
                params![id, title, what, bytes],
            )
            .unwrap();
        }
    }
    let all = server.get(&admin, &format!("/takeover-list/{id}/titles?limit=1")).await;
    assert_eq!(
        (&all["titles"][0]["title"], &all["titles"][0]["counts"]["stays"]),
        (&json!("Title 1"), &json!({"files": 1, "bytes": 20}))
    );
    let rest = server.get(&admin, &format!("/takeover-list/{id}/titles?after={}", all["next"])).await;
    assert_eq!((&rest["titles"][0]["title"], &rest["next"]), (&json!("Title 2"), &Value::Null));
    let better = server.get(&admin, &format!("/takeover-list/{id}/titles?what=better")).await;
    assert_eq!(better["titles"].as_array().unwrap().len(), 1);
    let files = server.get(&admin, &format!("/takeover-list/{id}/titles/1?what=better")).await;
    assert_eq!((files["files"].as_array().unwrap().len(), &files["files"][0]["why"]), (1, &json!("Because.")));
    assert_eq!(server.call(&admin, "GET", &format!("/takeover-list/{id}/titles?what=eaten"), json!({})).await.0, 400);

    // A new one is stopped; the one before is still there to look at.
    let (_, made) = server.call(&admin, "POST", "/takeover-list", json!({})).await;
    let second = made["newest"]["id"].as_i64().unwrap();
    server.call(&admin, "POST", &format!("/takeover-list/{second}/stop"), json!({})).await;
    let page = server.get(&admin, "/takeover-list").await;
    assert_eq!((&page["list"]["id"], &page["newest"]["state"]), (&json!(id), &json!("failed")));
}

#[tokio::test]
async fn the_page_of_a_title_says_that_it_is_left_alone() {
    let server = Server::start().await;
    let admin = server.admin().await;
    server.own(&[1, 2, 3]);
    server
        .db
        .write()
        .execute_batch(
            "INSERT INTO hands_off_title (title_id, at) VALUES (1, 1);
             INSERT INTO item (title_id, kind, state, state_changed_at) VALUES (2, 'movie', 'wanted', 1);
             INSERT INTO hands_off_item (item_id, at) SELECT id, 1 FROM item WHERE title_id = 2;",
        )
        .unwrap();
    for (title, says) in [(1, json!("title")), (2, json!("files")), (3, Value::Null)] {
        assert_eq!(server.get(&admin, &format!("/titles/{title}")).await["title"]["handsOff"], says);
    }
}

#[tokio::test]
async fn the_go_is_pressed_paused_stopped_and_undone_from_the_page() {
    let server = Server::start().await;
    let admin = server.admin().await;
    assert_eq!(server.get(&admin, "/takeover-go").await, json!({"goes": [], "waiting": []}));
    let status = server.get(&admin, "/takeover-done").await;
    assert_eq!((&status["state"], &status["report"]), (&json!("none"), &Value::Null));
    // Two titles without a file wait, and a list of them is ready.
    server
        .db
        .write()
        .execute_batch(
            "INSERT INTO library (id, name, kind, folder, quality_profile_id, created_at) SELECT 71, 'Films', 'movie', 'Films', min(id), 1 FROM quality_profile;
             INSERT INTO title (id, kind, library_id, name, sort_name, added_at)
                 VALUES (81, 'movie', 71, 'Made Up Film', 'made up film', 1), (82, 'movie', 71, 'Other Film', 'other film', 1);
             INSERT INTO hands_off_library (library_id, at) VALUES (71, 1);
             INSERT INTO hands_off_title (title_id, at) VALUES (81, 1), (82, 1);
             INSERT INTO takeover_list (id, state, created_at, finished_at, summary, apps, rules)
                 VALUES (5, 'ready', 2, 3, '{\"onlyLooking\": false, \"titles\": 2, \"files\": {\"files\": 0, \"bytes\": 0}, \"counts\": {},
                         \"search\": {\"files\": 0, \"atNight\": true, \"mostFiles\": 1, \"mostCalls\": 1}, \"warnings\": [], \"rules\": []}', '[]', '{}');
             INSERT INTO takeover_list_title (list_id, title_id, library_id, title)
                 VALUES (5, 81, 71, 'Made Up Film'), (5, 82, 71, 'Other Film');
             INSERT INTO takeover_list_entry (list_id, title_id, path, size, modified) VALUES (5, 81, 'Made Up Film/folder.jpg', 7, 1);",
        )
        .unwrap();
    let page = server.get(&admin, "/takeover-go").await;
    assert_eq!(page["waiting"], json!([{"id": 71, "name": "Films", "titles": 2}]));
    assert_eq!(
        server.get(&admin, "/takeover-go/check?listId=5").await,
        json!({"apps": [], "ahead": {"titles": 2, "deleted": 0, "deletedBytes": 0, "deletedWhen": null, "held": 0}})
    );
    assert_eq!(server.get(&admin, "/takeover-go/players").await, json!({"players": []}));
    let beside = server.get(&admin, "/takeover-list/5/titles/81/beside").await;
    assert_eq!(beside["beside"], json!([{"path": "Made Up Film/folder.jpg", "becomes": null, "bytes": 7}]));
    assert_eq!(server.get(&admin, "/takeover-done").await["left"][0]["kind"], "waits");

    // An older list cannot be carried out.
    assert_eq!(server.call(&admin, "POST", "/takeover-go", json!({"listId": 4})).await.0, 400);
    let press = json!({"listId": 5, "titleId": 82, "pressId": "made-up-press-1"});
    let (status, begun) = server.call(&admin, "POST", "/takeover-go", press.clone()).await;
    assert_eq!((status, &begun["outcome"]), (200, &json!("begun")), "{begun}");
    // The same press once more, because the answer was lost: the same answer, and no second Go.
    assert_eq!(server.call(&admin, "POST", "/takeover-go", press).await, (200, begun.clone()));
    assert_eq!(server.get(&admin, "/takeover-go").await["goes"].as_array().unwrap().len(), 1);
    let id = begun["id"].as_i64().unwrap();
    let go = &server.get(&admin, "/takeover-go").await["goes"][0];
    assert_eq!(go["waitsForApps"], json!([]));
    assert_eq!(server.get(&admin, "/takeover-done").await["goesLater"], Value::Null);
    assert_eq!(
        (&go["state"], &go["onlyFor"], &go["titles"]),
        (&json!("going"), &json!("Other Film"), &json!({"waits": 1}))
    );
    assert_eq!(server.call(&admin, "POST", "/takeover-go", json!({"listId": 5})).await.0, 400, "one at a time");
    let jobs = || -> i64 {
        let conn = server.db.read().unwrap();
        conn.query_row("SELECT count(*) FROM job WHERE kind = 'takeover_go'", [], |r| r.get(0)).unwrap()
    };
    assert_eq!(jobs(), 1);
    let (_, paused) = server.call(&admin, "POST", &format!("/takeover-go/{id}/pause"), json!({})).await;
    assert_eq!(paused["go"]["state"], "paused");
    let (_, resumed) =
        server.call(&admin, "POST", &format!("/takeover-go/{id}/resume"), json!({"pressId": "made-up-press-2"})).await;
    assert_eq!(resumed["outcome"], "begun");
    assert_eq!(server.call(&admin, "POST", &format!("/takeover-go/{id}/undo"), json!({})).await.0, 400);
    let (_, stopped) = server.call(&admin, "POST", &format!("/takeover-go/{id}/stop"), json!({})).await;
    assert_eq!((&stopped["go"]["state"], &stopped["go"]["titles"]), (&json!("stopped"), &json!({"left": 1})));
    let titles = server.get(&admin, &format!("/takeover-go/{id}/titles?state=left")).await;
    assert_eq!((&titles["titles"][0]["title"], &titles["titles"][0]["canUndo"]), (&json!("Other Film"), &json!(false)));
    assert_eq!(server.call(&admin, "POST", &format!("/takeover-go/{id}/undo"), json!({"titleId": 82})).await.0, 400);
    assert_eq!(server.call(&admin, "POST", "/takeover-done/may-stay", json!({})).await.0, 200);
}
