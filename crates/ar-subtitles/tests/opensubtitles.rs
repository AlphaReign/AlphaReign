//! The subtitle search against a stand-in for OpenSubtitles.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ar_catalog::Catalog;
use ar_db::rusqlite::params;
use ar_db::{Db, Settings, now};
use ar_subtitles::Subtitles;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};

#[derive(Clone, Default)]
struct Fake {
    searches: Arc<AtomicUsize>,
    downloads: Arc<AtomicUsize>,
    base: Arc<std::sync::OnceLock<String>>,
}

fn keyed(headers: &HeaderMap) -> Result<(), StatusCode> {
    if headers.get("api-key").and_then(|v| v.to_str().ok()) == Some("good-key") {
        Ok(())
    } else {
        Err(StatusCode::FORBIDDEN)
    }
}

async fn search(
    State(fake): State<Fake>,
    headers: HeaderMap,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Value>, StatusCode> {
    keyed(&headers)?;
    fake.searches.fetch_add(1, Ordering::SeqCst);
    assert_eq!(q.get("tmdb_id").map(String::as_str), Some("949"));
    let entry = |language: &str, release: &str, count: i64, file: i64, hi: bool| json!({"attributes": {"language": language, "release": release, "download_count": count, "hearing_impaired": hi, "files": [{"file_id": file}]}});
    Ok(Json(json!({"data": [
        entry("en", "Heat.1995.720p.WEB-OTHER", 9000, 1, false),
        entry("en", "Heat.1995.1080p.BluRay.x264-GRP", 40, 2, false),
        entry("en", "Heat.1995.1080p.BluRay.x264-GRP", 900, 3, true),
        entry("fr", "Heat.1995.FRENCH", 10, 4, false),
    ]})))
}

async fn login(headers: HeaderMap, Json(body): Json<Value>) -> Result<Json<Value>, StatusCode> {
    keyed(&headers)?;
    if body["password"] == "right" { Ok(Json(json!({"token": "tok"}))) } else { Err(StatusCode::UNAUTHORIZED) }
}

async fn download(
    State(fake): State<Fake>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Json<Value>, StatusCode> {
    keyed(&headers)?;
    if headers.get("authorization").and_then(|v| v.to_str().ok()) != Some("Bearer tok") {
        return Err(StatusCode::UNAUTHORIZED);
    }
    fake.downloads.fetch_add(1, Ordering::SeqCst);
    Ok(Json(json!({"link": format!("{}/file/{}", fake.base.get().unwrap(), body["file_id"])})))
}

async fn start() -> (Fake, String) {
    let fake = Fake::default();
    let app = Router::new()
        .route("/subtitles", get(search))
        .route("/login", post(login))
        .route("/download", post(download))
        .route("/infos/formats", get(|| async { Json(json!({})) }))
        .route(
            "/file/{id}",
            get(|axum::extract::Path(id): axum::extract::Path<i64>| async move {
                format!("1\n00:00:01,000 --> 00:00:02,000\nfile {id}\n")
            }),
        )
        .with_state(fake.clone());
    let listener = tokio::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    fake.base.set(base.clone()).unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (fake, base)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_wanted_languages_are_fetched_once_and_the_best_match_is_taken() {
    let (fake, base) = start().await;
    let db = Db::open_temp().unwrap();
    let data_dir = db.path().parent().unwrap().to_path_buf();
    let settings = Settings::load(db.clone()).unwrap();
    let catalog = Catalog::new(db.clone(), settings.clone(), &data_dir);
    let library = catalog.create_library("Movies", "movie", "keep", 1).unwrap();
    let item = {
        let conn = db.write();
        conn.execute(
            "INSERT INTO title (kind, library_id, name, sort_name, added_at) VALUES ('movie', ?1, 'Heat', 'heat', ?2)",
            params![library.id, now()],
        )
        .unwrap();
        conn.execute("INSERT INTO external_id (title_id, source, value) VALUES (1, 'tmdb_movie', '949')", []).unwrap();
        conn.execute(
            "INSERT INTO item (title_id, kind, state, state_changed_at) VALUES (1, 'movie', 'on_disk', ?1)",
            [now()],
        )
        .unwrap();
        let item = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO media_file (item_id, library_id, path, size_bytes, release_name, added_at)
             VALUES (?1, ?2, 'Heat (1995)/Heat (1995).mkv', 10, 'Heat.1995.1080p.BluRay.x264-GRP', ?3)",
            params![item, library.id, now()],
        )
        .unwrap();
        item
    };
    let folder = data_dir.join("libraries/Movies/Heat (1995)");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("Heat (1995).mkv"), b"video").unwrap();
    // German came with the download already.
    std::fs::write(folder.join("Heat (1995).de.srt"), b"schon da").unwrap();

    let subtitles = Subtitles::with_base(db.clone(), settings.clone(), catalog, &base);
    assert!(!subtitles.is_configured());
    settings.set("subtitles.enabled", json!(true)).unwrap();
    settings.set("subtitles.languages", json!("en, de, nl")).unwrap();
    settings.set("subtitles.opensubtitles_api_key", json!("good-key")).unwrap();
    settings.set("subtitles.opensubtitles_username", json!("ana")).unwrap();
    settings.set("subtitles.opensubtitles_password", json!("wrong")).unwrap();
    assert!(subtitles.is_configured());
    assert!(subtitles.test().await.unwrap_err().to_string().contains("sign-in is wrong"));
    settings.set("subtitles.opensubtitles_password", json!("right")).unwrap();
    assert!(subtitles.test().await.unwrap().contains("work"));

    // What came by the import is the old app's: nothing is written beside it (docs/takeover.md).
    db.write().execute("INSERT INTO hands_off_item (item_id, at) VALUES (?1, 1)", [item]).unwrap();
    let beside = || std::fs::read_dir(&folder).unwrap().count();
    assert!(subtitles.find_for_item(item).await.unwrap().written.is_empty());
    assert_eq!(subtitles.block_subtitles(item).unwrap(), 0);
    assert_eq!((beside(), fake.searches.load(Ordering::SeqCst)), (2, 0));
    db.write().execute("DELETE FROM hands_off_item", []).unwrap();

    let found = subtitles.find_for_item(item).await.unwrap();
    // English is written, Dutch does not exist yet, German was there and is not asked for.
    assert_eq!((found.written, found.missing), (vec!["en".to_string()], vec!["nl".to_string()]));
    // The one made for the same release and not for the hard of hearing wins over the most taken.
    assert_eq!(std::fs::read_to_string(folder.join("Heat (1995).en.srt")).unwrap().lines().last(), Some("file 2"));
    assert_eq!(std::fs::read_to_string(folder.join("Heat (1995).de.srt")).unwrap(), "schon da");

    // A second look asks only for what is still missing and downloads nothing.
    let again = subtitles.find_for_item(item).await.unwrap();
    assert_eq!((again.written.len(), again.missing), (0, vec!["nl".to_string()]));
    assert_eq!((fake.searches.load(Ordering::SeqCst), fake.downloads.load(Ordering::SeqCst)), (2, 1));
    assert_eq!(subtitles.recent_items(14).unwrap(), vec![item]);

    // The subtitle is wrong: it is deleted and not taken again. The next best is file 3, made for
    // the same release but for the hard of hearing.
    assert_eq!(subtitles.block_subtitles(item).unwrap(), 1);
    assert!(!folder.join("Heat (1995).en.srt").exists());
    let other = subtitles.find_for_item(item).await.unwrap();
    assert_eq!(other.written, vec!["en".to_string()]);
    assert_eq!(std::fs::read_to_string(folder.join("Heat (1995).en.srt")).unwrap().lines().last(), Some("file 3"));

    // With "only for the same release" on and both of those blocked, nothing is taken:
    // file 1 is for another release.
    subtitles.block_subtitles(item).unwrap();
    settings.set("subtitles.exact_only", json!(true)).unwrap();
    let none = subtitles.find_for_item(item).await.unwrap();
    assert!(none.written.is_empty() && none.missing.contains(&"en".to_string()));

    // A library with its own languages asks only for those.
    settings.set("subtitles.exact_only", json!(false)).unwrap();
    db.write().execute("UPDATE library SET subtitle_languages = 'fr'", []).unwrap();
    let french = subtitles.find_for_item(item).await.unwrap();
    assert_eq!((french.written, french.missing.len()), (vec!["fr".to_string()], 0));
}
