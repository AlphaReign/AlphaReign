//! How much a night asks an indexer (docs/nightly-search.md), with an invented indexer that counts and can say "enough".

use std::collections::HashMap;
use std::time::Instant;

use axum::http::StatusCode;

use super::night::single;
use super::*;

type Asked = HashMap<String, String>;

/// An indexer that finds by season, episode and words, as a real one does.
#[derive(Default)]
struct Counting {
    asked: Vec<Asked>,
    releases: Vec<String>,
    /// It says that it has so many, whatever it gives.
    says_total: Option<usize>,
    /// From this call on it says that its limit is reached, in this way.
    enough: Option<(usize, &'static str)>,
}

type Counter = Arc<Mutex<Counting>>;

async fn answer(State(counter): State<Counter>, Query(q): Query<Asked>) -> (StatusCode, String) {
    let mut c = counter.lock().unwrap();
    c.asked.push(q.clone());
    if let Some((_, how)) = c.enough.filter(|(from, _)| c.asked.len() >= *from) {
        return match how {
            "429" => (StatusCode::TOO_MANY_REQUESTS, String::new()),
            code => (StatusCode::OK, format!("<error code=\"{code}\" description=\"Limit reached\"/>")),
        };
    }
    let number = |key: &str| q.get(key).and_then(|n| n.parse::<i64>().ok());
    let words = q.get("q").map(|text| text.to_lowercase()).unwrap_or_default();
    let fits = |name: &&String| {
        let name = name.to_lowercase();
        let by_number = match (number("season"), number("ep")) {
            (Some(s), Some(e)) => name.contains(&format!(".s{s:02}e{e:02}.")),
            (Some(s), None) => name.contains(&format!(".s{s:02}")),
            _ => true,
        };
        let has: Vec<&str> = name.split(|c: char| !c.is_alphanumeric()).collect();
        by_number && words.split_whitespace().all(|word| has.contains(&word))
    };
    let found: Vec<&String> = c.releases.iter().filter(fits).collect();
    let total = c.says_total.unwrap_or(found.len());
    let items: String = found
        .iter()
        .map(|name| {
            format!(
                "<item><title>{name}</title><guid>{name}</guid><link>http://indexer.test/{name}</link>\
                 <newznab:attr name=\"size\" value=\"900000000\"/></item>"
            )
        })
        .collect();
    let response = format!("<newznab:response offset=\"0\" total=\"{total}\"/>");
    (StatusCode::OK, format!("<rss xmlns:newznab=\"x\"><channel>{response}{items}</channel></rss>"))
}

impl World {
    /// The invented indexer is one that counts.
    async fn counting(&self) -> Counter {
        let counter = Counter::default();
        let url = serve(&counter).await;
        self.db().write().execute("UPDATE indexer SET url = ?1", [url]).unwrap();
        counter
    }

    /// So many films that are missing, with ids from 100 on.
    fn missing_films(&self, many: i64) {
        self.run(&format!(
            "DELETE FROM request; UPDATE item SET state = 'not_on_disk';
             WITH RECURSIVE n(i) AS (SELECT 100 UNION ALL SELECT i + 1 FROM n WHERE i < 99 + {many})
             INSERT INTO title (id, kind, library_id, name, sort_name, year, added_at)
               SELECT i, 'movie', 1, 'Made Up Film ' || i, 'x', 2020, 1 FROM n;
             INSERT INTO item (id, title_id, kind, state, state_changed_at) SELECT id, id, 'movie', 'wanted', 1 FROM title WHERE id >= 100;"
        ));
    }

    /// So many films on disk in a lower quality than the profile wants, with ids from 500 on.
    pub(super) fn films_below(&self, many: i64) {
        self.run(&format!(
            "WITH RECURSIVE n(i) AS (SELECT 500 UNION ALL SELECT i + 1 FROM n WHERE i < 499 + {many})
             INSERT INTO title (id, kind, library_id, name, sort_name, year, added_at)
               SELECT i, 'movie', 1, 'Low Film ' || i, 'x', 2020, 1 FROM n;
             INSERT INTO item (id, title_id, kind, state, state_changed_at) SELECT id, id, 'movie', 'on_disk', 1 FROM title WHERE id >= 500;
             INSERT INTO media_file (item_id, library_id, path, size_bytes, quality, release_name, added_at)
               SELECT id, 1, 'x/' || id || '.mkv', 1, 'WEB-1080p', 'Low.Film.' || id || '.2020.1080p.WEB-DL.H.264-ONE', 1
                 FROM title WHERE id >= 500;"
        ));
    }

    fn last_night(&self) -> ar_rules::night::Night {
        self.state.file_rules.nights().unwrap().remove(0)
    }

    /// The items of the last night that were looked for, in their order.
    fn looked(&self) -> String {
        self.text(
            "SELECT coalesce(group_concat(item_id), '') FROM (SELECT item_id FROM night_item
              WHERE run_id = (SELECT max(id) FROM night_run) AND state IN ('nothing', 'found') ORDER BY place)",
        )
    }

    /// Time goes by: so many days.
    fn days_go_by(&self, days: i64) {
        self.run(&format!(
            "UPDATE item SET night_at = night_at - {days} * 86400; UPDATE indexer_query SET at = at - {days} * 86400;
             UPDATE season_served SET at = at - {days} * 86400; UPDATE season_search SET searched_at = searched_at - {days} * 86400;
             UPDATE indexer SET limit_at = limit_at - {days} * 86400, disabled_until = NULL, failures = 0;"
        ));
    }
}

async fn serve(counter: &Counter) -> String {
    let app = Router::new().route("/api", get(answer)).with_state(counter.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

fn calls(counter: &Counter) -> usize {
    counter.lock().unwrap().asked.len()
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_daily_limit_a_night_has_one_of_its_own() {
    let w = World::new().await;
    let counter = w.counting().await;
    assert_eq!(w.state.settings.get_int("nightly.most_calls"), 300);
    w.state.settings.set("nightly.most_calls", json!(10)).unwrap();
    w.missing_films(12);
    // Two calls for each: by its number, and by its name.
    w.run("INSERT INTO external_id (title_id, source, value) SELECT id, 'imdb', 'tt' || id FROM title WHERE id >= 100");
    // What the day's searches send meanwhile counts too, and the night is not to send one call more.
    w.run("INSERT INTO indexer_query (indexer_id, at, calls, ok, found, ms) VALUES (1, unixepoch() + 60, 3, 1, 0, 1)");
    w.night().await;
    assert_eq!(calls(&counter), 7, "to the last call, and none more");
    assert_eq!(w.number("SELECT sum(calls) FROM indexer_query"), 10, "each call is counted");
    let night = w.last_night();
    assert_eq!((night.ended.as_deref(), night.looked, night.not_reached), (Some("limits"), 4, 8));
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_and_dub_go_first_and_the_rest_gets_what_is_left() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    w.japanese_show(1).await;
    w.counting().await;
    w.missing_films(3);
    w.films_below(2);
    // These waited the longest, and come last all the same.
    w.run("UPDATE item SET night_at = unixepoch() - 86400 WHERE id < 500; UPDATE item SET state = 'on_disk' WHERE id = 11");
    w.night().await;
    let order = "SELECT group_concat(item_id) FROM (SELECT item_id FROM night_item ORDER BY place)";
    assert_eq!(w.text(order), "100,101,11,102,500,501");

    // The next night has calls for the first four only.
    w.state.settings.set("nightly.most_calls", json!(10)).unwrap();
    w.days_go_by(30);
    w.run("INSERT INTO indexer_query (indexer_id, at, calls, ok, found, ms) VALUES (1, unixepoch() + 60, 4, 1, 0, 1)");
    w.night().await;
    assert!(!w.looked().contains('5'), "{}", w.looked());
    assert_eq!(w.last_night().ended.as_deref(), Some("limits"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_with_nothing_better_waits_7_then_14_then_30_nights() {
    let w = World::new().await;
    w.counting().await;
    w.films_below(1);
    w.run("DELETE FROM request; UPDATE item SET state = 'not_on_disk' WHERE id = 1");
    w.night().await;
    assert_eq!(w.looked(), "500");
    for nights in [7, 14, 30, 30] {
        w.days_go_by(nights - 1);
        assert_eq!(w.night().await, [], "{nights}");
        w.days_go_by(1);
        assert_eq!(w.night().await.len(), 1, "{nights}");
    }
    // Another file, or a person who wants it, begins anew.
    w.run("UPDATE media_file SET added_at = unixepoch() + 5 WHERE item_id = 500");
    assert_eq!(w.night().await.len(), 1);
    w.run("UPDATE media_file SET added_at = 1 WHERE item_id = 500");
    assert_eq!((w.night().await.len(), w.number("SELECT better_misses FROM item WHERE id = 500")), (0, 1));
    w.state.file_rules.set_good_enough(500, false).unwrap();
    assert_eq!(w.night().await.len(), 1);
}

/// The show with six episodes in Japanese, at an indexer that counts.
async fn six_without_a_dub(w: &World) -> Counter {
    w.japanese_show(6).await;
    let counter = w.counting().await;
    counter.lock().unwrap().releases =
        (1..=6).map(|n| format!("Made.Up.Show.S01E0{n}.1080p.WEB-DL.H.265-ONE")).collect();
    counter
}

#[tokio::test(flavor = "multi_thread")]
async fn one_search_serves_every_episode_without_the_dub() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let counter = six_without_a_dub(&w).await;
    // Two of them have the dub at the indexer.
    counter.lock().unwrap().releases.extend([single(2), single(5)]);
    let night = w.night().await;
    let states: Vec<&str> = night.iter().map(|row| row.1.as_str()).collect();
    assert_eq!(states, ["coming", "coming", "nothing", "nothing", "nothing", "nothing"], "{night:?}");
    assert_eq!(
        w.text("SELECT group_concat(name) FROM (SELECT name FROM download WHERE wish = 'dub' ORDER BY id)"),
        format!("{},{}", single(2), single(5))
    );
    // The season by its number, and its pack by name.
    assert_eq!(calls(&counter), 2, "{:?}", counter.lock().unwrap().asked);
    assert!(night[2].2.contains("No release that may be taken says that it has the dub"), "{night:?}");

    // It is asked again the next night, also when the last call goes into it: the rest costs none.
    w.days_go_by(1);
    w.state.settings.set("nightly.most_calls", json!(10)).unwrap();
    w.run("INSERT INTO indexer_query (indexer_id, at, calls, ok, found, ms) VALUES (1, unixepoch() + 60, 8, 1, 0, 1)");
    w.night().await;
    assert_eq!(calls(&counter), 4);
    let night = w.last_night();
    assert_eq!((night.ended.as_deref(), night.looked, night.not_reached), (Some("done"), 4, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_that_is_not_whole_leaves_each_episode_its_search() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let counter = six_without_a_dub(&w).await;
    // Far more than may be read for six episodes.
    counter.lock().unwrap().says_total = Some(5_000);
    w.night().await;
    let by_episode = |c: &Counter| {
        let asked = &c.lock().unwrap().asked;
        asked.iter().filter(|q| q.contains_key("ep")).map(|q| q["ep"].clone()).collect::<Vec<_>>()
    };
    assert_eq!(by_episode(&counter), ["1", "2", "3", "4", "5", "6"]);
    assert_eq!(calls(&counter), 2 + 6, "the other pages are not read for nothing");

    // An episode the season brought nothing for is searched for by itself, and only that one.
    w.days_go_by(1);
    {
        let mut c = counter.lock().unwrap();
        (c.says_total, c.asked) = (None, Vec::new());
        c.releases.retain(|name| !name.contains("E04"));
    }
    w.night().await;
    assert_eq!(by_episode(&counter), ["4"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_indexer_that_says_enough_is_left_alone_for_the_night() {
    for how in ["429", "500", "501"] {
        let w = World::new().await;
        let counter = w.counting().await;
        let other = Counter::default();
        let url = serve(&other).await;
        w.state.indexers.create("newznab", "Another", &url, "key").unwrap();
        other.lock().unwrap().asked.clear();
        w.missing_films(4);
        counter.lock().unwrap().enough = Some((2, how));
        // Its second call is in the middle of a search: by number, then by name.
        w.run("INSERT INTO external_id (title_id, source, value) VALUES (100, 'imdb', 'tt100')");
        assert!(w.state.file_rules.begin_now().unwrap());
        for _ in 0..4 {
            w.state.file_rules.go_on(Instant::now()).await.unwrap();
            // By day it would be asked again after a minute.
            w.run("UPDATE indexer SET disabled_until = NULL");
        }
        w.state.file_rules.go_on(Instant::now()).await.unwrap();
        assert_eq!((calls(&counter), calls(&other)), (2, 5), "{how}: the other one goes on");
        assert_eq!(w.last_night().ended.as_deref(), Some("done"));

        // The next night it is asked again. When all say so, the night is over.
        w.days_go_by(1);
        other.lock().unwrap().enough = Some((0, how));
        w.night().await;
        assert_eq!((calls(&counter), calls(&other)), (3, 6), "{how}");
        let night = w.last_night();
        assert_eq!((night.ended.as_deref(), night.not_reached), (Some("limits"), 3), "{how}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_report_says_how_many_were_not_reached() {
    let w = World::new().await;
    let counter = w.counting().await;
    w.missing_films(5);
    counter.lock().unwrap().enough = Some((3, "500"));
    let night = w.night().await;
    assert_eq!(night.iter().filter(|row| row.1 == "planned").count(), 2, "{night:?}");
    let told = serde_json::to_value(w.last_night()).unwrap();
    assert_eq!((&told["ended"], &told["planned"], &told["notReached"]), (&json!("limits"), &json!(5), &json!(2)));
    // They are first in line the next night.
    counter.lock().unwrap().enough = None;
    w.days_go_by(1);
    w.night().await;
    assert!(w.looked().starts_with("103,104,"), "{}", w.looked());
}

/// A site that is searched by words, as nyaa is: a page is 75 at most.
async fn feed(State(counter): State<Counter>, Query(q): Query<Asked>) -> String {
    let mut c = counter.lock().unwrap();
    c.asked.push(q.clone());
    let words = q["q"].to_lowercase();
    let items: String = c
        .releases
        .iter()
        .enumerate()
        .filter(|(_, name)| {
            let name = name.to_lowercase();
            let has: Vec<&str> = name.split(|c: char| !c.is_alphanumeric()).collect();
            words.split_whitespace().all(|word| has.contains(&word))
        })
        .take(75)
        .map(|(n, name)| {
            format!(
                "<item><title>{name}</title><guid>http://nyaa.test/view/{n}</guid><link>http://nyaa.test/{n}.torrent</link>\
                 <nyaa:seeders>9</nyaa:seeders><nyaa:infoHash>{n:040x}</nyaa:infoHash><nyaa:size>900 MiB</nyaa:size></item>"
            )
        })
        .collect();
    format!("<rss><channel><title>nyaa</title>{items}</channel></rss>")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_name_alone_serves_every_episode_of_an_anime() {
    if !have_tools() {
        return;
    }
    let w = World::new().await;
    let counter = six_without_a_dub(&w).await;
    w.run(
        "UPDATE library SET kind = 'anime' WHERE id = 2; UPDATE item SET absolute_number = episode_number WHERE title_id = 2;
         DELETE FROM external_id WHERE title_id = 2;",
    );
    // Posted by its count alone, which a season by number does not find.
    let posted = "[ONE] Made Up Show - 03 (Dual Audio) [WEB-DL 1080p]".to_string();
    counter.lock().unwrap().releases = vec![posted.clone()];
    let site = Counter::default();
    let app = Router::new().route("/", get(feed)).with_state(site.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    w.state.indexers.create("nyaa", "A site", &url, "").unwrap();
    site.lock().unwrap().releases = vec!["[TWO] Made Up Show - 05 (Dual Audio) [WEB-DL 1080p]".into()];

    w.night().await;
    let names = "SELECT group_concat(name) FROM (SELECT name FROM download WHERE wish = 'dub' ORDER BY item_id)";
    assert_eq!(w.text(names), format!("{posted},[TWO] Made Up Show - 05 (Dual Audio) [WEB-DL 1080p]"));
    assert_eq!(calls(&counter), 2, "the name among all shows, and among anime: {:?}", counter.lock().unwrap().asked);
    assert_eq!(calls(&site), 1, "{:?}", site.lock().unwrap().asked);

    // A full page is not all there is: each episode is searched for by itself there.
    w.days_go_by(1);
    w.run("UPDATE download SET state = 'imported'");
    {
        let mut s = site.lock().unwrap();
        s.asked.clear();
        s.releases = (0..80).map(|n| format!("[G{n}] Made Up Show - 01 [WEB-DL 1080p]")).collect();
    }
    w.night().await;
    assert!(site.lock().unwrap().asked.iter().any(|q| q["q"] == "Made Up Show 06"), "{:?}", site.lock().unwrap().asked);
    assert_eq!(calls(&counter), 4);
}
