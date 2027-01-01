//! The catalogue against a fake TMDB server.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ar_catalog::{Catalog, CatalogError, DUAL_AUDIO, LibraryOptions, Tmdb, TypeSettings};
use ar_db::{Db, Settings};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};

#[derive(Clone, Default)]
struct Fake {
    image_hits: Arc<AtomicUsize>,
}

fn matrix() -> Value {
    json!({
        "id": 603, "title": "The Matrix", "original_title": "The Matrix",
        "overview": "A hacker learns what is real.", "release_date": "1999-03-31",
        "poster_path": "/poster603.jpg", "backdrop_path": "/back603.jpg",
        "runtime": 136, "status": "Released", "imdb_id": "tt0133093", "vote_average": 8.2
    })
}

async fn search(Query(q): Query<std::collections::HashMap<String, String>>) -> Result<Json<Value>, StatusCode> {
    if q.get("api_key").map(String::as_str) != Some("good-key") {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let results =
        if q.get("query").is_some_and(|s| s.to_lowercase().contains("matrix")) { vec![matrix()] } else { vec![] };
    Ok(Json(json!({"page": 1, "results": results})))
}

async fn movie(Path(id): Path<i64>) -> Result<Json<Value>, StatusCode> {
    if id == 603 { Ok(Json(matrix())) } else { Err(StatusCode::NOT_FOUND) }
}

/// A series with two seasons and specials. `extra` adds a third episode to season 2, as a later refresh would see.
fn show(q: &std::collections::HashMap<String, String>, extra: bool) -> Value {
    let mut body = json!({
        "id": 1396, "name": "Breaking Bad", "original_name": "Breaking Bad", "overview": "A teacher changes.",
        "first_air_date": "2008-01-20", "poster_path": "/bb.jpg", "status": "Returning Series",
        "episode_run_time": [47],
        "seasons": [{"season_number": 0, "episode_count": 1}, {"season_number": 1, "episode_count": 2}, {"season_number": 2, "episode_count": 2}],
        "external_ids": {"imdb_id": "tt0903747", "tvdb_id": 81189}
    });
    let episode = |s: i64, e: i64, date: Value| json!({"season_number": s, "episode_number": e, "name": format!("S{s}E{e}"), "air_date": date, "runtime": 47});
    for part in q.get("append_to_response").map(String::as_str).unwrap_or("").split(',') {
        let episodes = match part {
            "season/0" => vec![episode(0, 1, json!("2009-02-17"))],
            "season/1" => vec![episode(1, 1, json!("2008-01-20")), episode(1, 2, json!("2008-01-27"))],
            "season/2" => {
                let mut list = vec![episode(2, 1, json!("2009-03-08")), episode(2, 2, json!("2099-01-01"))];
                if extra {
                    list.push(episode(2, 3, Value::Null));
                }
                list
            }
            _ => continue,
        };
        body[part] = json!({"episodes": episodes});
    }
    body
}

async fn tv(
    State(fake): State<Fake>,
    Path(id): Path<i64>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Value>, StatusCode> {
    if id == 1396 {
        Ok(Json(show(&q, fake.image_hits.load(Ordering::SeqCst) > 100)))
    } else {
        Err(StatusCode::NOT_FOUND)
    }
}

async fn search_tv() -> Json<Value> {
    Json(
        json!({"results": [{"id": 1396, "name": "Breaking Bad", "first_air_date": "2008-01-20", "poster_path": "/bb.jpg"}]}),
    )
}

async fn find(Path(id): Path<String>, Query(q): Query<std::collections::HashMap<String, String>>) -> Json<Value> {
    Json(match (id.as_str(), q.get("external_source").map(String::as_str)) {
        ("81189", Some("tvdb_id")) => json!({"movie_results": [], "tv_results": [{"id": 1396}]}),
        ("tt0113277", Some("imdb_id")) => json!({"movie_results": [{"id": 949}], "tv_results": []}),
        _ => json!({"movie_results": [], "tv_results": []}),
    })
}

async fn image(State(fake): State<Fake>) -> Vec<u8> {
    fake.image_hits.fetch_add(1, Ordering::SeqCst);
    vec![0xFF, 0xD8, 0xFF]
}

async fn setup(key: &str) -> (Catalog, Fake, std::path::PathBuf) {
    let fake = Fake::default();
    let app = Router::new()
        .route("/3/search/movie", get(search))
        .route("/3/movie/{id}", get(movie))
        .route("/3/search/tv", get(search_tv))
        .route("/3/tv/{id}", get(tv))
        .route("/3/find/{id}", get(find))
        .route("/img/{size}/{file}", get(image))
        .with_state(fake.clone());
    let listener = tokio::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let db = Db::open_temp().unwrap();
    let data_dir = db.path().parent().unwrap().to_path_buf();
    let settings = Settings::load(db.clone()).unwrap();
    settings.set("metadata.tmdb_api_key", json!(key)).unwrap();
    let tmdb = Tmdb::with_bases(
        settings.clone(),
        data_dir.join("cache/images"),
        &format!("http://{addr}/3"),
        &format!("http://{addr}/img"),
    );
    (Catalog::new(db, settings, &data_dir).with_tmdb(tmdb), fake, data_dir)
}

#[tokio::test]
async fn search_add_and_read_a_movie() {
    let (catalog, _, data_dir) = setup("good-key").await;

    let found = catalog.tmdb().search_movies("matrix").await.unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].year(), Some(1999));
    assert!(catalog.tmdb().search_movies("   ").await.unwrap().is_empty());

    let profile = catalog.quality_profiles().unwrap()[0].id;
    let library = catalog.create_library("Movies", "movie", "keep", profile).unwrap();
    assert!(data_dir.join("libraries/Movies").is_dir());

    let title = catalog.add_movie(603, library.id).await.unwrap();
    assert_eq!(title.name, "The Matrix");
    assert_eq!(title.year, Some(1999));
    assert_eq!(title.retention, "keep");
    assert_eq!(title.external_ids["imdb"], "tt0133093");
    assert_eq!(title.items.len(), 1);
    assert_eq!(title.items[0].state, "not_on_disk");

    // Adding it again gives the same title, not a second one.
    let again = catalog.add_movie(603, library.id).await.unwrap();
    assert_eq!(again.id, title.id);
    assert_eq!(catalog.titles(Some("movie")).unwrap().len(), 1);
    assert_eq!(catalog.title_id_for("tmdb_movie", "603").unwrap(), Some(title.id));

    assert!(matches!(catalog.add_movie(1, library.id).await, Err(CatalogError::NotFound(_))));
}

#[tokio::test]
async fn a_bad_or_missing_key_is_reported_as_not_configured() {
    let (catalog, _, _) = setup("wrong-key").await;
    assert!(matches!(catalog.tmdb().search_movies("matrix").await, Err(CatalogError::NotConfigured(_))));

    let (catalog, _, _) = setup("").await;
    assert!(!catalog.tmdb().is_configured());
    assert!(matches!(catalog.tmdb().search_movies("matrix").await, Err(CatalogError::NotConfigured(_))));
}

#[tokio::test]
async fn images_are_fetched_once_and_bad_names_are_refused() {
    let (catalog, fake, data_dir) = setup("good-key").await;
    let (bytes, content_type) = catalog.tmdb().image("w342", "poster603.jpg").await.unwrap();
    assert_eq!(bytes, vec![0xFF, 0xD8, 0xFF]);
    assert_eq!(content_type, "image/jpeg");
    catalog.tmdb().image("w342", "poster603.jpg").await.unwrap();
    assert_eq!(fake.image_hits.load(Ordering::SeqCst), 1);
    assert!(data_dir.join("cache/images/w342/poster603.jpg").is_file());

    for (size, file) in
        [("w342", "../../alphareign.db"), ("w342", "..jpg"), ("w342", "a/b.jpg"), ("w1", "x.jpg"), ("w342", "x.exe")]
    {
        assert!(matches!(catalog.tmdb().image(size, file).await, Err(CatalogError::Invalid(_))), "{size} {file}");
    }
}

#[tokio::test]
async fn library_rules() {
    let (catalog, _, _) = setup("good-key").await;
    let profile = catalog.quality_profiles().unwrap()[0].id;

    // Just-in-time is refused while the master switch is off.
    assert!(matches!(catalog.create_library("JIT", "movie", "jit", profile), Err(CatalogError::Invalid(_))));
    catalog.settings().set("jit.enabled", json!(true)).unwrap();
    let jit = catalog.create_library("JIT", "movie", "jit", profile).unwrap();
    assert_eq!(jit.retention, "jit");

    // Music always keeps its files.
    assert!(matches!(catalog.create_library("Music", "music", "jit", profile), Err(CatalogError::Invalid(_))));
    // Names must be unique, whatever the case.
    assert!(matches!(catalog.create_library("jit", "movie", "keep", profile), Err(CatalogError::Invalid(_))));

    let title = catalog.add_movie(603, jit.id).await.unwrap();
    assert_eq!(title.retention, "jit");
    assert!(matches!(catalog.delete_library(jit.id), Err(CatalogError::Invalid(_))));

    let series = catalog.create_library("Shows", "series", "keep", profile).unwrap();
    assert!(matches!(catalog.add_movie(603, series.id).await, Err(CatalogError::Invalid(_))));
    catalog.delete_library(series.id).unwrap();
}

#[tokio::test]
async fn a_series_is_added_with_every_episode_and_refreshed_in_place() {
    let (catalog, fake, _) = setup("good-key").await;
    let found = catalog.tmdb().search_shows("breaking").await.unwrap();
    assert_eq!((found[0].name.as_str(), found[0].year()), ("Breaking Bad", Some(2008)));

    let profile = catalog.quality_profiles().unwrap()[0].id;
    let movies = catalog.create_library("Movies", "movie", "keep", profile).unwrap();
    assert!(matches!(catalog.add_series(1396, movies.id).await, Err(CatalogError::Invalid(_))));
    let library = catalog.create_library("Shows", "series", "keep", profile).unwrap();

    let title = catalog.add_series(1396, library.id).await.unwrap();
    assert_eq!((title.kind.as_str(), title.year, title.runtime_minutes), ("series", Some(2008), Some(47)));
    assert_eq!(title.external_ids["tvdb"], "81189");
    assert_eq!(title.external_ids["imdb"], "tt0903747");
    let numbers: Vec<_> = title.items.iter().map(|i| (i.season_number.unwrap(), i.episode_number.unwrap())).collect();
    assert_eq!(numbers, [(0, 1), (1, 1), (1, 2), (2, 1), (2, 2)]);
    let today = ar_catalog::today();
    assert!(title.items[1].has_aired(&today));
    assert!(!title.items[4].has_aired(&today), "an episode dated 2099 has not aired");

    // Adding again gives the same title.
    assert_eq!(catalog.add_series(1396, library.id).await.unwrap().id, title.id);
    let summary = &catalog.titles(Some("series")).unwrap()[0];
    assert_eq!((summary.episode_count, summary.episodes_on_disk), (4, 0), "specials are not counted");

    // Nothing new yet; then the source gains an episode.
    assert_eq!(catalog.refresh_series(title.id).await.unwrap(), 0);
    fake.image_hits.store(101, Ordering::SeqCst);
    assert_eq!(catalog.refresh_series(title.id).await.unwrap(), 1);
    let refreshed = catalog.title(title.id).unwrap();
    assert_eq!(refreshed.items.len(), 6);
    assert!(!refreshed.items[5].has_aired(&today), "an episode without a date has not aired");
    assert!(catalog.series_due_for_refresh(-10).unwrap().contains(&title.id));
    assert!(catalog.series_due_for_refresh(3600).unwrap().is_empty());
}

#[tokio::test]
async fn quality_profiles_can_be_made_changed_and_removed() {
    use ar_catalog::QualityProfileInput;
    let (catalog, _, _) = setup("good-key").await;
    let input = |name: &str, qualities: &[&str], cutoff: Option<&str>| QualityProfileInput {
        name: name.into(),
        qualities: qualities.iter().map(|q| q.to_string()).collect(),
        cutoff: cutoff.map(str::to_string),
        upgrades_allowed: true,
        min_format_score: 0,
        format_scores: [(7, 100)].into(),
    };
    let made =
        catalog.save_quality_profile(None, &input("Mine", &["WEB-1080p", "WEB-720p"], Some("WEB-1080p"))).unwrap();
    assert_eq!((made.qualities.len(), made.cutoff.as_deref(), made.upgrades_allowed), (2, Some("WEB-1080p"), true));
    assert_eq!(made.format_scores[&7], 100);

    let bad = |i: QualityProfileInput| matches!(catalog.save_quality_profile(None, &i), Err(CatalogError::Invalid(_)));
    assert!(bad(input("mine", &["WEB-1080p"], None)), "names are unique whatever the case");
    assert!(bad(input("Empty", &[], None)));
    assert!(bad(input("Typo", &["WEB-1081p"], None)));
    assert!(bad(input("Twice", &["DVD", "DVD"], None)));
    assert!(bad(input("Cutoff", &["DVD"], Some("WEB-1080p"))));

    let changed = catalog.save_quality_profile(Some(made.id), &input("Mine", &["WEB-720p"], None)).unwrap();
    assert_eq!((changed.qualities, changed.cutoff), (vec!["WEB-720p".to_string()], None));

    // A profile a library uses cannot be removed.
    catalog.create_library("Movies", "movie", "keep", made.id).unwrap();
    assert!(matches!(catalog.delete_quality_profile(made.id), Err(CatalogError::Invalid(_))));
    let spare = catalog.save_quality_profile(None, &input("Spare", &["DVD"], None)).unwrap();
    catalog.delete_quality_profile(spare.id).unwrap();
    assert!(matches!(catalog.quality_profile(spare.id), Err(CatalogError::NotFound(_))));
}

#[tokio::test]
async fn one_library_of_each_kind_is_the_default() {
    let (catalog, _fake, _dir) = setup("good-key").await;
    let movies = catalog.create_library("Movies", "movie", "keep", 1).unwrap();
    let kids = catalog.create_library("Kids Movies", "movie", "keep", 1).unwrap();
    let series = catalog.create_library("Series", "series", "keep", 1).unwrap();
    // The first of a kind is the default; a second one of the kind is not.
    assert!(movies.is_default && series.is_default && !kids.is_default);
    assert_eq!(catalog.default_library("movie").unwrap().unwrap().id, movies.id);
    assert!(catalog.default_library("music").unwrap().is_none());

    // The default can be given to another library of the kind, and only one has it.
    assert!(catalog.set_default_library(kids.id).unwrap().is_default);
    assert!(!catalog.library(movies.id).unwrap().is_default);
    assert!(catalog.library(series.id).unwrap().is_default);

    // When the default goes, the library that is left takes over.
    catalog.delete_library(kids.id).unwrap();
    assert!(catalog.library(movies.id).unwrap().is_default);

    assert!(Catalog::library_fits("series", "anime") && Catalog::library_fits("artist", "music"));
    assert!(!Catalog::library_fits("movie", "series") && !Catalog::library_fits("series", "movie"));
}

#[tokio::test]
async fn a_library_is_made_with_its_own_folder_and_settings() {
    let (catalog, _fake, data_dir) = setup("good-key").await;
    catalog.settings().set("jit.enabled", json!(true)).unwrap();
    let series = catalog.create_library("Series", "series", "keep", 1).unwrap();
    assert_eq!(series.folder, "Series");
    assert!(series.season_folders && !series.by_season && series.keep_ahead.is_none());

    let options = LibraryOptions {
        folder: Some(" Kids\\Series/ ".into()),
        keep_ahead: Some(5),
        season_folders: Some(false),
        by_season: Some(true),
        make_default: true,
        ..Default::default()
    };
    let kids = catalog.create_library_with("Kids Series", "series", "jit", 1, &options).unwrap();
    assert_eq!(kids.folder, "Kids/Series");
    assert!(data_dir.join("libraries/Kids/Series").is_dir());
    assert!(!kids.season_folders && kids.by_season && kids.is_default);
    assert_eq!(kids.keep_ahead, Some(5));
    assert!(!catalog.library(series.id).unwrap().is_default);

    // A folder that leaves the media folder, is the downloads folder, or lies in another library is refused.
    for bad in ["../outside", "/srv/media", "C:\\Media", "downloads/x", "Kids/Series/More", "kids", "a/./b", "what?"] {
        let options = LibraryOptions { folder: Some(bad.into()), ..Default::default() };
        let refused = catalog.create_library_with("Other", "series", "keep", 1, &options);
        assert!(matches!(refused, Err(CatalogError::Invalid(_))), "{bad}");
    }
    // A music library has no seasons.
    let options = LibraryOptions { by_season: Some(true), ..Default::default() };
    assert!(catalog.create_library_with("Music", "music", "keep", 1, &options).is_err());

    // A new name leaves the folder where it is, and a name that is taken is refused.
    let renamed = catalog.rename_library(kids.id, "Children").unwrap();
    assert_eq!((renamed.name.as_str(), renamed.folder.as_str()), ("Children", "Kids/Series"));
    assert!(catalog.rename_library(kids.id, "series").is_err());
}

#[tokio::test]
async fn each_type_of_library_keeps_only_its_own_settings() {
    let (catalog, _fake, _dir) = setup("good-key").await;
    // An anime library starts with AniDB and absolute numbers on, and takes any sound.
    let anime = catalog.create_library("Anime", "anime", "keep", 1).unwrap();
    assert_eq!(anime.type_settings, TypeSettings::default());
    assert!(anime.uses_anidb() && anime.release_preferences().is_empty() && anime.release_required().is_empty());

    let wanted = TypeSettings {
        dual_audio: "prefer".into(),
        anidb: false,
        absolute_numbers: false,
        max_gb: Some(3),
        // These belong to other types and are dropped.
        search_after_days: Some(30),
        write_tags: Some(false),
        ..Default::default()
    };
    let saved = catalog.set_type_settings(anime.id, &wanted).unwrap();
    assert!(!saved.uses_anidb() && !saved.type_settings.absolute_numbers);
    assert_eq!(saved.type_settings.max_gb, Some(3));
    assert_eq!((saved.type_settings.search_after_days, saved.type_settings.write_tags), (None, None));
    // The dub goes before the library's own list; required, it is a requirement.
    catalog.set_release_preferences(anime.id, &["SubsPlease".to_string()], &[], true).unwrap();
    assert_eq!(catalog.library(anime.id).unwrap().release_preferences(), [DUAL_AUDIO, "SubsPlease"]);
    let required = TypeSettings { dual_audio: "require".into(), ..Default::default() };
    let saved = catalog.set_type_settings(anime.id, &required).unwrap();
    assert_eq!(saved.release_required(), [DUAL_AUDIO]);
    assert_eq!(saved.release_preferences(), ["SubsPlease"]);
    assert!(
        catalog.set_type_settings(anime.id, &TypeSettings { dual_audio: "loud".into(), ..Default::default() }).is_err()
    );

    // A series library has no dub setting and no AniDB, whatever is sent.
    let series = catalog.create_library("Series", "series", "keep", 1).unwrap();
    let saved = catalog.set_type_settings(series.id, &wanted).unwrap();
    assert!(!saved.uses_anidb() && saved.release_preferences().is_empty());
    assert_eq!(saved.type_settings.dual_audio, "any");

    // A movie library is made with its own wait, and a music library with its own album kinds.
    let options = LibraryOptions {
        type_settings: Some(TypeSettings { search_after_days: Some(60), max_gb: Some(0), ..Default::default() }),
        ..Default::default()
    };
    let kids = catalog.create_library_with("Kids Movies", "movie", "keep", 1, &options).unwrap();
    assert_eq!((kids.type_settings.search_after_days, kids.type_settings.max_gb), (Some(60), Some(0)));
    assert!(
        catalog
            .set_type_settings(kids.id, &TypeSettings { search_after_days: Some(999), ..Default::default() })
            .is_err()
    );
    let music = catalog.create_library("Music", "music", "keep", 1).unwrap();
    let live = TypeSettings {
        album_kinds: Some(" album, live ".into()),
        check_complete: Some(false),
        max_gb: Some(5),
        ..Default::default()
    };
    let saved = catalog.set_type_settings(music.id, &live).unwrap();
    assert_eq!(saved.type_settings.album_kinds.as_deref(), Some("album, live"));
    assert_eq!((saved.type_settings.check_complete, saved.type_settings.max_gb), (Some(false), None));
}

#[tokio::test]
async fn tvdb_and_imdb_ids_are_found_at_tmdb() {
    let (catalog, _, _) = setup("good-key").await;
    let tmdb = catalog.tmdb();
    assert_eq!(tmdb.find("tvdb", "81189").await.unwrap(), (vec![], vec![1396]));
    assert_eq!(tmdb.find("imdb", "tt0113277").await.unwrap(), (vec![949], vec![]));
    assert_eq!(tmdb.find("imdb", "tt0000001").await.unwrap(), (vec![], vec![]));
    assert_eq!(tmdb.find("tvdb", " ").await.unwrap(), (vec![], vec![]));
    assert!(tmdb.find("anidb", "1").await.is_err());
}

#[test]
fn a_film_that_is_not_out_is_refreshed_every_day_and_one_that_is_once_a_month() {
    let db = ar_db::Db::open_temp().unwrap();
    let settings = ar_db::Settings::load(db.clone()).unwrap();
    let catalog = ar_catalog::Catalog::new(db.clone(), settings, db.path().parent().unwrap());
    db.write()
        .execute_batch(
            "INSERT INTO title (id, kind, name, sort_name, status, added_at, refreshed_at) VALUES
               (1, 'movie', 'Made Up One', 'one', 'In Production', 1, unixepoch() - 90000),
               (2, 'movie', 'Made Up Two', 'two', 'In Production', 1, unixepoch() - 80000),
               (3, 'movie', 'Made Up Three', 'three', 'Released', 1, unixepoch() - 90000),
               (4, 'movie', 'Made Up Four', 'four', 'Released', 1, unixepoch() - 31 * 86400);",
        )
        .unwrap();
    assert_eq!(catalog.titles_due_for_refresh().unwrap(), [4, 1]);
}
