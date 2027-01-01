//! The torrent downloader writes only inside the data and media folders, whatever the home
//! folder is, and a downloader that cannot start leaves its torrents waiting with the cause.
//!
//! Its own process, because it changes HOME as a container user without a home folder has it.

use std::path::{Path, PathBuf};

use ar_db::rusqlite::params;
use ar_db::{Db, Settings, now};
use ar_torrent::{Outcome, Torrents};
use serde_json::json;

fn files_under(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![folder.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path.clone());
            }
            found.push(path);
        }
    }
    found
}

fn queue_torrent(db: &Db) -> i64 {
    let conn = db.write();
    conn.execute(
        "INSERT INTO title (kind, name, sort_name, added_at) VALUES ('movie', 'Sintel', 'sintel', ?1)",
        [now()],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO item (title_id, kind, state, state_changed_at) VALUES (1, 'movie', 'downloading', ?1)",
        [now()],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO release (item_id, protocol, title, guid, download_url, found_at)
         VALUES (1, 'torrent', 'Sintel.2010', 'g', 'magnet:?xt=urn:btih:08ada5a7a6183aae1e09d831df6748d566095a10', ?1)",
        [now()],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO download (item_id, release_id, protocol, name, state, created_at) VALUES (1, 1, 'torrent', 'Sintel.2010', 'queued', ?1)",
        params![now()],
    )
    .unwrap();
    conn.last_insert_rowid()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_downloader_keeps_its_notes_in_the_data_folder_and_waits_when_it_cannot_start() {
    // As in a container run with a user that has no home folder.
    let home = std::env::temp_dir().join(format!("alphareign-no-home-{}", std::process::id()));
    // SAFETY: this test is the only one in its process, and nothing else reads the environment now.
    unsafe {
        std::env::set_var("HOME", &home);
        std::env::remove_var("XDG_CACHE_HOME");
        std::env::remove_var("XDG_DATA_HOME");
        std::env::remove_var("XDG_CONFIG_HOME");
    }
    let db = Db::open_temp().unwrap();
    let data_dir = db.path().parent().unwrap().to_path_buf();
    let settings = Settings::load(db.clone()).unwrap();
    // A port of its own, and no DHT traffic beyond this machine is needed for the test.
    let port = std::net::TcpListener::bind("0.0.0.0:0").unwrap().local_addr().unwrap().port();
    settings.set("torrents.listen_port", json!(port)).unwrap();

    // The media folder cannot be written: the downloader cannot start.
    let media = data_dir.join("media-read-only");
    std::fs::create_dir_all(&media).unwrap();
    let blocker = media.join("downloads");
    std::fs::write(&blocker, b"a file where the downloads folder should be").unwrap();
    let torrents = Torrents::new(db.clone(), settings.clone(), &data_dir).with_downloads_root(blocker.join("torrents"));
    let id = queue_torrent(&db);
    let outcome = torrents.run(id).await.unwrap();
    let Outcome::Waiting { reason } = outcome else { panic!("expected Waiting, got {outcome:?}") };
    assert!(reason.contains("could not start"), "{reason}");
    let (state, error): (String, Option<String>) = db
        .read()
        .unwrap()
        .query_row("SELECT state, error FROM download WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap();
    assert_eq!(state, "queued", "the torrent is not failed for a cause that is not its own");
    assert_eq!(error.as_deref(), Some(reason.as_str()));
    assert!(torrents.start_problem().is_some_and(|why| why.contains("cannot be made")));
    // Within the minute it is not tried again, and says the same.
    assert!(torrents.start().await.is_err());

    // With a folder it can write to, it starts, and writes nothing outside the data folder.
    let torrents =
        Torrents::new(db.clone(), settings, &data_dir).with_downloads_root(data_dir.join("downloads/torrents"));
    torrents.start().await.unwrap();
    assert_eq!(torrents.start_problem(), None);
    assert!(torrents.state_dir().starts_with(&data_dir));
    assert!(!home.exists(), "nothing was written under the home folder: {:?}", files_under(&home));
    // The DHT is told to keep its notes in the downloader's folder in the data folder.
    assert!(torrents.state_dir().is_dir());
}
