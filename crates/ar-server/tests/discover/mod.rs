//! Discover, against a made-up TMDB that writes down what it is asked.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use axum::extract::{Path, Query};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};

use super::Server;

type Asked = Arc<Mutex<Vec<(String, BTreeMap<String, String>)>>>;

/// Title `id` of every list: made in 1980 to 2019, an even id a comedy, of every third a rating of 8.
fn entry(id: i64) -> Value {
    let date = format!("{}-06-01", 1980 + id % 40);
    json!({
        "id": id, "title": format!("Made Up Film {id}"), "name": format!("Made Up Series {id}"),
        "release_date": date, "first_air_date": date, "overview": "Words.", "poster_path": null, "adult": false,
        "genre_ids": if id % 2 == 0 { json!([35, 16]) } else { json!([18]) },
        "original_language": if id % 4 == 0 { "ja" } else { "en" },
        "vote_average": if id % 3 == 0 { 8.0 } else { 5.0 }, "vote_count": 100, "popularity": id
    })
}

async fn start() -> (Server, Asked) {
    let asked = Asked::default();
    let notes = asked.clone();
    let answer = move |Path(path): Path<String>, Query(q): Query<BTreeMap<String, String>>| {
        let notes = notes.clone();
        async move {
            // `few` has two titles, `many` more than the server looks through, everything else three pages.
            let (pages, last) = match q.get("query").map(String::as_str) {
                Some("few") => (1, 2),
                Some("many") => (30, 600),
                _ => (3, 60),
            };
            let page: i64 = q.get("page").and_then(|p| p.parse().ok()).unwrap_or(1);
            notes.lock().unwrap().push((path.clone(), q));
            let results: Vec<Value> = ((page - 1) * 20 + 1..=(page * 20).min(last)).map(entry).collect();
            if path.starts_with("genre/") {
                return Json(json!({"genres": [{"id": 16, "name": "Animation"}, {"id": 35, "name": "Comedy"}]}));
            }
            Json(json!({"page": page, "total_pages": pages, "total_results": last, "results": results}))
        }
    };
    (Server::start_with(Router::new().route("/3/{*path}", get(answer))).await, asked)
}

fn ids(page: &Value) -> Vec<i64> {
    page["results"].as_array().unwrap().iter().map(|r| r["tmdbId"].as_i64().unwrap()).collect()
}

/// Every page of a list, one after another.
async fn all(server: &Server, cookie: &str, path: &str) -> (Vec<i64>, Vec<Value>) {
    let (mut out, mut pages, mut cursor) = (Vec::new(), Vec::new(), String::new());
    loop {
        let page = server.get(cookie, &format!("{path}{cursor}")).await;
        let found = ids(&page);
        assert!(!found.is_empty() || pages.is_empty(), "an empty page: {path}{cursor}");
        out.extend(found);
        let next = page["nextCursor"].as_str().map(|c| format!("&cursor={c}"));
        pages.push(page);
        match next {
            Some(next) => cursor = next,
            None => return (out, pages),
        }
    }
}

#[tokio::test]
async fn filters_go_to_tmdb_where_it_takes_them() {
    let (server, asked) = start().await;
    let admin = server.admin().await;
    let ask = async |path: &str| {
        asked.lock().unwrap().clear();
        server.get(&admin, path).await;
        asked.lock().unwrap().first().cloned().unwrap()
    };
    let (path, q) =
        ask("/discover?kind=movie&list=popular&genre=35%7C18&year=1990-1999&rating=7.5&sort=rated&owned=show").await;
    assert_eq!(path, "discover/movie");
    let has = |q: &BTreeMap<String, String>, name: &str| q.get(name).cloned().unwrap_or_default();
    assert_eq!(has(&q, "with_genres"), "35,18");
    assert_eq!(has(&q, "primary_release_date.gte"), "1990-01-01");
    assert_eq!(has(&q, "primary_release_date.lte"), "1999-12-31");
    assert_eq!((has(&q, "vote_average.gte"), has(&q, "vote_count.gte")), ("7.5".into(), "200".into()));
    assert_eq!(has(&q, "sort_by"), "vote_average.desc");

    // The list and the filter together: what is to come, and not later than that year.
    let (_, q) = ask("/discover?kind=series&list=upcoming&year=1990-2990").await;
    let from = has(&q, "first_air_date.gte");
    assert!(from.as_str() > "2026-01-01" && has(&q, "first_air_date.lte") == "2990-12-31", "{q:?}");
    let (path, q) = ask("/discover?kind=anime&list=on_the_air&genre=35&sort=newest").await;
    assert_eq!((path.as_str(), has(&q, "with_genres")), ("discover/tv", "16,35".into()));
    assert_eq!(has(&q, "with_original_language"), "ja");
    assert!(has(&q, "air_date.gte") < has(&q, "air_date.lte") && has(&q, "sort_by") == "first_air_date.desc");
    // One year goes to the search by words too.
    let (path, q) = ask("/discover?kind=movie&q=made&year=1999").await;
    assert_eq!((path.as_str(), has(&q, "primary_release_year")), ("search/movie", "1999".into()));
    assert_eq!(ask("/discover?kind=series").await.0, "trending/tv/week");

    // The same again costs no call, also after another filter in between.
    asked.lock().unwrap().clear();
    server.get(&admin, "/discover?kind=series").await;
    server.get(&admin, "/discover?kind=movie&q=made&year=1999").await;
    assert_eq!(asked.lock().unwrap().len(), 0);

    let filters = server.get(&admin, "/discover/filters?kind=anime").await;
    assert_eq!(filters["genres"], json!([{"id": 35, "name": "Comedy"}]));
    assert_eq!(filters["lists"], json!(["trending", "popular", "upcoming", "on_the_air", "recommended"]));
    assert_eq!(server.get(&admin, "/discover/filters?kind=music").await["lists"], json!([]));
    for wrong in ["kind=films", "list=best", "list=on_the_air", "genre=Comedy", "sort=name", "cursor=x"] {
        assert_eq!(server.call(&admin, "GET", &format!("/discover?{wrong}"), json!({})).await.0, 400, "{wrong}");
    }
}

#[tokio::test]
async fn words_take_every_filter_and_the_pages_and_totals_are_true() {
    let (server, asked) = start().await;
    let admin = server.admin().await;
    // Nothing but words: as TMDB has them, also what is here, and as far as there is more.
    let (found, pages) = all(&server, &admin, "/discover?q=many").await;
    assert_eq!(found, (1..=600).collect::<Vec<_>>());
    assert_eq!((&pages[0]["total"], &pages[0]["among"]), (&json!(600), &Value::Null));

    // With filters: of the first 200, and it says so. Each page asks nothing more of TMDB.
    asked.lock().unwrap().clear();
    let (found, pages) = all(&server, &admin, "/discover?q=many&genre=35&rating=7&year=1980-1999").await;
    let wanted: Vec<i64> = (1..=200).filter(|id| id % 6 == 0 && id % 40 < 20).collect();
    assert_eq!(found, wanted);
    assert!(pages.iter().all(|p| p["total"] == wanted.len() && p["among"] == 200));
    assert_eq!(asked.lock().unwrap().len(), 0, "those pages were read just now");
    let first = server.get(&admin, "/discover?q=many&sort=newest").await;
    assert!(first["results"].as_array().unwrap().iter().all(|r| r["year"].as_i64().unwrap() >= 2016), "{first}");

    // Fewer than that: all were looked at.
    let page = server.get(&admin, "/discover?q=few&genre=35").await;
    assert_eq!((ids(&page), &page["total"], &page["among"]), (vec![2], &json!(1), &Value::Null));
    assert_eq!(server.get(&admin, "/discover?q=few&genre=99").await["total"], 0);
    // Anime is told apart also among words.
    let (found, _) = all(&server, &admin, "/discover?kind=anime&q=made").await;
    assert_eq!(found, (1..=60).filter(|id| id % 4 == 0).collect::<Vec<_>>());
    // Trending takes no filters at TMDB either.
    let (found, pages) = all(&server, &admin, "/discover?list=trending&genre=18").await;
    assert_eq!(found, (1..=60).filter(|id| id % 2 == 1).collect::<Vec<_>>());
    assert_eq!(pages[0]["total"], 30);
}

#[tokio::test]
async fn each_title_says_how_it_stands_with_it_here() {
    let (server, _) = start().await;
    let admin = server.admin().await;
    let person = server.person("sam").await;
    let other = server.person("alex").await;
    server.own(&[1, 2, 3, 4, 5, 6]);
    server
        .db
        .write()
        .execute_batch(
            "INSERT INTO library (id, name, kind, folder, quality_profile_id, created_at)
               SELECT 1, 'Films', 'movie', 'films', id, 0 FROM quality_profile LIMIT 1;
             UPDATE title SET library_id = 1;
             INSERT INTO item (id, title_id, kind, state, state_changed_at)
               SELECT id, id, 'movie', CASE id WHEN 1 THEN 'on_disk' WHEN 2 THEN 'downloading' WHEN 3 THEN 'wanted'
                 ELSE 'not_on_disk' END, 0 FROM title;
             INSERT INTO media_file (item_id, library_id, path, size_bytes, added_at) VALUES (1, 1, 'a', 1, 0);
             INSERT INTO request (user_id, title_id, state, created_at)
               SELECT id, 4, 'active', 0 FROM user WHERE username = 'sam';
             INSERT INTO request (user_id, title_id, state, created_at)
               SELECT id, 5, 'pending', 0 FROM user WHERE username = 'sam';",
        )
        .unwrap();
    let standing = async |cookie: &str| {
        let page = server.get(cookie, "/discover?list=popular&owned=show").await;
        let first = page["results"].as_array().unwrap()[..7].to_vec();
        first.iter().map(|r| (r["status"].as_str().unwrap().to_string(), r["titleId"].as_i64())).collect::<Vec<_>>()
    };
    let words = ["in_library", "downloading", "requested", "requested", "waiting", "none", "none"];
    let here = [Some(1), Some(2), Some(3), Some(4), Some(5), Some(6), None];
    let wanted: Vec<_> = words.iter().map(|w| w.to_string()).zip(here).collect();
    assert_eq!(standing(&person).await, wanted);
    assert_eq!(standing(&admin).await, wanted);
    // What somebody else asked for and waits is not told.
    assert_eq!(standing(&other).await[4], ("none".into(), Some(5)));

    // Hidden is only what is here; what is on its way stays to be seen.
    let page = server.get(&person, "/discover?list=popular").await;
    assert_eq!((ids(&page)[..3].to_vec(), &page["hidden"], &page["total"]), (vec![2, 3, 4], &json!(1), &Value::Null));
    let (found, pages) = all(&server, &person, "/discover?list=popular").await;
    assert_eq!((found.len(), pages.len()), (59, 3));
    // Words show it, unless it is hidden by hand.
    assert_eq!(ids(&server.get(&person, "/discover?q=few").await), [1, 2]);
    assert_eq!(ids(&server.get(&person, "/discover?q=few&owned=hide").await), [2]);

    // No recommendation: what is here, and what they have seen though its file is gone. What is on its way stays.
    server
        .db
        .write()
        .execute(
            "INSERT INTO watch_state (user_id, item_id, played_at) SELECT id, 6, 1 FROM user WHERE username = 'sam'",
            [],
        )
        .unwrap();
    let page = server.get(&person, "/discover?list=recommended").await;
    let found = ids(&page);
    assert!(page["basedOn"].as_i64().unwrap() > 0 && found.contains(&2) && found.contains(&3), "{page}");
    assert!(!found.contains(&1) && !found.contains(&6), "{found:?}");
    let page = server.get(&person, "/discover?list=recommended&owned=show").await;
    assert!(ids(&page).contains(&1), "{page}");

    // A library that is not theirs: as if it were not there.
    let id: i64 =
        server.db.read().unwrap().query_row("SELECT id FROM user WHERE username = 'alex'", [], |r| r.get(0)).unwrap();
    server.db.write().execute("UPDATE user SET all_libraries = 0 WHERE id = ?1", [id]).unwrap();
    assert_eq!(standing(&other).await[0], ("none".into(), None));
}

#[tokio::test]
async fn a_childs_profile_has_no_discover_and_searches_only_its_library() {
    let (server, asked) = start().await;
    server.admin().await;
    // Signed in and in the profile of a child.
    let (child, _) = server.child("sam").await;
    asked.lock().unwrap().clear();
    for path in ["/discover", "/discover?q=made", "/discover/filters", "/search?q=made", "/discover/movie/1", "/genres"]
    {
        let (status, answer) = server.call(&child, "GET", path, json!({})).await;
        assert_eq!((status, &answer["error"]["code"]), (403, &json!("child_profile")), "{path}");
    }
    let found = server.get(&child, "/play/library?kind=movie&q=small").await;
    assert_eq!((&found["total"], &found["tiles"][0]["titleName"]), (&json!(1), &json!("Small")));
    assert_eq!(server.get(&child, "/play/library?q=scary").await["total"], 0);
    assert_eq!(server.get(&child, "/play/library?q=elsewhere").await["total"], 0);
    assert!(asked.lock().unwrap().is_empty(), "nothing was asked outside");
}
