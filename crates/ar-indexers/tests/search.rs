//! The search step against a fake Newznab indexer.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use ar_catalog::Catalog;
use ar_db::rusqlite::params;
use ar_db::{Db, Settings, now};
use ar_indexers::{Indexers, SearchOutcome};
use ar_jobs::Jobs;
use ar_lifecycle::{ItemState, Lifecycle};
use axum::Router;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::routing::get;

#[derive(Clone, Default)]
struct Fake {
    calls: Arc<AtomicUsize>,
    broken: Arc<AtomicBool>,
    empty: Arc<AtomicBool>,
    /// The ALPHA release of episode 3 of the groups series has come out.
    late: Arc<AtomicBool>,
    /// The indexer also has a French dub of the movie, in the best quality.
    dubs: Arc<AtomicBool>,
    /// How many times a whole season was asked for, by season with no episode.
    season_asks: Arc<AtomicUsize>,
    /// When each movie search came in.
    movie_asks: Arc<std::sync::Mutex<Vec<std::time::Instant>>>,
    /// How long each answer takes, in milliseconds.
    delay_ms: Arc<std::sync::atomic::AtomicU64>,
    /// How many more releases of the movie the indexer has, all alike.
    many: Arc<AtomicUsize>,
}

const GB: u64 = 1024 * 1024 * 1024;

fn item(title: &str, guid: &str, size: u64) -> String {
    format!(
        "<item><title>{title}</title><guid>{guid}</guid><link>http://indexer.test/get/{guid}</link>\
         <pubDate>Wed, 21 Jan 2026 10:00:00 +0000</pubDate>\
         <newznab:attr name=\"size\" value=\"{size}\"/></item>"
    )
}

async fn api(
    State(fake): State<Fake>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> (StatusCode, String) {
    fake.calls.fetch_add(1, Ordering::SeqCst);
    if q.get("t").map(String::as_str) == Some("movie") {
        fake.movie_asks.lock().unwrap().push(std::time::Instant::now());
    }
    let delay = fake.delay_ms.load(Ordering::SeqCst);
    if delay > 0 {
        tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
    }
    if fake.broken.load(Ordering::SeqCst) {
        return (StatusCode::INTERNAL_SERVER_ERROR, "down".into());
    }
    if q.get("apikey").map(String::as_str) != Some("key") {
        return (StatusCode::OK, r#"<error code="100" description="Incorrect user credentials"/>"#.into());
    }
    let tvdb = q.get("tvdbid").map(String::as_str);
    if q.get("t").map(String::as_str) == Some("tvsearch") && !q.contains_key("ep") {
        fake.season_asks.fetch_add(1, Ordering::SeqCst);
    }
    // Made-up series for the season pack tests: (tvdb id, season, pack, single episodes).
    let packs: &[(&str, &str, &str, &str)] = &[
        ("701", "1", "Lesser.Pack.Show.S01.1080p.HDTV.x264-PACK", "Lesser.Pack.Show.S01E0{}.1080p.BluRay.x264-EP"),
        ("702", "1", "Better.Pack.Show.S01.1080p.BluRay.x264-PACK", "Better.Pack.Show.S01E0{}.1080p.WEB-DL.x264-EP"),
        ("703", "1", "Airing.Show.S01.1080p.BluRay.x264-PACK", "Airing.Show.S01E0{}.1080p.WEB-DL.x264-EP"),
        ("809", "1", "Made.Up.Number.S01.1080p.BluRay.x264-PACK", ""),
        ("808", "2", "Made.Up.Anime.S02.1080p.WEB-DL.x264-GRP", ""),
        // One episode named with its season after it, the way some anime groups do.
        (
            "704",
            "1",
            "[Moe-Raws] Made Up Show #05 S01 (AT-X 1920x1080 x264 AAC)",
            "[Moe-Raws] Made Up Show #05 S01 (AT-X 1920x1080 x264 AAC)",
        ),
    ];
    if q.get("t").map(String::as_str) == Some("tvsearch")
        && let Some((_, _, pack, single)) = packs
            .iter()
            .find(|(id, season, ..)| Some(*id) == tvdb && q.get("season").map(String::as_str) == Some(*season))
    {
        let body = match q.get("ep") {
            None => item(pack, &format!("pack-{pack}"), 6 * GB),
            Some(_) if single.is_empty() => String::new(),
            Some(episode) => {
                let name = single.replace("{}", episode);
                item(&name, &format!("ep-{name}"), GB)
            }
        };
        return (StatusCode::OK, format!("<rss xmlns:newznab=\"x\"><channel>{body}</channel></rss>"));
    }
    let body = match q.get("t").map(String::as_str) {
        Some("caps") => return (StatusCode::OK, "<caps><server title=\"fake\"/></caps>".into()),
        Some("movie")
            if q.get("imdbid").map(String::as_str) == Some("0113277") && !fake.empty.load(Ordering::SeqCst) =>
        {
            [
                item("Heat.1995.720p.BluRay.x264-LOW", "g720", 5 * GB),
                item("Heat.1995.1080p.BluRay.x264-BEST", "g1080", 12 * GB),
                item("Heat.1995.1080p.WEB-DL.x264-WEB", "gweb", 8 * GB),
                item("Heat.1995.2160p.UHD.BluRay.x265-BIG", "g2160", 60 * GB),
                (0..fake.many.load(Ordering::SeqCst))
                    .map(|n| item(&format!("Heat.1995.1080p.WEB-DL.x264-G{n}"), &format!("gmany{n}"), 8 * GB))
                    .collect::<String>(),
                item("Heat.2.2027.1080p.BluRay.x264-SEQUEL", "gother", 12 * GB),
                if fake.dubs.load(Ordering::SeqCst) {
                    item("Heat.1995.FRENCH.1080p.BluRay.REMUX.AVC-DUB", "gdub", 30 * GB)
                } else {
                    String::new()
                },
            ]
            .concat()
        }
        Some("tvsearch")
            if q.get("tvdbid").map(String::as_str) == Some("81189")
                && q.get("season").map(String::as_str) == Some("1") =>
        {
            // A search for the whole season, with no episode, finds the pack.
            let Some(episode) = q.get("ep").cloned() else {
                return (
                    StatusCode::OK,
                    format!(
                        "<rss xmlns:newznab=\"x\"><channel>{}</channel></rss>",
                        item("Breaking.Bad.S01.1080p.BluRay.x264-PACK", "pack", 30 * GB)
                    ),
                );
            };
            [
                item(&format!("Breaking.Bad.S01E0{episode}.1080p.BluRay.x264-EP"), &format!("ep{episode}"), GB),
                item("Breaking.Bad.S01.1080p.BluRay.x264-PACK", "pack", 30 * GB),
                item(
                    &format!("Breaking.Bad.S01E0{episode}E09.1080p.BluRay.x264-DOUBLE"),
                    &format!("double{episode}"),
                    2 * GB,
                ),
                item("Breaking.Good.S01E01.1080p.BluRay.x264-OTHER", "other", GB),
            ]
            .concat()
        }
        // A series that three groups release. ALPHA is late with episode 3.
        Some("tvsearch") if q.get("tvdbid").map(String::as_str) == Some("555") => {
            // The groups post no season packs.
            let Some(episode) = q.get("ep").cloned() else {
                return (StatusCode::OK, "<rss xmlns:newznab=\"x\"><channel></channel></rss>".to_string());
            };
            let mut items = vec![
                item(&format!("Groups.S01E0{episode}.1080p.WEB-DL.x264-BETA"), &format!("beta{episode}"), GB),
                item(
                    &format!("Groups.S01E0{episode}.1080p.WEB-DL.Dual.Audio.x264-GAMMA"),
                    &format!("gamma{episode}"),
                    GB,
                ),
                item(&format!("Groups.S01E0{episode}.1080p.WEB-DL.x264-DELTA"), &format!("delta{episode}"), GB),
            ];
            if episode != "3" || fake.late.load(Ordering::SeqCst) {
                items.push(item(
                    &format!("Groups.S01E0{episode}.1080p.WEB-DL.x264-ALPHA"),
                    &format!("alpha{episode}"),
                    GB,
                ));
            }
            items.concat()
        }
        // The feed: the newest releases, with no words to search for.
        Some("search") if !q.contains_key("q") && fake.late.load(Ordering::SeqCst) => [
            item("Heat.1995.1080p.BluRay.x264-FEED", "gfeed", 12 * GB),
            item("Some.Other.Movie.2020.1080p.BluRay.x264-NOPE", "gnope", 12 * GB),
        ]
        .concat(),
        _ => String::new(),
    };
    (StatusCode::OK, format!("<rss xmlns:newznab=\"x\"><channel>{body}</channel></rss>"))
}

struct World {
    db: Db,
    jobs: Jobs,
    lifecycle: Lifecycle,
    indexers: Indexers,
    fake: Fake,
    url: String,
    item: i64,
}

async fn world() -> World {
    let fake = Fake::default();
    let app = Router::new().route("/api", get(api)).with_state(fake.clone());
    let listener = tokio::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let db = Db::open_temp().unwrap();
    let data_dir = db.path().parent().unwrap().to_path_buf();
    let settings = Settings::load(db.clone()).unwrap();
    let jobs = Jobs::new(db.clone(), 1);
    let catalog = Catalog::new(db.clone(), settings.clone(), &data_dir);
    let lifecycle = Lifecycle::new(db.clone(), settings, jobs.clone(), catalog.clone());
    let indexers = Indexers::new(db.clone(), jobs.clone(), catalog.clone(), lifecycle.clone());

    // An "HD-1080p" library: 2160p and 720p are not allowed.
    // These tests are about a profile that allows 1080p and nothing else.
    db.write()
        .execute(
            "UPDATE quality_profile SET cutoff = NULL, upgrades_allowed = 0,
                    qualities = '[\"Remux-1080p\",\"Bluray-1080p\",\"WEB-1080p\",\"HDTV-1080p\"]' WHERE id = 2",
            [],
        )
        .unwrap();
    let library = catalog.create_library("Movies", "movie", "keep", 2).unwrap().id;
    let item = {
        let conn = db.write();
        conn.execute("INSERT INTO user (username, role, created_at) VALUES ('ana', 'user', ?1)", [now()]).unwrap();
        conn.execute(
            "INSERT INTO title (kind, library_id, name, sort_name, year, added_at) VALUES ('movie', ?1, 'Heat', 'heat', 1995, ?2)",
            params![library, now()],
        )
        .unwrap();
        let title = conn.last_insert_rowid();
        conn.execute("INSERT INTO external_id (title_id, source, value) VALUES (?1, 'imdb', 'tt0113277')", [title])
            .unwrap();
        conn.execute(
            "INSERT INTO item (title_id, kind, state_changed_at) VALUES (?1, 'movie', ?2)",
            params![title, now()],
        )
        .unwrap();
        conn.last_insert_rowid()
    };
    lifecycle.request_title(1, false, 1).unwrap();
    World { db, jobs, lifecycle, indexers, fake, url, item }
}

impl World {
    fn queued(&self, kind: &str) -> usize {
        self.jobs.list(100).unwrap().iter().filter(|j| j.kind == kind && j.state == "queued").count()
    }
}

#[tokio::test]
async fn the_best_allowed_release_is_grabbed() {
    let w = world().await;
    w.indexers.test("newznab", &w.url, "key", None).await.unwrap();
    assert!(w.indexers.test("newznab", &w.url, "wrong", None).await.is_err());
    w.indexers.create("newznab", "Fake", &w.url, "key").unwrap();

    let outcome = w.indexers.search_item(w.item, 0).await.unwrap();
    let SearchOutcome::Grabbed { download_id, release_title, .. } = outcome else {
        panic!("expected a grab, got {outcome:?}")
    };
    assert_eq!(release_title, "Heat.1995.1080p.BluRay.x264-BEST");
    assert_eq!(w.lifecycle.item_state(w.item).unwrap(), ItemState::Downloading);
    assert_eq!(w.queued("download"), 1);

    let releases = w.indexers.releases(w.item).unwrap();
    assert_eq!(releases.len(), 5);
    assert!(releases[0].grabbed_at.is_some());
    let why = |guid_title: &str| {
        releases.iter().find(|r| r.title.contains(guid_title)).unwrap().rejected_reason.clone().unwrap_or_default()
    };
    assert!(why("2160p").contains("not in the quality profile"));
    assert!(why("720p").contains("not in the quality profile"));
    assert!(why("Heat.2").contains("different title"));

    // The download fails: that release is blocked and the next best one is grabbed without a new search.
    let calls = w.fake.calls.load(Ordering::SeqCst);
    w.indexers.download_failed(download_id, "too many missing articles", ar_indexers::Blame::Release).unwrap();
    assert_eq!(w.fake.calls.load(Ordering::SeqCst), calls);
    assert_eq!(w.lifecycle.item_state(w.item).unwrap(), ItemState::Downloading);
    let grabbed: Vec<String> =
        w.indexers.releases(w.item).unwrap().into_iter().filter(|r| r.grabbed_at.is_some()).map(|r| r.title).collect();
    assert!(grabbed.contains(&"Heat.1995.1080p.WEB-DL.x264-WEB".to_string()));
    let blocked: i64 = w.db.read().unwrap().query_row("SELECT count(*) FROM blocklist", [], |r| r.get(0)).unwrap();
    assert_eq!(blocked, 1);

    // The second one fails too: nothing is left, so a new search is queued.
    let second: i64 = w.db.read().unwrap().query_row("SELECT max(id) FROM download", [], |r| r.get(0)).unwrap();
    w.indexers.download_failed(second, "password protected", ar_indexers::Blame::Release).unwrap();
    assert_eq!(w.lifecycle.item_state(w.item).unwrap(), ItemState::Wanted);
    assert_eq!(w.queued("search_item"), 2, "the first request's search and the new one");
}

#[tokio::test]
async fn nothing_found_makes_the_item_unavailable_and_queues_a_retry() {
    let w = world().await;
    w.indexers.create("newznab", "Fake", &w.url, "key").unwrap();
    w.fake.empty.store(true, Ordering::SeqCst);

    let outcome = w.indexers.search_item(w.item, 0).await.unwrap();
    assert_eq!(outcome, SearchOutcome::NothingFound { found: 0, retry_in_secs: 900 });
    assert_eq!(w.lifecycle.item_state(w.item).unwrap(), ItemState::Unavailable);
    let retry =
        w.jobs.list(10).unwrap().into_iter().find(|j| j.kind == "search_item" && j.run_at > now() + 800).unwrap();
    assert_eq!(retry.state, "queued");

    // The retry finds it once the indexer has it.
    w.fake.empty.store(false, Ordering::SeqCst);
    assert!(matches!(w.indexers.search_item(w.item, 1).await.unwrap(), SearchOutcome::Grabbed { .. }));
    assert_eq!(w.lifecycle.item_state(w.item).unwrap(), ItemState::Downloading);
    // A search for an item that is no longer wanted does nothing.
    assert_eq!(w.indexers.search_item(w.item, 0).await.unwrap(), SearchOutcome::NotWanted);
}

#[tokio::test]
async fn a_failing_indexer_backs_off_and_recovers() {
    let w = world().await;
    let indexer = w.indexers.create("newznab", "Fake", &w.url, "key").unwrap();
    assert!(indexer.has_api_key);
    w.fake.broken.store(true, Ordering::SeqCst);

    w.indexers.search_item(w.item, 0).await.unwrap();
    let failed = w.indexers.get(indexer.id).unwrap();
    assert_eq!(failed.failures, 1);
    assert!(failed.disabled_until.unwrap() > now());
    assert!(failed.last_error.unwrap().contains("500"));

    // While it backs off it is not asked at all.
    let calls = w.fake.calls.load(Ordering::SeqCst);
    w.indexers.search_item(w.item, 1).await.unwrap();
    assert_eq!(w.fake.calls.load(Ordering::SeqCst), calls);

    // Saving the indexer clears the back-off; a good answer keeps it clear.
    w.fake.broken.store(false, Ordering::SeqCst);
    w.indexers.update(indexer.id, "Fake", &w.url, None, true).unwrap();
    assert!(matches!(w.indexers.search_item(w.item, 2).await.unwrap(), SearchOutcome::Grabbed { .. }));
    assert_eq!(w.indexers.get(indexer.id).unwrap().failures, 0);
}

#[tokio::test]
async fn an_episode_is_searched_by_tvdb_id_and_only_a_single_episode_release_is_taken() {
    let w = world().await;
    w.indexers.create("newznab", "Fake", &w.url, "key").unwrap();
    let catalog_library: i64 =
        w.db.read().unwrap().query_row("SELECT id FROM library LIMIT 1", [], |r| r.get(0)).unwrap();
    let episode = {
        let conn = w.db.write();
        conn.execute("UPDATE library SET kind = 'series' WHERE id = ?1", [catalog_library]).unwrap();
        conn.execute(
            "INSERT INTO title (kind, library_id, name, sort_name, year, added_at) VALUES ('series', ?1, 'Breaking Bad', 'breaking bad', 2008, ?2)",
            params![catalog_library, now()],
        )
        .unwrap();
        let title = conn.last_insert_rowid();
        conn.execute("INSERT INTO external_id (title_id, source, value) VALUES (?1, 'tvdb', '81189')", [title])
            .unwrap();
        conn.execute(
            "INSERT INTO item (title_id, kind, season_number, episode_number, air_date, state, state_changed_at)
             VALUES (?1, 'episode', 1, 2, '2008-01-27', 'wanted', ?2)",
            params![title, now()],
        )
        .unwrap();
        conn.last_insert_rowid()
    };

    let outcome = w.indexers.search_item(episode, 0).await.unwrap();
    let SearchOutcome::Grabbed { release_title, .. } = outcome else { panic!("expected a grab, got {outcome:?}") };
    assert_eq!(release_title, "Breaking.Bad.S01E02.1080p.BluRay.x264-EP");
    let releases = w.indexers.releases(episode).unwrap();
    let why = |part: &str| {
        releases.iter().find(|r| r.title.contains(part)).unwrap().rejected_reason.clone().unwrap_or_default()
    };
    // The season pack and the double episode are allowed, but the single episode was taken.
    assert_eq!(why("PACK"), "");
    assert_eq!(why("DOUBLE"), "");
    assert!(why("Good").contains("different series"));
}

#[tokio::test]
async fn a_person_can_look_first_and_pick_a_release_the_rules_rejected() {
    let w = world().await;
    w.indexers.create("newznab", "Fake", &w.url, "key").unwrap();

    // Looking stores the releases and grabs nothing.
    assert_eq!(w.indexers.search_only(w.item).await.unwrap(), 5);
    assert_eq!(w.lifecycle.item_state(w.item).unwrap(), ItemState::Wanted);
    assert_eq!(w.queued("download"), 0);

    // The 2160p release is not in the profile, but a person may still choose it.
    let releases = w.indexers.releases(w.item).unwrap();
    let uhd = releases.iter().find(|r| r.title.contains("2160p")).unwrap();
    assert!(uhd.rejected_reason.is_some());
    let outcome = w.indexers.grab_release(uhd.id).unwrap();
    assert!(matches!(outcome, SearchOutcome::Grabbed { ref release_title, .. } if release_title.contains("2160p")));
    assert_eq!(w.lifecycle.item_state(w.item).unwrap(), ItemState::Downloading);
    assert_eq!(w.queued("download"), 1);

    // A second pick is refused while one is downloading.
    let other = releases.iter().find(|r| r.title.contains("WEB-DL")).unwrap();
    assert!(w.indexers.grab_release(other.id).is_err());

    // After it fails it is on the blocklist, and AlphaReign does not take it again by itself.
    let download: i64 = w.db.read().unwrap().query_row("SELECT max(id) FROM download", [], |r| r.get(0)).unwrap();
    w.indexers.download_failed(download, "damaged", ar_indexers::Blame::Release).unwrap();
    let blocked = w.indexers.blocklist(10).unwrap();
    assert_eq!((blocked.len(), blocked[0].title_name.as_deref()), (1, Some("Heat")));
    assert!(blocked[0].reason.contains("damaged"));

    // A person who picks it again goes before the blocklist: it comes off and is tried once more.
    let by_hand: i64 = {
        // The search that followed the failure may have taken another release; stop that first.
        let conn = w.db.write();
        conn.execute("UPDATE download SET state = 'cancelled' WHERE state = 'queued'", []).unwrap();
        conn.execute("UPDATE item SET state = 'wanted' WHERE id = ?1", [w.item]).unwrap();
        drop(conn);
        match w.indexers.grab_release(uhd.id).unwrap() {
            SearchOutcome::Grabbed { download_id, .. } => download_id,
            other => panic!("expected a grab, got {other:?}"),
        }
    };
    assert!(w.indexers.blocklist(10).unwrap().is_empty());
    let marked: bool =
        w.db.read().unwrap().query_row("SELECT by_hand FROM download WHERE id = ?1", [by_hand], |r| r.get(0)).unwrap();
    assert!(marked);
    w.indexers.download_failed(by_hand, "damaged again", ar_indexers::Blame::Release).unwrap();
    let blocked = w.indexers.blocklist(10).unwrap();
    w.indexers.unblock(blocked[0].id).unwrap();
    assert!(w.indexers.blocklist(10).unwrap().is_empty());
    assert!(w.indexers.unblock(blocked[0].id).is_err());
}

#[tokio::test]
async fn custom_formats_order_releases_of_one_quality_and_enforce_a_minimum() {
    use ar_catalog::QualityProfileInput;
    use ar_indexers::{Condition, CustomFormat};
    let w = world().await;
    w.indexers.create("newznab", "Fake", &w.url, "key").unwrap();
    let condition = |kind: &str, value: &str| Condition {
        kind: kind.into(),
        value: value.into(),
        min_gb: None,
        max_gb: None,
        negate: false,
        required: false,
    };
    // Prefer the WEB group, and count Blu-ray releases as unwanted.
    let liked = w
        .indexers
        .save_custom_format(
            None,
            &CustomFormat { id: 0, name: "Liked group".into(), conditions: vec![condition("release_group", "^WEB$")] },
        )
        .unwrap();
    let disliked = w
        .indexers
        .save_custom_format(
            None,
            &CustomFormat { id: 0, name: "Disc rips".into(), conditions: vec![condition("source", "bluray")] },
        )
        .unwrap();
    assert!(
        w.indexers
            .save_custom_format(
                None,
                &CustomFormat { id: 0, name: "liked GROUP".into(), conditions: vec![condition("source", "web")] }
            )
            .is_err()
    );
    assert!(
        w.indexers
            .save_custom_format(
                None,
                &CustomFormat { id: 0, name: "Broken".into(), conditions: vec![condition("release_title", "(")] }
            )
            .is_err()
    );

    // Put both qualities at the same... no: keep the HD-1080p profile and set scores and a minimum on it.
    let catalog = ar_catalog::Catalog::new(
        w.db.clone(),
        ar_db::Settings::load(w.db.clone()).unwrap(),
        w.db.path().parent().unwrap(),
    );
    let profile = catalog.quality_profile(2).unwrap();
    catalog
        .save_quality_profile(
            Some(2),
            &QualityProfileInput {
                name: profile.name.clone(),
                qualities: profile.qualities.clone(),
                cutoff: None,
                upgrades_allowed: false,
                min_format_score: 0,
                format_scores: [(liked.id, 50), (disliked.id, -100)].into(),
            },
        )
        .unwrap();

    // Bluray-1080p is the better quality, but its score of -100 is below the minimum of 0, so the WEB release wins.
    let outcome = w.indexers.search_item(w.item, 0).await.unwrap();
    let SearchOutcome::Grabbed { release_title, .. } = outcome else { panic!("expected a grab, got {outcome:?}") };
    assert_eq!(release_title, "Heat.1995.1080p.WEB-DL.x264-WEB");
    let releases = w.indexers.releases(w.item).unwrap();
    let web = releases.iter().find(|r| r.title.contains("WEB-DL")).unwrap();
    assert_eq!((web.format_score, web.formats.clone()), (50, vec!["Liked group".to_string()]));
    let bluray = releases.iter().find(|r| r.title.contains("BEST")).unwrap();
    assert_eq!(bluray.format_score, -100);
    assert!(bluray.rejected_reason.as_deref().unwrap().contains("below the profile's minimum"));

    let explained = w.indexers.explain_name("Heat.1995.1080p.WEB-DL.x264-WEB", 0).unwrap();
    assert_eq!(explained["quality"], "WEB-1080p");
    assert_eq!(explained["formats"], serde_json::json!(["Liked group"]));
    w.indexers.delete_custom_format(disliked.id).unwrap();
    assert_eq!(w.indexers.custom_formats().unwrap().len(), 1);
}

#[tokio::test]
async fn a_kept_file_below_the_cutoff_is_upgraded_and_a_good_one_is_left_alone() {
    use ar_catalog::QualityProfileInput;
    let w = world().await;
    w.indexers.create("newznab", "Fake", &w.url, "key").unwrap();
    let catalog = ar_catalog::Catalog::new(
        w.db.clone(),
        ar_db::Settings::load(w.db.clone()).unwrap(),
        w.db.path().parent().unwrap(),
    );
    let profile = catalog.quality_profile(2).unwrap();
    let set_upgrades = |allowed: bool| {
        catalog
            .save_quality_profile(
                Some(2),
                &QualityProfileInput {
                    name: profile.name.clone(),
                    qualities: profile.qualities.clone(),
                    cutoff: Some("Bluray-1080p".into()),
                    upgrades_allowed: allowed,
                    min_format_score: 0,
                    format_scores: Default::default(),
                },
            )
            .unwrap();
    };
    // The movie is on disk as WEB-1080p; the indexer also has Bluray-1080p.
    w.lifecycle.transition(w.item, ItemState::Downloading, None).unwrap();
    w.lifecycle.transition(w.item, ItemState::OnDisk, None).unwrap();
    w.db.write()
        .execute(
            "INSERT INTO media_file (item_id, library_id, path, size_bytes, quality, added_at) VALUES (?1, 1, 'Heat (1995)/Heat.mkv', 1, 'WEB-1080p', ?2)",
            params![w.item, now()],
        )
        .unwrap();

    // Upgrades are off in the profile: nothing qualifies.
    set_upgrades(false);
    assert!(w.indexers.upgrade_candidates(10).unwrap().is_empty());

    set_upgrades(true);
    assert_eq!(w.indexers.upgrade_candidates(10).unwrap(), vec![w.item]);
    let outcome = w.indexers.search_upgrade(w.item).await.unwrap();
    assert!(
        matches!(outcome, Some(SearchOutcome::Grabbed { ref release_title, .. }) if release_title.contains("BluRay.x264-BEST"))
    );
    assert_eq!(
        w.lifecycle.item_state(w.item).unwrap(),
        ItemState::OnDisk,
        "the old file stays until the new one is imported"
    );
    let upgrade: i64 =
        w.db.read()
            .unwrap()
            .query_row("SELECT is_upgrade FROM download ORDER BY id DESC LIMIT 1", [], |r| r.get(0))
            .unwrap();
    assert_eq!(upgrade, 1);
    // While that download is open the item is not offered again.
    assert!(w.indexers.upgrade_candidates(10).unwrap().is_empty());

    // Once the file is at the cutoff, it is left alone.
    w.db.write().execute("UPDATE download SET state = 'imported'", []).unwrap();
    w.db.write().execute("UPDATE media_file SET quality = 'Bluray-1080p'", []).unwrap();
    assert!(w.indexers.upgrade_candidates(10).unwrap().is_empty());
    assert_eq!(w.indexers.search_upgrade(w.item).await.unwrap(), None);
}

#[tokio::test]
async fn two_episodes_share_one_season_pack_download() {
    let w = world().await;
    w.indexers.create("newznab", "Fake", &w.url, "key").unwrap();
    let library: i64 = w.db.read().unwrap().query_row("SELECT id FROM library LIMIT 1", [], |r| r.get(0)).unwrap();
    let (second, third) = {
        let conn = w.db.write();
        conn.execute("UPDATE library SET kind = 'series' WHERE id = ?1", [library]).unwrap();
        conn.execute(
            "INSERT INTO title (kind, library_id, name, sort_name, year, added_at) VALUES ('series', ?1, 'Breaking Bad', 'breaking bad', 2008, ?2)",
            params![library, now()],
        )
        .unwrap();
        let title = conn.last_insert_rowid();
        conn.execute("INSERT INTO external_id (title_id, source, value) VALUES (?1, 'tvdb', '81189')", [title])
            .unwrap();
        let episode = |number: i64| {
            conn.execute(
                "INSERT INTO item (title_id, kind, season_number, episode_number, air_date, state, state_changed_at)
                 VALUES (?1, 'episode', 1, ?2, '2008-01-27', 'wanted', ?3)",
                params![title, number, now()],
            )
            .unwrap();
            conn.last_insert_rowid()
        };
        (episode(2), episode(3))
    };
    // The download an item has now: its id and release name. None when it waits for another item's download.
    let current = |item: i64| -> Option<(i64, String)> {
        w.db.read()
            .unwrap()
            .query_row(
                "SELECT id, name FROM download WHERE item_id = ?1 AND state NOT IN ('imported', 'failed', 'cancelled')",
                [item],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok()
    };
    let waits_for = |item: i64| -> Option<i64> {
        w.db.read().unwrap().query_row("SELECT pack_download_id FROM item WHERE id = ?1", [item], |r| r.get(0)).unwrap()
    };
    let fail = |download: i64| {
        w.db.write().execute("UPDATE download SET state = 'failed' WHERE id = ?1", [download]).unwrap();
        w.indexers.download_failed(download, "test", ar_indexers::Blame::Release).unwrap();
    };

    // The season has aired: it is searched for as one pack first, and the pack is as good as the
    // single episodes. It is taken, and the other waiting episode is tied to it at once.
    w.indexers.search_item(second, 0).await.unwrap();
    let (pack, name) = current(second).expect("the pack was grabbed");
    assert!(name.contains("PACK"), "{name}");
    assert_eq!(waits_for(third), Some(pack));
    assert_eq!(w.lifecycle.item_state(third).unwrap(), ItemState::Downloading);
    assert!(current(third).is_none(), "the pack must not be downloaded twice");
    // The third episode's own search finds it on its way, and starts nothing.
    assert_eq!(w.indexers.search_item(third, 0).await.unwrap(), SearchOutcome::NotWanted);
    assert!(current(third).is_none());

    // The pack fails: neither episode waits for it any more. The second takes its single
    // episode, and the third is wanted and searched for again.
    fail(pack);
    assert_eq!(waits_for(third), None);
    assert!(current(second).unwrap().1.contains("S01E02.1080p.BluRay.x264-EP"));
    assert_eq!(w.lifecycle.item_state(third).unwrap(), ItemState::Wanted);
    w.indexers.search_item(third, 0).await.unwrap();
    assert!(current(third).unwrap().1.contains("S01E03.1080p.BluRay.x264-EP"));
}

#[tokio::test]
async fn a_library_prefers_groups_and_words_in_order_and_keeps_a_season_with_one_group() {
    let w = world().await;
    w.indexers.create("newznab", "Fake", &w.url, "key").unwrap();
    let catalog = ar_catalog::Catalog::new(
        w.db.clone(),
        ar_db::Settings::load(w.db.clone()).unwrap(),
        w.db.path().parent().unwrap(),
    );
    let library: i64 = w.db.read().unwrap().query_row("SELECT id FROM library LIMIT 1", [], |r| r.get(0)).unwrap();
    let episodes: Vec<i64> = {
        let conn = w.db.write();
        conn.execute("UPDATE library SET kind = 'series' WHERE id = ?1", [library]).unwrap();
        conn.execute(
            "INSERT INTO title (kind, library_id, name, sort_name, year, added_at) VALUES ('series', ?1, 'Groups', 'groups', 2020, ?2)",
            params![library, now()],
        )
        .unwrap();
        let title = conn.last_insert_rowid();
        conn.execute("INSERT INTO external_id (title_id, source, value) VALUES (?1, 'tvdb', '555')", [title]).unwrap();
        (1..=3)
            .map(|number| {
                conn.execute(
                    "INSERT INTO item (title_id, kind, season_number, episode_number, air_date, state, state_changed_at)
                     VALUES (?1, 'episode', 1, ?2, '2020-01-01', 'wanted', ?3)",
                    params![title, number, now()],
                )
                .unwrap();
                conn.last_insert_rowid()
            })
            .collect()
    };
    let grabbed = |outcome: SearchOutcome| match outcome {
        SearchOutcome::Grabbed { release_title, .. } => release_title,
        other => panic!("expected a grab, got {other:?}"),
    };
    // The download is done and the file is in the library under the release's name.
    let import = |item: i64, release: &str| {
        w.db.write().execute("UPDATE download SET state = 'imported' WHERE item_id = ?1", [item]).unwrap();
        w.db.write().execute("DELETE FROM media_file WHERE item_id = ?1", [item]).unwrap();
        w.db.write()
            .execute(
                "INSERT INTO media_file (item_id, library_id, path, size_bytes, quality, release_name, added_at)
                 VALUES (?1, ?2, ?3, 1, 'WEB-1080p', ?4, ?5)",
                params![item, library, format!("Groups/{item}.mkv"), release, now()],
            )
            .unwrap();
        if w.lifecycle.item_state(item).unwrap() == ItemState::Downloading {
            w.lifecycle.transition(item, ItemState::OnDisk, None).unwrap();
        }
    };

    // The list is in order: BETA before the words Dual Audio. The season is not kept to a group yet.
    catalog.set_release_preferences(library, &["BETA".into(), "Dual Audio".into()], &[], false).unwrap();
    let first = grabbed(w.indexers.search_item(episodes[0], 0).await.unwrap());
    assert!(first.ends_with("-BETA"), "{first}");
    let releases = w.indexers.releases(episodes[0]).unwrap();
    let order: Vec<&str> = releases.iter().map(|r| r.title.rsplit('-').next().unwrap()).collect();
    assert_eq!(&order[..2], ["BETA", "GAMMA"], "a listed group, then the listed words, then the rest");
    assert_eq!(releases[1].preferred, ["Dual Audio"]);
    let said = serde_json::to_value(&releases[1]).unwrap();
    assert_eq!((&said["dub"], said["languages"].as_array().map(Vec::len)), (&serde_json::json!("both"), Some(0)));
    assert!(said.as_object().unwrap().contains_key("codec") && !said.as_object().unwrap().contains_key("said"));

    // The series itself can ask for more. Its own list comes first, and what it requires rules the rest out.
    let title: i64 =
        w.db.read().unwrap().query_row("SELECT title_id FROM item WHERE id = ?1", [episodes[0]], |r| r.get(0)).unwrap();
    catalog.set_title_preferences(title, &["DELTA".into()], &[]).unwrap();
    w.indexers.search_only(episodes[0]).await.unwrap();
    let top = w.indexers.releases(episodes[0]).unwrap().remove(0);
    assert!(top.title.ends_with("-DELTA"), "{}", top.title);
    catalog.set_title_preferences(title, &[], &["Dub | Dual Audio".into()]).unwrap();
    w.indexers.search_only(episodes[0]).await.unwrap();
    let releases = w.indexers.releases(episodes[0]).unwrap();
    let allowed: Vec<&str> =
        releases.iter().filter(|r| r.rejected_reason.is_none()).map(|r| r.title.rsplit('-').next().unwrap()).collect();
    assert_eq!(allowed, ["GAMMA"]);
    let of_episode: Vec<_> = releases.iter().filter(|r| !r.other_episode).collect();
    assert!(of_episode.last().unwrap().rejected_reason.as_deref().unwrap().contains("Dub | Dual Audio"));
    catalog.set_title_preferences(title, &[], &[]).unwrap();

    // The first episode turned out to be from ALPHA. With the switch on, the season stays with ALPHA,
    // also against the list.
    import(episodes[0], "Groups.S01E01.1080p.WEB-DL.x264-ALPHA");
    catalog.set_release_preferences(library, &["BETA".into(), "Dual Audio".into()], &[], true).unwrap();
    let second = grabbed(w.indexers.search_item(episodes[1], 0).await.unwrap());
    assert!(second.ends_with("-ALPHA"), "{second}");
    import(episodes[1], &second);

    // ALPHA has no episode 3 yet, so the list decides.
    let third = grabbed(w.indexers.search_item(episodes[2], 0).await.unwrap());
    assert!(third.ends_with("-BETA"), "{third}");
    import(episodes[2], &third);
    assert_eq!(w.indexers.group_upgrade_candidates(10).unwrap(), vec![episodes[2]]);
    assert_eq!(w.indexers.search_upgrade(episodes[2]).await.unwrap(), None);

    // When ALPHA's episode 3 comes out, it replaces the BETA file.
    w.fake.late.store(true, Ordering::SeqCst);
    let replaced = grabbed(w.indexers.search_upgrade(episodes[2]).await.unwrap().expect("the season's group is out"));
    assert!(replaced.ends_with("-ALPHA"), "{replaced}");
    import(episodes[2], &replaced);
    assert!(w.indexers.group_upgrade_candidates(10).unwrap().is_empty());
    assert_eq!(w.indexers.search_upgrade(episodes[2]).await.unwrap(), None);
}

#[tokio::test]
async fn a_release_picked_by_hand_replaces_the_file_on_disk() {
    let w = world().await;
    w.indexers.create("newznab", "Fake", &w.url, "key").unwrap();
    w.lifecycle.transition(w.item, ItemState::Downloading, None).unwrap();
    w.lifecycle.transition(w.item, ItemState::OnDisk, None).unwrap();
    w.db.write()
        .execute(
            "INSERT INTO media_file (item_id, library_id, path, size_bytes, quality, added_at) VALUES (?1, 1, 'Heat (1995)/Heat.mkv', 1, 'WEB-1080p', ?2)",
            params![w.item, now()],
        )
        .unwrap();
    w.indexers.search_only(w.item).await.unwrap();
    let pick = w.indexers.releases(w.item).unwrap().into_iter().find(|r| r.title.contains("WEB-DL")).unwrap();

    let outcome = w.indexers.grab_release(pick.id).unwrap();
    assert!(matches!(outcome, SearchOutcome::Grabbed { .. }));
    assert_eq!(w.lifecycle.item_state(w.item).unwrap(), ItemState::OnDisk, "the file stays until the new one is in");
    let upgrade: i64 =
        w.db.read()
            .unwrap()
            .query_row("SELECT is_upgrade FROM download ORDER BY id DESC LIMIT 1", [], |r| r.get(0))
            .unwrap();
    assert_eq!(upgrade, 1);
    // A second one is refused while the first is on its way.
    let other = w.indexers.releases(w.item).unwrap().into_iter().find(|r| r.title.contains("BEST")).unwrap();
    assert!(w.indexers.grab_release(other.id).is_err());
}

#[tokio::test]
async fn a_library_can_search_only_the_indexers_it_chose() {
    let w = world().await;
    let first = w.indexers.create("newznab", "First", &w.url, "key").unwrap();
    let second = w.indexers.create("newznab", "Second", &w.url, "key").unwrap();
    let catalog = ar_catalog::Catalog::new(
        w.db.clone(),
        ar_db::Settings::load(w.db.clone()).unwrap(),
        w.db.path().parent().unwrap(),
    );
    // An indexer that is gone, or none at all, cannot be the only one.
    assert!(catalog.set_library_indexers(1, &[9999], false).is_err());
    assert!(catalog.set_library_indexers(1, &[], true).is_err());

    catalog.set_library_indexers(1, &[second.id], true).unwrap();
    let calls = w.fake.calls.load(Ordering::SeqCst);
    w.indexers.search_only(w.item).await.unwrap();
    assert_eq!(w.fake.calls.load(Ordering::SeqCst), calls + 1, "only one indexer was asked");
    let releases = w.indexers.releases(w.item).unwrap();
    assert!(!releases.is_empty());
    assert!(releases.iter().all(|r| r.indexer_name.as_deref() == Some("Second")));
    let _ = first;
}

#[tokio::test]
async fn a_season_pack_is_taken_first_when_the_whole_season_is_wanted() {
    let w = world().await;
    w.indexers.create("newznab", "Fake", &w.url, "key").unwrap();
    let library: i64 = w.db.read().unwrap().query_row("SELECT id FROM library LIMIT 1", [], |r| r.get(0)).unwrap();
    let episodes: Vec<i64> = {
        let conn = w.db.write();
        conn.execute("UPDATE library SET kind = 'series' WHERE id = ?1", [library]).unwrap();
        conn.execute(
            "INSERT INTO title (kind, library_id, name, sort_name, year, added_at) VALUES ('series', ?1, 'Breaking Bad', 'breaking bad', 2008, ?2)",
            params![library, now()],
        )
        .unwrap();
        let title = conn.last_insert_rowid();
        conn.execute("INSERT INTO external_id (title_id, source, value) VALUES (?1, 'tvdb', '81189')", [title])
            .unwrap();
        (1..=3)
            .map(|number| {
                conn.execute(
                    "INSERT INTO item (title_id, kind, season_number, episode_number, air_date, state, state_changed_at)
                     VALUES (?1, 'episode', 1, ?2, '2008-01-27', 'wanted', ?3)",
                    params![title, number, now()],
                )
                .unwrap();
                conn.last_insert_rowid()
            })
            .collect()
    };

    // Three episodes of the season wait in a library that keeps its files: the pack comes first.
    let outcome = w.indexers.search_item(episodes[0], 0).await.unwrap();
    let SearchOutcome::Grabbed { release_title, download_id, .. } = outcome else {
        panic!("expected a grab, got {outcome:?}")
    };
    assert_eq!(release_title, "Breaking.Bad.S01.1080p.BluRay.x264-PACK");
    let pack = w.indexers.releases(episodes[0]).unwrap().remove(0);
    assert!(pack.pack);
    assert_eq!(pack.preferred, ["Whole season"]);
    // The other episodes were tied to the same download when it was grabbed, and wait for it.
    for episode in &episodes[1..] {
        let waits: Option<i64> =
            w.db.read()
                .unwrap()
                .query_row("SELECT pack_download_id FROM item WHERE id = ?1", [episode], |r| r.get(0))
                .unwrap();
        assert_eq!(waits, Some(download_id));
        assert_eq!(w.indexers.search_item(*episode, 0).await.unwrap(), SearchOutcome::NotWanted);
    }
    let downloads: i64 = w.db.read().unwrap().query_row("SELECT count(*) FROM download", [], |r| r.get(0)).unwrap();
    assert_eq!(downloads, 1, "one download for the season");
}

#[tokio::test]
async fn an_indexer_that_used_its_searches_for_the_day_is_left_out() {
    let w = world().await;
    let indexer = w.indexers.create("newznab", "Fake", &w.url, "key").unwrap();
    let limit = |daily_limit| ar_indexers::IndexerOptions { daily_limit, ..Default::default() };
    w.indexers.set_options(indexer.id, &limit(Some(1))).unwrap();

    // The one search of the day is used and noted.
    w.fake.empty.store(true, Ordering::SeqCst);
    w.indexers.search_item(w.item, 0).await.unwrap();
    assert_eq!(w.indexers.get(indexer.id).unwrap().calls_today, 1);

    // The release is there now, but the indexer may not be asked again today.
    w.fake.empty.store(false, Ordering::SeqCst);
    assert!(matches!(w.indexers.search_item(w.item, 1).await.unwrap(), SearchOutcome::NothingFound { .. }));
    assert_eq!(w.indexers.get(indexer.id).unwrap().calls_today, 1);

    // Without the limit it is asked and the release is taken.
    w.indexers.set_options(indexer.id, &limit(None)).unwrap();
    assert!(matches!(w.indexers.search_item(w.item, 2).await.unwrap(), SearchOutcome::Grabbed { .. }));
}

#[tokio::test]
async fn a_release_that_shows_up_in_the_feed_is_taken_without_a_search() {
    let w = world().await;
    w.indexers.create("newznab", "Fake", &w.url, "key").unwrap();
    // The feed is empty: nothing happens, and it cost one call.
    let report = w.indexers.poll_feeds(&[]).await.unwrap();
    assert_eq!((report.indexers, report.new_releases, report.grabbed), (1, 0, 0));
    assert_eq!(w.fake.calls.load(Ordering::SeqCst), 1);

    // The release is posted. The next look takes it for the movie that waits.
    w.fake.late.store(true, Ordering::SeqCst);
    let report = w.indexers.poll_feeds(&[]).await.unwrap();
    assert_eq!((report.new_releases, report.items, report.grabbed), (2, 1, 1));
    assert_eq!(w.lifecycle.item_state(w.item).unwrap(), ItemState::Downloading);
    let taken: String =
        w.db.read()
            .unwrap()
            .query_row("SELECT title FROM release WHERE grabbed_at IS NOT NULL", [], |r| r.get(0))
            .unwrap();
    assert_eq!(taken, "Heat.1995.1080p.BluRay.x264-FEED");
    // Only the release that names the title was judged.
    assert_eq!(w.indexers.releases(w.item).unwrap().len(), 1);

    // What was seen is not looked at again.
    assert_eq!(w.indexers.poll_feeds(&[]).await.unwrap().new_releases, 0);
}

#[tokio::test]
async fn a_word_that_is_not_wanted_and_a_size_limit_keep_a_release_out() {
    let w = world().await;
    w.indexers.create("newznab", "Fake", &w.url, "key").unwrap();
    // The best release is the 12 GB BluRay from BEST. Without it the 8 GB WEB-DL is taken.
    w.db.write().execute("UPDATE library SET forbidden = '[\"BEST\"]'", []).unwrap();
    let SearchOutcome::Grabbed { release_title, .. } = w.indexers.search_item(w.item, 0).await.unwrap() else {
        panic!("expected a grab")
    };
    assert_eq!(release_title, "Heat.1995.1080p.WEB-DL.x264-WEB");
    let releases = w.indexers.releases(w.item).unwrap();
    let best = releases.iter().find(|r| r.title.ends_with("-BEST")).unwrap();
    assert_eq!(best.rejected_reason.as_deref(), Some("It has “BEST”, which is not wanted"));
}

#[tokio::test]
async fn a_dub_in_a_language_that_is_not_the_titles_is_left() {
    let grabbed = async |original: Option<&str>| {
        let w = world().await;
        w.fake.dubs.store(true, Ordering::SeqCst);
        w.indexers.create("newznab", "Fake", &w.url, "key").unwrap();
        w.db.write().execute("UPDATE title SET original_language = ?1", params![original]).unwrap();
        let SearchOutcome::Grabbed { release_title, .. } = w.indexers.search_item(w.item, 0).await.unwrap() else {
            panic!("expected a grab")
        };
        let dub = w.indexers.releases(w.item).unwrap().into_iter().find(|r| r.title.ends_with("-DUB")).unwrap();
        (release_title, dub.rejected_reason)
    };
    // An English movie: the French remux is the best quality, and it is not taken.
    let (taken, why) = grabbed(Some("en")).await;
    assert_eq!(taken, "Heat.1995.1080p.BluRay.x264-BEST");
    assert_eq!(why.as_deref(), Some("It is in French, which is not the title's language or one you take"));
    // A French movie: French is its own language.
    let (taken, why) = grabbed(Some("fr")).await;
    assert_eq!(taken, "Heat.1995.FRENCH.1080p.BluRay.REMUX.AVC-DUB");
    assert_eq!(why, None);
    // The language of the title is not known yet: nothing is refused for its language.
    assert_eq!(grabbed(None).await.0, "Heat.1995.FRENCH.1080p.BluRay.REMUX.AVC-DUB");
}

#[tokio::test]
async fn what_is_preferred_is_taken_before_a_better_quality() {
    let w = world().await;
    w.indexers.create("newznab", "Fake", &w.url, "key").unwrap();
    // The BluRay from BEST is the better quality. The library prefers WEB or LOW, written as one entry.
    w.db.write().execute("UPDATE library SET preferences = '[\"LOW | WEB\"]'", []).unwrap();
    let SearchOutcome::Grabbed { release_title, .. } = w.indexers.search_item(w.item, 0).await.unwrap() else {
        panic!("expected a grab")
    };
    assert_eq!(release_title, "Heat.1995.1080p.WEB-DL.x264-WEB");
    let releases = w.indexers.releases(w.item).unwrap();
    assert_eq!(releases[0].preferred, ["LOW | WEB"]);
}

#[tokio::test]
async fn a_failure_of_the_moment_keeps_a_release_off_for_a_while_and_one_not_its_own_not_at_all() {
    use ar_indexers::Blame;
    let w = world().await;
    w.indexers.create("newznab", "Fake", &w.url, "key").unwrap();
    assert!(matches!(w.indexers.search_item(w.item, 0).await.unwrap(), SearchOutcome::Grabbed { .. }));
    let latest =
        || -> i64 { w.db.read().unwrap().query_row("SELECT max(id) FROM download", [], |r| r.get(0)).unwrap() };
    let best = "Heat.1995.1080p.BluRay.x264-BEST";
    let release = |title: &str| w.indexers.releases(w.item).unwrap().into_iter().find(|r| r.title == title).unwrap();
    let rows = || -> Vec<(String, Option<i64>)> {
        let conn = w.db.read().unwrap();
        let mut stmt = conn.prepare("SELECT reason, until FROM blocklist ORDER BY id").unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().collect::<Result<_, _>>().unwrap()
    };

    // No peer answered: kept off for a while, not rejected for good, and the next release is taken.
    w.indexers.download_failed(latest(), "no peer answered", Blame::Moment).unwrap();
    let blocked = rows();
    assert_eq!(blocked.len(), 1);
    assert!(blocked[0].1.is_some_and(|until| until > ar_db::now() + 11 * 3600), "{blocked:?}");
    let why = release(best).rejected_reason.unwrap();
    assert!(why.ends_with("it is tried again in 12 hours"), "a page says it too: {why}");
    assert_eq!(w.lifecycle.item_state(w.item).unwrap(), ItemState::Downloading);
    assert!(release("Heat.1995.1080p.WEB-DL.x264-WEB").grabbed_at.is_some());

    // A person stops the next one: nothing goes on the blocklist. The release under a block in
    // force is not taken, so a new search is queued.
    w.indexers.download_failed(latest(), "cancelled by an admin", Blame::NotTheRelease).unwrap();
    assert_eq!(rows().len(), 1);
    assert_eq!(w.lifecycle.item_state(w.item).unwrap(), ItemState::Wanted);
    assert!(w.indexers.grab_best(w.item).unwrap().is_none());

    // When the block has run out, the release is taken again.
    let run_out =
        || w.db.write().execute("UPDATE blocklist SET until = ?1 WHERE until IS NOT NULL", [ar_db::now() - 1]).unwrap();
    run_out();
    assert!(
        matches!(w.indexers.grab_best(w.item).unwrap(), Some(SearchOutcome::Grabbed { ref release_title, .. }) if release_title == best)
    );
    // The third failure of the moment blocks it for good.
    w.indexers.download_failed(latest(), "no peer answered", Blame::Moment).unwrap();
    run_out();
    assert!(matches!(w.indexers.grab_best(w.item).unwrap(), Some(SearchOutcome::Grabbed { .. })));
    w.indexers.download_failed(latest(), "no peer answered", Blame::Moment).unwrap();
    let last = rows().pop().unwrap();
    assert_eq!(last, ("no peer answered (it failed 3 times)".to_string(), None));
    assert!(release(best).rejected_reason.is_some_and(|why| why.contains("failed 3 times")));
}

#[tokio::test]
async fn the_blocklist_is_cleared_by_choice_by_kind_by_reason_or_all_at_once() {
    use ar_indexers::BlocklistChoice;
    let w = world().await;
    let add = |guid: &str, protocol: &str, reason: &str| {
        let conn = w.db.write();
        conn.execute(
            "INSERT INTO release (item_id, protocol, title, guid, download_url, found_at, rejected_reason)
             VALUES (?1, ?2, ?3, ?3, 'x', 1, 'It failed to download: ' || ?4)",
            ar_db::rusqlite::params![w.item, protocol, guid, reason],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO blocklist (item_id, guid, release_title, reason, at, protocol) VALUES (?1, ?2, ?2, ?3, 1, ?4)",
            ar_db::rusqlite::params![w.item, guid, reason, protocol],
        )
        .unwrap();
    };
    add("u1", "usenet", "the release is incomplete: 40 of 900 articles are missing");
    add("u2", "usenet", "the release is incomplete: 3 of 80 articles are missing");
    add("u3", "usenet", "Missing volume");
    add("t1", "torrent", "no peer answered (it failed 3 times)");
    add("t2", "torrent", "the torrent stopped with an error: disk");
    add("t3", "torrent", "Removed by hand");
    let left = || -> Vec<String> {
        let mut list: Vec<String> = w.indexers.blocklist(100).unwrap().into_iter().map(|b| b.release_title).collect();
        list.sort();
        list
    };
    let listed = w.indexers.blocklist(100).unwrap();
    let u1 = listed.iter().find(|b| b.release_title == "u1").unwrap();
    assert_eq!((u1.reason_kind.as_str(), u1.protocol.as_deref()), ("the release is incomplete", Some("usenet")));
    assert_eq!(listed.iter().find(|b| b.release_title == "t1").unwrap().reason_kind, "no peer answered");

    // Nothing chosen takes nothing off.
    assert!(w.indexers.clear_blocklist(&BlocklistChoice::default()).is_err());
    // By reason: both incomplete posts, whatever their details.
    let n = w
        .indexers
        .clear_blocklist(&BlocklistChoice { reason: Some("the release is incomplete".into()), ..Default::default() });
    assert_eq!(n.unwrap(), 2);
    assert_eq!(left(), ["t1", "t2", "t3", "u3"]);
    // Their releases may be taken again.
    let rejected: Option<String> =
        w.db.read()
            .unwrap()
            .query_row("SELECT rejected_reason FROM release WHERE guid = 'u1'", [], |r| r.get(0))
            .unwrap();
    assert_eq!(rejected, None);
    // By kind.
    let n = w.indexers.clear_blocklist(&BlocklistChoice { protocol: Some("torrent".into()), ..Default::default() });
    assert_eq!(n.unwrap(), 3);
    assert_eq!(left(), ["u3"]);
    // Chosen ones, then all.
    add("t4", "torrent", "Removed by hand");
    add("t5", "torrent", "Removed by hand");
    let t4 = w.indexers.blocklist(100).unwrap().into_iter().find(|b| b.release_title == "t4").unwrap().id;
    assert_eq!(w.indexers.clear_blocklist(&BlocklistChoice { ids: Some(vec![t4]), ..Default::default() }).unwrap(), 1);
    assert_eq!(left(), ["t5", "u3"]);
    assert_eq!(w.indexers.clear_blocklist(&BlocklistChoice { all: true, ..Default::default() }).unwrap(), 2);
    assert!(left().is_empty());
}

#[tokio::test]
async fn an_item_with_a_download_on_its_way_gets_no_second_one_whatever_its_state_says() {
    let w = world().await;
    w.indexers.create("newznab", "Fake", &w.url, "key").unwrap();
    assert!(matches!(w.indexers.search_item(w.item, 0).await.unwrap(), SearchOutcome::Grabbed { .. }));
    let downloads = || -> i64 {
        w.db.read()
            .unwrap()
            .query_row("SELECT count(*) FROM download WHERE item_id = ?1", [w.item], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(downloads(), 1);

    // A wrong state: the item says wanted while its download waits in the queue.
    w.lifecycle.transition(w.item, ItemState::Wanted, None).unwrap();
    assert!(matches!(w.indexers.grab_best(w.item).unwrap(), Some(SearchOutcome::NotWanted)));
    assert!(matches!(w.indexers.search_item(w.item, 0).await.unwrap(), SearchOutcome::NotWanted));
    assert_eq!(downloads(), 1, "no second download");
    assert_ne!(
        w.lifecycle.item_state(w.item).unwrap(),
        ItemState::Unavailable,
        "a search does not call it unavailable"
    );

    // Once that download is over, the next release may be taken.
    let first: i64 = w.db.read().unwrap().query_row("SELECT max(id) FROM download", [], |r| r.get(0)).unwrap();
    w.lifecycle.transition(w.item, ItemState::Downloading, None).unwrap();
    w.indexers.download_failed(first, "the release is incomplete", ar_indexers::Blame::Release).unwrap();
    assert_eq!(downloads(), 2);
    assert_eq!(w.lifecycle.item_state(w.item).unwrap(), ItemState::Downloading);
}

/// A series in the first library, made a series library: its episodes as (season, episode, the
/// season and episode releases use when they differ, air date). Every episode is wanted.
/// (season, episode, the season and episode releases use when they differ, air date)
type Episode<'a> = (i64, i64, Option<(i64, i64)>, &'a str);

fn series(w: &World, name: &str, tvdb: &str, episodes: &[Episode]) -> Vec<i64> {
    let library: i64 = w.db.read().unwrap().query_row("SELECT id FROM library LIMIT 1", [], |r| r.get(0)).unwrap();
    let conn = w.db.write();
    conn.execute("UPDATE library SET kind = 'series' WHERE id = ?1", [library]).unwrap();
    conn.execute(
        "INSERT INTO title (kind, library_id, name, sort_name, year, added_at) VALUES ('series', ?1, ?2, ?2, 2015, ?3)",
        params![library, name, now()],
    )
    .unwrap();
    let title = conn.last_insert_rowid();
    conn.execute("INSERT INTO external_id (title_id, source, value) VALUES (?1, 'tvdb', ?2)", params![title, tvdb])
        .unwrap();
    episodes
        .iter()
        .map(|(season, episode, alt, aired)| {
            conn.execute(
                "INSERT INTO item (title_id, kind, season_number, episode_number, alt_season, alt_episode, air_date, state, state_changed_at)
                 VALUES (?1, 'episode', ?2, ?3, ?4, ?5, ?6, 'wanted', ?7)",
                params![title, season, episode, alt.map(|a| a.0), alt.map(|a| a.1), aired, now()],
            )
            .unwrap();
            conn.last_insert_rowid()
        })
        .collect()
}

fn grabbed_name(outcome: &SearchOutcome) -> &str {
    match outcome {
        SearchOutcome::Grabbed { release_title, .. } => release_title,
        other => panic!("expected a grab, got {other:?}"),
    }
}

#[tokio::test]
async fn quality_comes_first_and_at_the_same_quality_the_pack_wins() {
    let w = world().await;
    w.indexers.create("newznab", "Fake", &w.url, "key").unwrap();
    let aired = |n| (1, n, None, "2016-03-01");

    // A BluRay-1080p pack beats WEB-1080p single episodes.
    let better = series(&w, "Better Pack Show", "702", &[aired(1), aired(2), aired(3)]);
    let outcome = w.indexers.search_item(better[0], 0).await.unwrap();
    assert_eq!(grabbed_name(&outcome), "Better.Pack.Show.S01.1080p.BluRay.x264-PACK");

    // An HDTV-1080p pack loses to BluRay-1080p single episodes, and each episode takes its own.
    let lesser = series(&w, "Lesser Pack Show", "701", &[aired(1), aired(2), aired(3)]);
    let outcome = w.indexers.search_item(lesser[0], 0).await.unwrap();
    assert_eq!(grabbed_name(&outcome), "Lesser.Pack.Show.S01E01.1080p.BluRay.x264-EP");
    let pack = w.indexers.releases(lesser[0]).unwrap().into_iter().find(|r| r.title.contains("PACK")).unwrap();
    assert_eq!(pack.rejected_reason, None, "the pack was allowed, only worse");
    assert_eq!(pack.preferred, ["Whole season"]);
}

#[tokio::test]
async fn a_season_is_searched_for_as_a_pack_once_a_day_and_not_while_it_airs() {
    let w = world().await;
    w.indexers.create("newznab", "Fake", &w.url, "key").unwrap();
    let aired = |n| (1, n, None, "2016-03-01");

    // The pack loses on quality, so each episode is searched for. The season is asked for once.
    let lesser = series(&w, "Lesser Pack Show", "701", &[aired(1), aired(2), aired(3)]);
    for episode in &lesser {
        let outcome = w.indexers.search_item(*episode, 0).await.unwrap();
        assert!(grabbed_name(&outcome).ends_with("-EP"));
    }
    assert_eq!(w.fake.season_asks.load(Ordering::SeqCst), 1, "one season search for the three episodes");

    // A season with an episode still to air is searched for episode by episode, with no pack.
    let airing = series(&w, "Airing Show", "703", &[aired(1), aired(2), (1, 3, None, "2099-01-01")]);
    let outcome = w.indexers.search_item(airing[0], 0).await.unwrap();
    assert_eq!(grabbed_name(&outcome), "Airing.Show.S01E01.1080p.WEB-DL.x264-EP");
    assert_eq!(w.fake.season_asks.load(Ordering::SeqCst), 1, "no season search for a season that airs");
}

#[tokio::test]
async fn an_anime_that_tmdb_counts_as_one_long_season_takes_a_pack_in_release_numbering() {
    let w = world().await;
    w.indexers.create("newznab", "Fake", &w.url, "key").unwrap();
    // TMDB S01E26 to S01E28 are what releases call S02E01 to S02E03.
    let episodes = series(
        &w,
        "Made Up Anime",
        "808",
        &[
            (1, 25, Some((1, 25)), "2016-03-01"),
            (1, 26, Some((2, 1)), "2016-10-01"),
            (1, 27, Some((2, 2)), "2016-10-08"),
            (1, 28, Some((2, 3)), "2016-10-15"),
        ],
    );
    let outcome = w.indexers.search_item(episodes[2], 0).await.unwrap();
    assert_eq!(grabbed_name(&outcome), "Made.Up.Anime.S02.1080p.WEB-DL.x264-GRP");
    let SearchOutcome::Grabbed { download_id, .. } = outcome else { unreachable!() };
    let waits = |item: i64| -> Option<i64> {
        w.db.read().unwrap().query_row("SELECT pack_download_id FROM item WHERE id = ?1", [item], |r| r.get(0)).unwrap()
    };
    // The other episodes of release season 2 wait for it; the last episode of season 1 does not.
    assert_eq!(waits(episodes[1]), Some(download_id));
    assert_eq!(waits(episodes[3]), Some(download_id));
    assert_eq!(waits(episodes[0]), None);
    assert_eq!(w.lifecycle.item_state(episodes[0]).unwrap(), ItemState::Wanted);
}

#[tokio::test]
async fn seasons_are_told_apart_where_only_the_later_ones_are_numbered_otherwise() {
    let w = world().await;
    w.indexers.create("newznab", "Fake", &w.url, "key").unwrap();
    // One season of TMDB. Releases count its first three alike, and the next three as season 2.
    let day = "2016-03-01";
    let episodes = series(
        &w,
        "Made Up Number",
        "809",
        &[
            (1, 1, None, day),
            (1, 2, None, day),
            (1, 3, None, day),
            (1, 4, Some((2, 1)), day),
            (1, 5, Some((2, 2)), day),
            (1, 6, Some((2, 3)), day),
        ],
    );
    let first = w.indexers.season_info(episodes[0]).unwrap().unwrap();
    assert_eq!((first.season, &first.episodes[..], first.seasons_wanted), (1, &episodes[..3], 2));
    let second = w.indexers.season_info(episodes[4]).unwrap().unwrap();
    assert_eq!((second.season, &second.episodes[..], second.seasons_wanted), (2, &episodes[3..], 2));

    // The pack of season 1 is for its three episodes, and no other waits for it.
    let outcome = w.indexers.search_item(episodes[0], 0).await.unwrap();
    assert_eq!(grabbed_name(&outcome), "Made.Up.Number.S01.1080p.BluRay.x264-PACK");
    let waits = |item: &i64| -> bool {
        let sql = "SELECT pack_download_id IS NOT NULL FROM item WHERE id = ?1";
        w.db.read().unwrap().query_row(sql, [item], |r| r.get(0)).unwrap()
    };
    assert_eq!(episodes.iter().map(waits).collect::<Vec<_>>(), [false, true, true, false, false, false]);
}

#[tokio::test]
async fn an_episode_waits_while_another_episode_searches_its_season() {
    let w = world().await;
    w.indexers.create("newznab", "Fake", &w.url, "key").unwrap();
    let aired = |n| (1, n, None, "2016-03-01");
    let better = series(&w, "Better Pack Show", "702", &[aired(1), aired(2), aired(3)]);
    let title: i64 =
        w.db.read().unwrap().query_row("SELECT title_id FROM item WHERE id = ?1", [better[1]], |r| r.get(0)).unwrap();
    // The first episode's search of the season has started and not ended.
    w.db.write()
        .execute("INSERT INTO season_search (title_id, season, searched_at) VALUES (?1, 1, ?2)", params![title, now()])
        .unwrap();
    let outcome = w.indexers.search_item(better[1], 0).await.unwrap();
    assert_eq!(outcome, SearchOutcome::WaitingForSeason { retry_in_secs: 60 });
    assert_eq!(w.fake.calls.load(Ordering::SeqCst), 0, "nothing was searched meanwhile");
    assert!(w.queued(ar_lifecycle::JOB_SEARCH_ITEM) >= 1);
}

#[tokio::test]
async fn an_episode_named_with_its_season_after_it_is_one_episode_and_never_a_pack() {
    let w = world().await;
    w.indexers.create("newznab", "Fake", &w.url, "key").unwrap();
    let aired: Vec<Episode> = (1..=12).map(|n| (1, n, None, "2016-03-01")).collect();
    let episodes = series(&w, "Made Up Show", "704", &aired);

    // Episode 5 takes it as its own release; no other episode is tied to it.
    let outcome = w.indexers.search_item(episodes[4], 0).await.unwrap();
    assert_eq!(grabbed_name(&outcome), "[Moe-Raws] Made Up Show #05 S01 (AT-X 1920x1080 x264 AAC)");
    let tied: i64 =
        w.db.read()
            .unwrap()
            .query_row("SELECT count(*) FROM item WHERE pack_download_id IS NOT NULL", [], |r| r.get(0))
            .unwrap();
    assert_eq!(tied, 0);
    // For episode 1 it is another episode, not a season pack.
    w.indexers.search_item(episodes[0], 0).await.unwrap();
    let theirs = w.indexers.releases(episodes[0]).unwrap();
    assert!(
        theirs.iter().all(|r| r.other_episode && !r.pack),
        "{:?}",
        theirs.iter().map(|r| &r.rejected_reason).collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn a_pack_whose_file_list_shows_one_video_frees_its_episodes_at_once() {
    let w = world().await;
    w.indexers.create("newznab", "Fake", &w.url, "key").unwrap();
    let aired = |n| (1, n, None, "2016-03-01");
    let better = series(&w, "Better Pack Show", "702", &[aired(1), aired(2), aired(3)]);
    let outcome = w.indexers.search_item(better[0], 0).await.unwrap();
    let SearchOutcome::Grabbed { download_id, .. } = outcome else { panic!("expected a grab, got {outcome:?}") };
    // Two videos or more: nothing changes.
    assert_eq!(w.indexers.pack_files_known(download_id, 3).unwrap(), 0);
    // One video: the two other episodes wait no longer and nothing is blocked.
    assert_eq!(w.indexers.pack_files_known(download_id, 1).unwrap(), 2);
    for episode in &better[1..] {
        let waits: Option<i64> =
            w.db.read()
                .unwrap()
                .query_row("SELECT pack_download_id FROM item WHERE id = ?1", [episode], |r| r.get(0))
                .unwrap();
        assert_eq!(waits, None);
        assert_ne!(w.lifecycle.item_state(*episode).unwrap(), ItemState::Downloading);
    }
    let blocked: i64 = w.db.read().unwrap().query_row("SELECT count(*) FROM blocklist", [], |r| r.get(0)).unwrap();
    assert_eq!(blocked, 0);
}

#[tokio::test]
async fn a_title_with_its_own_quality_profile_is_judged_by_it_and_not_by_its_library() {
    let w = world().await;
    w.indexers.create("newznab", "Fake", &w.url, "key").unwrap();
    // The library allows 1080p only. The movie gets its own profile that takes 720p only.
    let own: i64 = {
        let conn = w.db.write();
        conn.execute(
            "INSERT INTO quality_profile (name, qualities, created_at) VALUES ('Small', '[\"Bluray-720p\"]', ?1)",
            [now()],
        )
        .unwrap();
        conn.last_insert_rowid()
    };
    let title: i64 =
        w.db.read().unwrap().query_row("SELECT title_id FROM item WHERE id = ?1", [w.item], |r| r.get(0)).unwrap();
    w.db.write().execute("UPDATE title SET quality_profile_id = ?1 WHERE id = ?2", params![own, title]).unwrap();
    let outcome = w.indexers.search_item(w.item, 0).await.unwrap();
    assert_eq!(grabbed_name(&outcome), "Heat.1995.720p.BluRay.x264-LOW");
    let best = w.indexers.releases(w.item).unwrap().into_iter().find(|r| r.title.contains("-BEST")).unwrap();
    assert!(best.rejected_reason.unwrap_or_default().contains("not in the quality profile"));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_indexers_of_one_search_are_asked_side_by_side() {
    let w = world().await;
    w.indexers.create("newznab", "First", &w.url, "key").unwrap();
    w.indexers.create("newznab", "Second", &format!("{}/", w.url), "key").unwrap();
    w.fake.delay_ms.store(800, Ordering::SeqCst);
    let started = std::time::Instant::now();
    w.indexers.search_only(w.item).await.unwrap();
    // Each answers in 0.8 s: one after the other would take 1.6 s at least.
    assert!(started.elapsed() < std::time::Duration::from_millis(1500), "{:?}", started.elapsed());
    assert_eq!(w.fake.movie_asks.lock().unwrap().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn one_indexer_answers_one_search_at_a_time_with_a_pause_between() {
    let w = world().await;
    w.indexers.create("newznab", "Fake", &w.url, "key").unwrap();
    let (first, second) = tokio::join!(w.indexers.search_only(w.item), w.indexers.search_only(w.item));
    first.unwrap();
    second.unwrap();
    let asks = w.fake.movie_asks.lock().unwrap().clone();
    assert_eq!(asks.len(), 2);
    let gap = asks[1].duration_since(asks[0]);
    assert!(gap >= std::time::Duration::from_millis(1900), "{gap:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_search_with_hundreds_of_releases_stores_them_all() {
    let w = world().await;
    w.indexers.create("newznab", "Fake", &w.url, "key").unwrap();
    w.fake.many.store(300, Ordering::SeqCst);
    w.indexers.search_only(w.item).await.unwrap();
    assert!(w.db.slow_writes().is_empty(), "{:?}", w.db.slow_writes());
    let stored: i64 = w.db.read().unwrap().query_row("SELECT count(*) FROM release", [], |r| r.get(0)).unwrap();
    assert_eq!(stored, 305);
}

#[tokio::test]
async fn a_lone_missing_episode_of_a_season_on_disk_takes_no_season_pack() {
    let w = world().await;
    w.indexers.create("newznab", "Fake", &w.url, "key").unwrap();
    let aired: Vec<Episode> = (1..=13).map(|n| (1, n, None, "2016-03-01")).collect();
    let episodes = series(&w, "Better Pack Show", "702", &aired);
    // Episodes 1 to 12 are on disk; only 13 is wanted.
    for episode in &episodes[..12] {
        w.db.write().execute("UPDATE item SET state = 'on_disk' WHERE id = ?1", [episode]).unwrap();
    }
    let outcome = w.indexers.search_item(episodes[12], 0).await.unwrap();
    assert_eq!(grabbed_name(&outcome), "Better.Pack.Show.S01E013.1080p.WEB-DL.x264-EP");
    assert_eq!(w.fake.season_asks.load(Ordering::SeqCst), 0, "no season search for one missing episode");
}

#[tokio::test]
async fn a_pack_without_the_episode_is_not_blocked_and_the_episode_takes_no_pack_again() {
    let w = world().await;
    w.indexers.create("newznab", "Fake", &w.url, "key").unwrap();
    let aired = |n| (1, n, None, "2016-03-01");
    let episodes = series(&w, "Better Pack Show", "702", &[aired(1), aired(2), aired(3)]);
    let outcome = w.indexers.search_item(episodes[0], 0).await.unwrap();
    let SearchOutcome::Grabbed { download_id, release_title, .. } = outcome else { panic!("expected a grab") };
    assert!(release_title.ends_with("-PACK"));
    // The import finds no file for episode 1 in the pack.
    w.db.write()
        .execute("UPDATE download SET state = 'failed', finished_at = ?1 WHERE id = ?2", params![now(), download_id])
        .unwrap();
    w.indexers.refuse_packs_for_download(download_id).unwrap();
    w.indexers
        .download_failed(
            download_id,
            "The release holds no file for season 1 episode 1.",
            ar_indexers::Blame::NotTheRelease,
        )
        .unwrap();
    let blocked: i64 = w.db.read().unwrap().query_row("SELECT count(*) FROM blocklist", [], |r| r.get(0)).unwrap();
    assert_eq!(blocked, 0, "the pack is good for the other episodes");
    // Episode 1 takes its single release now, and never a pack.
    let name: String =
        w.db.read()
            .unwrap()
            .query_row(
                "SELECT name FROM download WHERE item_id = ?1 AND state = 'queued' ORDER BY id DESC LIMIT 1",
                [episodes[0]],
                |r| r.get(0),
            )
            .unwrap();
    assert_eq!(name, "Better.Pack.Show.S01E01.1080p.WEB-DL.x264-EP");
    assert!(w.indexers.packs_refused(episodes[0]).unwrap().is_some());
}

#[tokio::test]
async fn two_failed_downloads_within_an_hour_pause_the_grabs_of_an_item() {
    let w = world().await;
    w.indexers.create("newznab", "Fake", &w.url, "key").unwrap();
    for _ in 0..2 {
        w.db.write()
            .execute(
                "INSERT INTO download (item_id, protocol, name, state, created_at, finished_at)
                 VALUES (?1, 'usenet', 'Heat.1995.1080p.BluRay.x264-BAD', 'failed', ?2, ?2)",
                params![w.item, now()],
            )
            .unwrap();
    }
    let calls = w.fake.calls.load(Ordering::SeqCst);
    let outcome = w.indexers.search_item(w.item, 0).await.unwrap();
    let SearchOutcome::NothingFound { retry_in_secs, .. } = outcome else {
        panic!("expected a pause, got {outcome:?}")
    };
    assert!(retry_in_secs > 5 * 3600, "{retry_in_secs}");
    assert_eq!(w.fake.calls.load(Ordering::SeqCst), calls, "nothing was searched");
    assert_eq!(w.lifecycle.item_state(w.item).unwrap(), ItemState::Unavailable);
    // A person's search now goes ahead.
    let outcome = w.indexers.search_item_with(w.item, 0, true).await.unwrap();
    assert!(matches!(outcome, SearchOutcome::Grabbed { .. }), "{outcome:?}");
}

#[tokio::test]
async fn an_item_already_unavailable_shows_that_its_grabs_are_paused() {
    let w = world().await;
    w.indexers.create("newznab", "Fake", &w.url, "key").unwrap();
    w.db.write()
        .execute("UPDATE item SET state = 'unavailable', state_detail = 'An older reason.' WHERE id = ?1", [w.item])
        .unwrap();
    for _ in 0..2 {
        w.db.write()
            .execute(
                "INSERT INTO download (item_id, protocol, name, state, created_at, finished_at)
                 VALUES (?1, 'usenet', 'Heat.1995.1080p.BluRay.x264-BAD', 'failed', ?2, ?2)",
                params![w.item, now()],
            )
            .unwrap();
    }
    w.indexers.search_item(w.item, 0).await.unwrap();
    let detail: String =
        w.db.read().unwrap().query_row("SELECT state_detail FROM item WHERE id = ?1", [w.item], |r| r.get(0)).unwrap();
    assert!(detail.starts_with("Two downloads failed within an hour"), "{detail}");
    assert!(detail.contains("6 hours"), "{detail}");
}

#[tokio::test]
async fn an_import_that_failed_for_good_fails_its_download_and_frees_its_episodes() {
    let w = world().await;
    w.indexers.create("newznab", "Fake", &w.url, "key").unwrap();
    let aired = |n| (1, n, None, "2016-03-01");
    let episodes = series(&w, "Better Pack Show", "702", &[aired(1), aired(2), aired(3)]);
    let SearchOutcome::Grabbed { download_id: pack, .. } = w.indexers.search_item(episodes[0], 0).await.unwrap() else {
        panic!("expected a grab")
    };
    // The pack arrived, and its import failed three times on a name too long for the disk.
    w.db.write().execute("UPDATE download SET state = 'importing' WHERE id = ?1", [pack]).unwrap();
    let error = "file error: File name too long (os error 36)";
    assert!(w.indexers.import_failed_for_good(pack, error).unwrap());

    let (state, reason): (String, String) =
        w.db.read()
            .unwrap()
            .query_row("SELECT state, error FROM download WHERE id = ?1", [pack], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
    assert_eq!(state, "failed");
    assert_eq!(reason, "The download could not be put in the library: file error: File name too long (os error 36)");
    // No episode is left downloading on the failed pack.
    let tied: i64 = w
        .db
        .read()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM item WHERE state = 'downloading' AND (pack_download_id = ?1
               OR id IN (SELECT item_id FROM download WHERE id = ?1))
               AND id NOT IN (SELECT item_id FROM download WHERE id != ?1 AND state NOT IN ('imported', 'failed', 'cancelled'))",
            [pack],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(tied, 0);
    // The release is kept off for a while only, not for good.
    let blame: Option<i64> =
        w.db.read().unwrap().query_row("SELECT until FROM blocklist LIMIT 1", [], |r| r.get(0)).unwrap_or(None);
    assert!(blame.is_some(), "a failure of the moment has an end");
    // A second call finds nothing importing and changes nothing.
    assert!(!w.indexers.import_failed_for_good(pack, error).unwrap());
}

#[tokio::test]
async fn a_pack_whose_file_list_names_only_other_episodes_is_stopped_before_it_is_fetched() {
    let w = world().await;
    let aired = |n| (1, n, None, "2016-03-01");
    let episodes = series(&w, "Better Pack Show", "702", &[aired(1), aired(2), aired(3)]);
    let download = |item: i64, name: &str| {
        let conn = w.db.write();
        conn.execute(
            "INSERT INTO download (item_id, protocol, name, state, created_at) VALUES (?1, 'torrent', ?2, 'downloading', ?3)",
            params![item, name, now()],
        )
        .unwrap();
        conn.last_insert_rowid()
    };
    let check = |id: i64, files: &[&str]| {
        let files: Vec<String> = files.iter().map(|f| f.to_string()).collect();
        w.indexers.pack_lacks_episode(id, &files).unwrap()
    };
    let pack = download(episodes[0], "Better.Pack.Show.S01.1080p.WEB-DL.x264-PACK");
    // Only episodes 2 and 3: it is stopped, and says why in the import's words.
    let why = check(pack, &["Pack/Better.Pack.Show.S01E02.mkv", "Pack/Better.Pack.Show.S01E03.mkv"]).unwrap();
    assert!(why.starts_with(ar_indexers::NO_FILE_FOR_EPISODE) && why.contains("season 1 episode 1"), "{why}");
    // It holds episode 1, or a file whose name says nothing, or one video: it goes on.
    assert_eq!(check(pack, &["Pack/Better.Pack.Show.S01E01.mkv", "Pack/Better.Pack.Show.S01E02.mkv"]), None);
    assert_eq!(check(pack, &["Pack/Better.Pack.Show.S01E02.mkv", "Pack/Extras.mkv"]), None);
    assert_eq!(check(pack, &["Pack/Better.Pack.Show.S01E02.mkv"]), None);

    // An anime batch of the second season, taken for season 1 episode 13, is stopped; taken for
    // season 2 episode 13, it goes on.
    {
        let conn = w.db.write();
        conn.execute("UPDATE library SET kind = 'anime'", []).unwrap();
        let title: i64 =
            conn.query_row("SELECT title_id FROM item WHERE id = ?1", [episodes[0]], |r| r.get(0)).unwrap();
        conn.execute("UPDATE title SET name = 'Made Up Show' WHERE id = ?1", [title]).unwrap();
        conn.execute("INSERT INTO title_alias (title_id, name) VALUES (?1, 'Made Up Show II')", [title]).unwrap();
        conn.execute("UPDATE item SET episode_number = 13, absolute_number = 13 WHERE id = ?1", [episodes[1]]).unwrap();
        conn.execute(
            "UPDATE item SET season_number = 2, episode_number = 13, absolute_number = 26 WHERE id = ?1",
            [episodes[2]],
        )
        .unwrap();
    }
    let batch: Vec<String> = (1..=13).map(|n| format!("[Group] Made Up Show II - {n:02} (BD 1080p).mkv")).collect();
    let batch: Vec<&str> = batch.iter().map(String::as_str).collect();
    let name = "[Group] Made Up Show II 1 - 13 [Dual Audio 1080p 10bit x265 BD]";
    assert!(check(download(episodes[1], name), &batch).is_some());
    assert_eq!(check(download(episodes[2], name), &batch), None);
}
