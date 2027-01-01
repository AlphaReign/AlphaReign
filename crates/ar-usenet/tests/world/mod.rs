//! An indexer address and a fake news server, with one download that waits.

use std::net::SocketAddr;

use ar_db::rusqlite::params;
use ar_db::{Db, Settings, now};
use ar_usenet::{ServerInput, Usenet};
use axum::Router;
use axum::routing::get;
use serde_json::json;

pub fn data(len: usize, seed: u8) -> Vec<u8> {
    (0..len).map(|i| (i as u8).wrapping_mul(13).wrapping_add(seed)).collect()
}

pub struct World {
    pub db: Db,
    pub usenet: Usenet,
    pub data_dir: std::path::PathBuf,
}

/// Serve `nzb` over HTTP, register the news server at `news`, and queue one download. Returns its id.
pub async fn world(nzb: String, news: SocketAddr) -> (World, i64) {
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
    pub fn state(&self, id: i64) -> (String, Option<String>) {
        self.db
            .read()
            .unwrap()
            .query_row("SELECT state, error FROM download WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
    }
}
