//! A whole download run: NZB from an indexer address, articles from a fake news server.

use std::net::SocketAddr;

use ar_db::rusqlite::params;
use ar_db::{Db, Settings, now};
use ar_usenet::fake::{FakeServer, nzb_document};
use ar_usenet::{Outcome, ServerInput, Usenet, UsenetError};
use axum::Router;
use axum::routing::get;
use serde_json::json;

fn data(len: usize, seed: u8) -> Vec<u8> {
    (0..len).map(|i| (i as u8).wrapping_mul(13).wrapping_add(seed)).collect()
}

struct World {
    db: Db,
    usenet: Usenet,
    data_dir: std::path::PathBuf,
}

/// Serve `nzb` over HTTP, register the news server at `news`, and queue one download. Returns its id.
async fn world(nzb: String, news: SocketAddr) -> (World, i64) {
    let app = Router::new().route(
        "/get.nzb",
        get(move || {
            let nzb = nzb.clone();
            async move { nzb }
        }),
    );
    let listener = tokio::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).await.unwrap();
    let url = format!("http://{}/get.nzb?apikey=secret-key", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let db = Db::open_temp().unwrap();
    let data_dir = db.path().parent().unwrap().to_path_buf();
    let settings = Settings::load(db.clone()).unwrap();
    settings.set("storage.min_free_gb", json!(0)).unwrap();
    let usenet = Usenet::new(db.clone(), settings, &data_dir);
    let saved = usenet
        .save_server(
            None,
            &ServerInput {
                name: "Fake".into(),
                host: news.ip().to_string(),
                port: news.port(),
                tls: false,
                username: String::new(),
                password: Some("pw".into()),
                connections: 3,
                priority: 0,
                enabled: true,
            },
        )
        .unwrap();
    assert!(saved.has_password);

    let download = {
        let conn = db.write();
        conn.execute("INSERT INTO quality_profile (name, qualities, created_at) VALUES ('t', '[]', 1)", []).unwrap();
        conn.execute(
            "INSERT INTO title (kind, name, sort_name, added_at) VALUES ('movie', 'Heat', 'heat', ?1)",
            [now()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO item (title_id, kind, state, state_changed_at) VALUES (1, 'movie', 'downloading', ?1)",
            [now()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO release (item_id, protocol, title, guid, download_url, found_at) VALUES (1, 'usenet', 'Heat.1995.1080p.BluRay.x264-GRP', 'g', ?1, ?2)",
            params![url, now()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO download (item_id, release_id, protocol, name, state, created_at) VALUES (1, 1, 'usenet', 'Heat.1995.1080p.BluRay.x264-GRP', 'queued', ?1)",
            [now()],
        )
        .unwrap();
        conn.last_insert_rowid()
    };
    (World { db, usenet, data_dir }, download)
}

impl World {
    fn state(&self, id: i64) -> (String, Option<String>) {
        self.db
            .read()
            .unwrap()
            .query_row("SELECT state, error FROM download WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_complete_post_ends_ready_to_import() {
    let mut fake = FakeServer::default();
    let movie = fake.post("Heat.1995.1080p.BluRay.x264-GRP.mkv", &data(300_000, 1), 25_000);
    let index = fake.post("heat.par2", &data(500, 2), 25_000);
    let volume = fake.post("heat.vol00+10.par2", &data(40_000, 3), 25_000);
    let (fake, news) = fake.start().await;
    let (w, id) = world(nzb_document(&[&movie.nzb_entry, &index.nzb_entry, &volume.nzb_entry], None), news).await;

    let outcome = w.usenet.run(id).await.unwrap();
    let Outcome::Ready { folder } = outcome else { panic!("expected Ready, got {outcome:?}") };
    assert!(folder.starts_with(w.data_dir.join("downloads/usenet")));
    assert_eq!(std::fs::read(folder.join(&movie.name)).unwrap(), movie.data);
    assert!(!folder.join("heat.par2").exists(), "par2 files are removed when they are not needed");
    assert!(!folder.join("heat.vol00+10.par2").exists(), "recovery volumes are not even downloaded");
    assert_eq!(fake.bodies_served.load(std::sync::atomic::Ordering::SeqCst), 12 + 1);

    assert_eq!(w.state(id).0, "importing");
    let listed = &w.usenet.downloads(10).unwrap()[0];
    assert_eq!((listed.title_name.as_str(), listed.state.as_str()), ("Heat", "importing"));
    assert!(listed.total_bytes > 300_000 && listed.done_bytes >= 300_000);

    // Running it again does nothing: it is no longer queued.
    assert_eq!(w.usenet.run(id).await.unwrap(), Outcome::Cancelled);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_post_with_lost_articles_and_no_par2_fails_with_a_reason_and_leaves_nothing_behind() {
    let mut fake = FakeServer::default();
    let movie = fake.post("Heat.mkv", &data(200_000, 1), 20_000);
    fake.articles.remove(&movie.message_ids[3]);
    let (_fake, news) = fake.start().await;
    let (w, id) = world(nzb_document(&[&movie.nzb_entry], None), news).await;

    let outcome = w.usenet.run(id).await.unwrap();
    let Outcome::Failed { reason, .. } = outcome else { panic!("expected Failed, got {outcome:?}") };
    assert!(reason.contains("1 of 10 articles are missing or damaged"), "{reason}");
    assert!(!reason.contains("secret-key"));
    let (state, error) = w.state(id);
    assert_eq!(state, "failed");
    assert_eq!(error.as_deref(), Some(reason.as_str()));
    let left: Vec<_> = std::fs::read_dir(w.data_dir.join("downloads/usenet")).unwrap().collect();
    assert!(left.is_empty(), "the failed download's folder is removed");
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_on_the_server_and_a_bad_nzb_are_reported_plainly() {
    let mut fake = FakeServer::default();
    let movie = fake.post("Heat.mkv", &data(50_000, 1), 10_000);
    fake.articles.clear();
    let (_fake, news) = fake.start().await;
    let (w, id) = world(nzb_document(&[&movie.nzb_entry], None), news).await;
    let Outcome::Failed { reason, .. } = w.usenet.run(id).await.unwrap() else { panic!() };
    assert!(reason.contains("none of its articles are on the server"), "{reason}");

    let (_fake, news) = FakeServer::default().start().await;
    let (w, id) = world("<html>Sign in</html>".into(), news).await;
    let Outcome::Failed { reason, .. } = w.usenet.run(id).await.unwrap() else { panic!() };
    assert!(reason.contains("NZB"), "{reason}");
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_a_waiting_download_and_server_rules() {
    let (_fake, news) = FakeServer::default().start().await;
    let (w, id) = world(nzb_document(&[], None), news).await;
    assert_eq!(w.usenet.cancel_item(1).unwrap(), 1);
    assert_eq!(w.state(id).0, "cancelled");
    assert_eq!(w.usenet.run(id).await.unwrap(), Outcome::Cancelled);

    let bad = |change: fn(&mut ServerInput)| {
        let mut input = ServerInput {
            name: "Other".into(),
            host: "news.example.com".into(),
            port: 563,
            tls: true,
            username: "u".into(),
            password: None,
            connections: 8,
            priority: 0,
            enabled: true,
        };
        change(&mut input);
        w.usenet.save_server(None, &input)
    };
    assert!(matches!(bad(|i| i.host = "https://news.example.com/".into()), Err(UsenetError::Invalid(_))));
    assert!(matches!(bad(|i| i.connections = 0), Err(UsenetError::Invalid(_))));
    assert!(
        matches!(bad(|i| i.name = "fake".into()), Err(UsenetError::Invalid(_))),
        "names are unique whatever the case"
    );
    let other = bad(|_| {}).unwrap();
    assert!(!other.has_password);

    // Updating without a password keeps the saved one.
    let first = w.usenet.servers().unwrap().into_iter().find(|s| s.name == "Fake").unwrap();
    let kept = w
        .usenet
        .save_server(
            Some(first.id),
            &ServerInput {
                name: "Fake".into(),
                host: first.host.clone(),
                port: first.port,
                tls: false,
                username: String::new(),
                password: None,
                connections: 5,
                priority: 1,
                enabled: false,
            },
        )
        .unwrap();
    assert!(kept.has_password && !kept.enabled && kept.connections == 5);
    w.usenet.delete_server(other.id).unwrap();
    assert!(matches!(w.usenet.delete_server(other.id), Err(UsenetError::NotFound(_))));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_cannot_be_reached_leaves_the_download_waiting() {
    let mut fake = FakeServer::default();
    let movie = fake.post("Heat.mkv", &data(50_000, 1), 10_000);
    // Nothing listens at this address: the fault is the server's, not the release's.
    let closed = {
        let listener = std::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).unwrap();
        listener.local_addr().unwrap()
    };
    let (w, id) = world(nzb_document(&[&movie.nzb_entry], None), closed).await;
    let Outcome::Waiting { reason } = w.usenet.run(id).await.unwrap() else { panic!("expected a wait") };
    assert!(reason.contains("no Usenet server could be reached"), "{reason}");
    let state: String =
        w.db.read().unwrap().query_row("SELECT state FROM download WHERE id = ?1", [id], |r| r.get(0)).unwrap();
    assert_eq!(state, "queued");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_large_post_that_cannot_be_repaired_stops_at_the_first_lost_article() {
    let mut fake = FakeServer::default();
    let movie = fake.post("Heat.mkv", &data(2_000_000, 1), 100_000);
    fake.articles.remove(&movie.message_ids[0]);
    let (_fake, news) = fake.start().await;
    let (w, id) = world(nzb_document(&[&movie.nzb_entry], None), news).await;
    let outcome = w.usenet.run(id).await.unwrap();
    let Outcome::Failed { reason, .. } = outcome else { panic!("expected Failed, got {outcome:?}") };
    assert!(reason.contains("nothing to repair it with"), "{reason}");
}

#[tokio::test(flavor = "multi_thread")]
async fn no_second_download_is_let_start_while_one_is_getting_its_nzb_or_fetching() {
    let mut fake = FakeServer::default();
    let movie = fake.post("Heat.1995.1080p.BluRay.x264-GRP.mkv", &data(200_000, 1), 25_000);
    let (_fake, news) = fake.start().await;
    let nzb = nzb_document(&[&movie.nzb_entry], None);
    let (w, id) = world(nzb.clone(), news).await;
    // The NZB comes only when the test lets it: the download is "starting" until then.
    let (release, wait) = tokio::sync::oneshot::channel::<()>();
    let wait = std::sync::Arc::new(tokio::sync::Mutex::new(Some(wait)));
    let app = Router::new().route(
        "/slow.nzb",
        get(move || {
            let (nzb, wait) = (nzb.clone(), wait.clone());
            async move {
                if let Some(wait) = wait.lock().await.take() {
                    let _ = wait.await;
                }
                nzb
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).await.unwrap();
    let url = format!("http://{}/slow.nzb", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    w.db.write().execute("UPDATE release SET download_url = ?1", [url]).unwrap();

    assert!(w.usenet.can_start(0));
    let running = tokio::spawn({
        let usenet = w.usenet.clone();
        async move { usenet.run(id).await }
    });
    // While it waits for its NZB, a second download would only wait for its turn.
    for _ in 0..100 {
        if !w.usenet.can_start(0) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(!w.usenet.can_start(0));
    release.send(()).unwrap();
    assert!(matches!(running.await.unwrap().unwrap(), Outcome::Ready { .. }));
    // Done fetching: the next one may start.
    assert!(w.usenet.can_start(0));
    // One that has only just started, and does not say so yet, holds the next one back too.
    assert!(!w.usenet.can_start(1));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_part_the_post_lacks_is_made_again_from_the_recovery_volumes() {
    // A real par2 set of two parts. The post lists the first part, the index and the recovery
    // volume, but not the second part: every article that comes is whole, and still a part is
    // missing. Unpacked like that, an archive says "Missing volume".
    let set = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/par2-missing");
    let read = |name: &str| std::fs::read(set.join(name)).unwrap();
    let mut fake = FakeServer::default();
    let first = fake.post("show.part1.bin", &read("show.part1.bin"), 8_000);
    let index = fake.post("show.par2", &read("show.par2"), 8_000);
    let volume = fake.post("show.vol0+8.par2", &read("show.vol0+8.par2"), 8_000);
    let (_fake, news) = fake.start().await;
    let (w, id) = world(nzb_document(&[&first.nzb_entry, &index.nzb_entry, &volume.nzb_entry], None), news).await;

    let outcome = w.usenet.run(id).await.unwrap();
    let Outcome::Ready { folder } = outcome else { panic!("expected Ready, got {outcome:?}") };
    assert_eq!(std::fs::read(folder.join("show.part2.bin")).unwrap(), read("show.part2.bin"));
    assert_eq!(std::fs::read(folder.join("show.part1.bin")).unwrap(), read("show.part1.bin"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_part_the_post_lacks_with_no_recovery_volumes_is_named() {
    let set = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/par2");
    let read = |name: &str| std::fs::read(set.join(name)).unwrap();
    let mut fake = FakeServer::default();
    let first = fake.post("movie.part1.bin", &read("movie.part1.bin"), 8_000);
    let index = fake.post("movie.par2", &read("movie.par2"), 8_000);
    let (_fake, news) = fake.start().await;
    let (w, id) = world(nzb_document(&[&first.nzb_entry, &index.nzb_entry], None), news).await;

    let outcome = w.usenet.run(id).await.unwrap();
    let Outcome::Failed { reason, .. } = outcome else { panic!("expected Failed, got {outcome:?}") };
    assert!(reason.contains("lacks movie.part2.bin"), "{reason}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_long_line_does_not_hide_the_download_at_work_and_the_summary_counts_all() {
    let (_fake, news) = FakeServer::default().start().await;
    let (w, first) = world(nzb_document(&[], None), news).await;
    {
        let conn = w.db.write();
        // The first download is being unpacked; 150 wait behind it, 1 GB each.
        conn.execute(
            "UPDATE download SET state = 'unpacking', total_bytes = 1000, done_bytes = 1000 WHERE id = ?1",
            [first],
        )
        .unwrap();
        for n in 0..150 {
            conn.execute(
                "INSERT INTO download (item_id, protocol, name, state, total_bytes, created_at) VALUES (1, 'usenet', ?1, 'queued', 1000000000, ?2)",
                params![format!("Queued.{n}"), now()],
            )
            .unwrap();
        }
        // Two earlier ones took 100 s each for 500 MB: 5 MB a second from start to imported.
        for _ in 0..2 {
            conn.execute(
                "INSERT INTO download (item_id, protocol, name, state, total_bytes, created_at, started_at, finished_at)
                 VALUES (1, 'usenet', 'Done', 'imported', 500000000, 1, 1000, 1100)",
                [],
            )
            .unwrap();
        }
    }
    let list = w.usenet.downloads(100).unwrap();
    assert_eq!((list[0].id, list[0].state.as_str()), (first, "unpacking"));
    // Then the line in the order it runs.
    assert_eq!(list[1].name, "Queued.0");
    assert_eq!(list[2].name, "Queued.1");

    let summary = w.usenet.queue_summary().unwrap();
    assert_eq!(summary.steps.get("unpacking"), Some(&1));
    assert_eq!((summary.waiting, summary.waiting_bytes), (150, 150_000_000_000));
    assert_eq!(summary.usenet_bytes_a_second, Some(5_000_000));
    assert_eq!(summary.usenet_seconds_left, Some(30_000));
}

/// A second server, behind the first one, that never answers.
fn a_dead_backup(w: &World) {
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let backup = ServerInput {
        name: "Backup".into(),
        host: "127.0.0.1".into(),
        port,
        tls: false,
        username: String::new(),
        password: None,
        connections: 2,
        priority: 1,
        enabled: true,
    };
    w.usenet.save_server(None, &backup).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_incomplete_post_waits_for_a_dead_server_but_not_for_ever() {
    let mut fake = FakeServer::default();
    let movie = fake.post("Heat.mkv", &data(200_000, 1), 20_000);
    fake.articles.remove(&movie.message_ids[3]);
    let (_fake, news) = fake.start().await;
    let (w, id) = world(nzb_document(&[&movie.nzb_entry], None), news).await;
    a_dead_backup(&w);
    let mut waits = 0;
    let reason = loop {
        match w.usenet.run(id).await.unwrap() {
            Outcome::Waiting { .. } => waits += 1,
            Outcome::Failed { reason, .. } => break reason,
            other => panic!("{other:?}"),
        }
        assert!(waits < 20, "the next release never gets its turn");
    };
    assert!(waits >= 3, "a server may be away for a while");
    assert!(reason.contains("1 of 10 articles are missing or damaged"), "{reason}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_post_without_its_par2_index_is_repaired_from_the_recovery_volumes() {
    let set = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/par2-missing");
    let read = |name: &str| std::fs::read(set.join(name)).unwrap();
    let mut fake = FakeServer::default();
    let first = fake.post("show.part1.bin", &read("show.part1.bin"), 4_000);
    let index = fake.post("show.par2", &read("show.par2"), 8_000);
    let volume = fake.post("show.vol0+8.par2", &read("show.vol0+8.par2"), 8_000);
    for lost in [&first.message_ids[0], &index.message_ids[0]] {
        fake.articles.remove(lost);
    }
    let (_fake, news) = fake.start().await;
    let (w, id) = world(nzb_document(&[&first.nzb_entry, &index.nzb_entry, &volume.nzb_entry], None), news).await;
    let outcome = w.usenet.run(id).await.unwrap();
    let Outcome::Ready { folder } = outcome else { panic!("expected Ready, got {outcome:?}") };
    assert_eq!(std::fs::read(folder.join("show.part1.bin")).unwrap(), read("show.part1.bin"));
}
