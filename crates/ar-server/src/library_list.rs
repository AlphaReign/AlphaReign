//! A library as a list for the apps: sorted, filtered and searched, in pages, with the tiles of the
//! home. Only titles with a file here, unless asked otherwise, and only from the libraries the person
//! may see. Contract in docs/streaming/api.md.

use ar_db::rusqlite::types::Value as Bind;
use ar_db::rusqlite::{Connection, params_from_iter};
use axum::extract::{Query, State};
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::auth::User;
use crate::error::{ApiError, ApiResult};
use crate::home::{Tile, Viewer};

pub fn routes() -> Router<AppState> {
    Router::new().route("/play/library", get(list)).route("/play/library/filters", get(filters))
}

#[derive(Debug, Default, Deserialize)]
pub struct ListQuery {
    library: Option<i64>,
    q: Option<String>,
    sort: Option<String>,
    order: Option<String>,
    genre: Option<String>,
    /// A TMDB person id, or a part of a name.
    person: Option<String>,
    year: Option<i64>,
    watched: Option<String>,
    /// `all`: titles without a file too. `missing`: only those.
    show: Option<String>,
    cursor: Option<String>,
    limit: Option<i64>,
}

/// Everything the list needs of a title, worked out for the viewer (?1), the share that counts as
/// watched (?2) and today (?3). Of a series only episodes that were shown count, and no specials.
const FACTS: &str = "
  SELECT t.id, t.kind, t.name, t.sort_name, t.year, t.poster_path, t.backdrop_path, t.library_id, d.rating,
         min(CASE WHEN f.item_id IS NOT NULL THEN i.id END) AS file_item,
         coalesce(max(f.added_at), t.added_at) AS added,
         count(DISTINCT i.id) AS items,
         count(DISTINCT CASE WHEN w.item_id IS NOT NULL OR (p.duration > 0 AND p.position >= p.duration * ?2)
                        THEN i.id END) AS seen,
         max(CASE WHEN p.position >= 1 THEN 1 ELSE 0 END) AS begun,
         max(max(coalesce(w.played_at, 0), coalesce(p.updated_at, 0))) AS played,
         max(CASE WHEN i.kind = 'movie' THEN p.position END) AS position,
         max(CASE WHEN i.kind = 'movie' THEN p.duration END) AS duration,
         count(DISTINCT f.item_id) AS files
    FROM title t
    LEFT JOIN item i ON i.title_id = t.id
     AND (i.kind = 'movie' OR (i.kind = 'episode' AND i.season_number > 0
          AND (i.air_date <= ?3 OR EXISTS (SELECT 1 FROM media_file x WHERE x.item_id = i.id AND x.deleted_at IS NULL))))
    LEFT JOIN media_file f ON f.item_id = i.id AND f.deleted_at IS NULL
    LEFT JOIN watch_state w ON w.item_id = i.id AND w.user_id = ?1
    LEFT JOIN play_position p ON p.item_id = i.id AND p.user_id = ?1
    LEFT JOIN title_details d ON d.title_id = t.id
   WHERE t.kind IN ('movie', 'series')";

pub fn like(text: &str) -> String {
    format!("%{}%", text.trim().replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"))
}

/// The WHERE part that keeps to what the viewer may see, and its values.
fn visible(conn: &Connection, v: &Viewer) -> Result<String, ar_db::rusqlite::Error> {
    let mut stmt = conn.prepare_cached("SELECT id FROM library")?;
    let all: Vec<i64> = stmt.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
    let ids: Vec<String> = all.into_iter().filter(|id| v.shows(Some(*id))).map(|id| id.to_string()).collect();
    let mut out = format!("(t.library_id IN ({})", ids.join(","));
    if v.shows(None) {
        out.push_str(" OR t.library_id IS NULL");
    }
    out.push_str(&format!(") AND {}", v.age));
    Ok(out)
}

pub struct Page {
    pub tiles: Vec<Tile>,
    pub total: i64,
    pub next: Option<String>,
}

pub fn page(conn: &Connection, v: &Viewer, q: &ListQuery) -> ApiResult<Page> {
    let mut sql = format!("{FACTS} AND {}", visible(conn, v)?);
    let mut binds: Vec<Bind> = vec![v.user_id.into(), v.watched_share.into(), v.today.clone().into()];
    let mut bind = |value: Bind| {
        binds.push(value);
        format!("?{}", binds.len())
    };
    let given = |s: &Option<String>| s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    if let Some(text) = given(&q.q) {
        let b = bind(like(&text).into());
        sql.push_str(&format!(
            " AND (t.name LIKE {b} ESCAPE '\\' OR t.original_name LIKE {b} ESCAPE '\\'
               OR EXISTS (SELECT 1 FROM title_alias a WHERE a.title_id = t.id AND a.name LIKE {b} ESCAPE '\\'))"
        ));
    }
    if let Some(genre) = given(&q.genre) {
        let b = bind(genre.into());
        sql.push_str(&format!(" AND EXISTS (SELECT 1 FROM title_genre g WHERE g.title_id = t.id AND g.name = {b})"));
    }
    if let Some(person) = given(&q.person) {
        let (b, how) = match person.parse::<i64>() {
            Ok(id) => (bind(id.into()), "h.person_id = "),
            Err(_) => (bind(like(&person).into()), "h.name LIKE "),
        };
        let escape = if how.ends_with("LIKE ") { " ESCAPE '\\'" } else { "" };
        sql.push_str(&format!(
            " AND EXISTS (SELECT 1 FROM title_person h WHERE h.title_id = t.id AND {how}{b}{escape})"
        ));
    }
    if let Some(year) = q.year {
        let b = bind(year.into());
        sql.push_str(&format!(" AND t.year = {b}"));
    }
    sql.push_str(" GROUP BY t.id");
    let mut keep = Vec::new();
    let show = given(&q.show);
    match show.as_deref() {
        None => keep.push("files > 0"),
        Some("missing") => keep.push("files = 0"),
        Some("all") => {}
        Some(_) => return Err(ApiError::bad_request("show is all or missing.")),
    }
    match given(&q.watched).as_deref() {
        None => {}
        Some("yes") => keep.push("items > 0 AND seen >= items"),
        Some("started") => keep.push("seen < items AND (seen > 0 OR begun = 1)"),
        Some("no") => keep.push("seen = 0 AND begun = 0"),
        Some(_) => return Err(ApiError::bad_request("watched is yes, no or started.")),
    }
    let keep = if keep.is_empty() { "1".to_string() } else { keep.join(" AND ") };
    let (column, down) = match given(&q.sort).as_deref().unwrap_or("name") {
        "name" => ("sort_name COLLATE NOCASE", false),
        "added" => ("added", true),
        "year" => ("year", true),
        "rating" => ("rating", true),
        "played" => ("nullif(played, 0)", true),
        _ => return Err(ApiError::bad_request("sort is name, added, year, rating or played.")),
    };
    let down = match given(&q.order).as_deref() {
        None => down,
        Some("asc") => false,
        Some("desc") => true,
        Some(_) => return Err(ApiError::bad_request("order is asc or desc.")),
    };
    let from: i64 = match given(&q.cursor) {
        None => 0,
        Some(c) => {
            c.parse().ok().filter(|n| *n >= 0).ok_or_else(|| ApiError::bad_request("That cursor is not one."))?
        }
    };
    let limit = q.limit.unwrap_or(60).clamp(1, 200);
    let direction = if down { "DESC" } else { "ASC" };
    let total: i64 = conn
        .prepare_cached(&format!("SELECT count(*) FROM ({sql}) WHERE {keep}"))?
        .query_row(params_from_iter(binds.iter()), |r| r.get(0))?;
    // What is not known comes last whichever way the list goes.
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT * FROM ({sql}) WHERE {keep}
          ORDER BY {column} IS NULL, {column} {direction}, sort_name COLLATE NOCASE, id LIMIT {limit} OFFSET {from}"
    ))?;
    let share = v.watched_share;
    let mut tiles = stmt
        .query_map(params_from_iter(binds.iter()), |r| {
            let movie = r.get::<_, String>("kind")? == "movie";
            let (items, seen): (i64, i64) = (r.get("items")?, r.get("seen")?);
            let file_item: Option<i64> = r.get("file_item")?;
            let position: Option<f64> = r.get("position")?;
            let duration: Option<f64> = r.get::<_, Option<f64>>("duration")?.filter(|d| *d > 0.0);
            let along = position.zip(duration).map(|(p, d)| (p / d).clamp(0.0, 1.0)).filter(|a| *a < share);
            Ok(Tile {
                title_id: r.get("id")?,
                title_name: r.get("name")?,
                title_kind: r.get("kind")?,
                year: r.get("year")?,
                poster_path: r.get("poster_path")?,
                backdrop_path: r.get("backdrop_path")?,
                item_id: file_item.filter(|_| movie),
                item_name: None,
                season_number: None,
                episode_number: None,
                position: if along.is_some() { position.unwrap_or(0.0) } else { 0.0 },
                duration,
                playable: movie && file_item.is_some(),
                state: None,
                air_date: None,
                note: (!movie && seen > 0 && seen < items).then(|| format!("{seen} of {items} watched")),
                progress: if items > 0 && seen >= items {
                    Some(1.0)
                } else if movie {
                    along.filter(|a| *a > 0.0)
                } else {
                    (seen > 0).then_some(seen as f64 / items as f64)
                },
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    if show.is_some() {
        for tile in &mut tiles {
            how_far(conn, tile, &v.today)?;
        }
    }
    let after = from + tiles.len() as i64;
    Ok(Page { next: (!tiles.is_empty() && after < total).then(|| after.to_string()), tiles, total })
}

/// What a list with titles that are not here says about each: where it stands, when it comes, and
/// how much of a series is here.
fn how_far(conn: &Connection, tile: &mut Tile, today: &str) -> ApiResult<()> {
    let movie = tile.title_kind == "movie";
    // Episodes count without the specials. The state that says the most stands for the title, as in
    // the web app's library.
    let (episodes, files, aired, next, release, state): (
        i64,
        i64,
        i64,
        Option<String>,
        Option<String>,
        Option<String>,
    ) = conn
        .prepare_cached(
            "SELECT count(i.id), count(CASE WHEN i.state IN ('on_disk', 'watched') THEN 1 END),
                    count(CASE WHEN i.air_date <= ?2 THEN 1 END), min(CASE WHEN i.air_date > ?2 THEN i.air_date END),
                    substr(t.release_date, 1, 10),
                    (SELECT x.state FROM item x WHERE x.title_id = t.id AND x.state NOT IN ('on_disk', 'watched')
                      ORDER BY CASE x.state WHEN 'downloading' THEN 0 WHEN 'wanted' THEN 1 WHEN 'unavailable' THEN 2
                                            WHEN 'deleted' THEN 3 ELSE 4 END LIMIT 1)
               FROM title t LEFT JOIN item i ON i.title_id = t.id AND (i.kind = 'movie' OR i.season_number > 0)
              WHERE t.id = ?1",
        )?
        .query_row(ar_db::rusqlite::params![tile.title_id, today], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
        })?;
    if movie && files > 0 {
        return Ok(());
    }
    let coming = if movie { release.filter(|d| d.as_str() > today) } else { next };
    if files == 0 {
        let state = state.unwrap_or_else(|| "not_on_disk".into());
        // Nothing of it is out: that says more than that it is not here.
        let upcoming = state == "not_on_disk" && coming.is_some() && (movie || aired == 0);
        tile.state = Some(if upcoming { "upcoming".into() } else { state });
    }
    tile.air_date = coming;
    if !movie && tile.note.is_none() && episodes > 0 {
        tile.note = if files > 0 && files < episodes {
            Some(format!("{files} of {episodes} on disk"))
        } else if files == 0 {
            Some(if episodes == 1 { "1 episode".into() } else { format!("{episodes} episodes") })
        } else {
            None
        };
    }
    Ok(())
}

fn viewer_of(state: &AppState, user: &User, library: Option<i64>) -> ApiResult<Viewer> {
    let mut v = crate::stream_routes::viewer(state, user)?;
    if let Some(id) = library.filter(|id| *id > 0) {
        crate::access::ensure_library(&state.db, user, id)?;
        v.only = Some(id);
    }
    Ok(v)
}

async fn list(State(state): State<AppState>, user: User, Query(q): Query<ListQuery>) -> ApiResult<Json<Value>> {
    let v = viewer_of(&state, &user, q.library)?;
    let conn = state.db.read()?;
    let page = page(&conn, &v, &q)?;
    Ok(Json(json!({"tiles": page.tiles, "total": page.total, "nextCursor": page.next})))
}

#[derive(Deserialize)]
struct FilterQuery {
    library: Option<i64>,
}

/// What there is to filter by, from titles with a file.
async fn filters(State(state): State<AppState>, user: User, Query(q): Query<FilterQuery>) -> ApiResult<Json<Value>> {
    let v = viewer_of(&state, &user, q.library)?;
    let conn = state.db.read()?;
    let here = format!(
        "t.kind IN ('movie', 'series') AND {} AND EXISTS (SELECT 1 FROM item i JOIN media_file f ON f.item_id = i.id
           AND f.deleted_at IS NULL WHERE i.title_id = t.id)",
        visible(&conn, &v)?
    );
    let genres = conn
        .prepare(&format!(
            "SELECT g.name, count(*) FROM title t JOIN title_genre g ON g.title_id = t.id WHERE {here}
              GROUP BY g.name ORDER BY g.name COLLATE NOCASE"
        ))?
        .query_map([], |r| Ok(json!({"name": r.get::<_, String>(0)?, "count": r.get::<_, i64>(1)?})))?
        .collect::<Result<Vec<_>, _>>()?;
    let years: (Option<i64>, Option<i64>) =
        conn.query_row(&format!("SELECT min(t.year), max(t.year) FROM title t WHERE {here}"), [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    Ok(Json(json!({
        "genres": genres,
        "years": years.0.zip(years.1).map(|(a, b)| [a, b]),
        "sorts": ["name", "added", "year", "rating", "played"],
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> ar_db::Db {
        let db = ar_db::Db::open_temp().unwrap();
        db.write()
            .execute_batch(
                "INSERT INTO user (id, username, role, created_at) VALUES (10, 'viewer', 'user', 0);
                 INSERT INTO library (id, name, kind, folder, quality_profile_id, created_at)
                   SELECT 1, 'Films', 'movie', 'films', id, 0 FROM quality_profile LIMIT 1;
                 INSERT INTO library (id, name, kind, folder, quality_profile_id, created_at)
                   SELECT 2, 'Shows', 'series', 'shows', id, 0 FROM quality_profile LIMIT 1;
                 INSERT INTO title (id, kind, library_id, name, sort_name, year, added_at) VALUES
                   (1, 'movie', 1, 'The Apple', 'apple', 2001, 0), (2, 'movie', 1, 'Banana 100%', 'banana 100%', 1999, 0),
                   (3, 'movie', 1, 'Cherry', 'cherry', NULL, 0), (4, 'series', 2, 'Dates', 'dates', 2010, 0),
                   (5, 'movie', 1, 'Not here', 'not here', 2005, 0);
                 INSERT INTO item (id, title_id, kind, season_number, episode_number, air_date, state, state_changed_at) VALUES
                   (1, 1, 'movie', NULL, NULL, NULL, 'on_disk', 0), (2, 2, 'movie', NULL, NULL, NULL, 'on_disk', 0),
                   (3, 3, 'movie', NULL, NULL, NULL, 'on_disk', 0), (5, 5, 'movie', NULL, NULL, NULL, 'not_on_disk', 0),
                   (41, 4, 'episode', 1, 1, '2010-01-01', 'on_disk', 0), (42, 4, 'episode', 1, 2, '2010-01-02', 'on_disk', 0),
                   (43, 4, 'episode', 1, 3, '2990-01-01', 'not_on_disk', 0), (40, 4, 'episode', 0, 1, '2010-01-01', 'not_on_disk', 0);
                 INSERT INTO media_file (item_id, library_id, path, size_bytes, added_at) VALUES
                   (1, 1, 'a', 1, 30), (2, 1, 'b', 1, 10), (3, 1, 'c', 1, 20), (41, 2, 'd', 1, 5), (42, 2, 'e', 1, 40);
                 INSERT INTO title_details (title_id, rating, fetched_at) VALUES (1, 5.0, 1), (2, 8.0, 1);
                 INSERT INTO title_genre VALUES (1, 'Comedy'), (2, 'comedy'), (3, 'Drama');
                 INSERT INTO title_person VALUES (1, 77, 'Ana Example', 'cast', 0);
                 INSERT INTO watch_state (user_id, item_id, played_at) VALUES (10, 1, 100), (10, 41, 200);
                 INSERT INTO play_position (user_id, item_id, position, duration, updated_at) VALUES (10, 3, 250, 1000, 300);",
            )
            .unwrap();
        db
    }

    fn viewer(libraries: Option<Vec<i64>>) -> Viewer {
        Viewer {
            user_id: 10,
            libraries,
            watched_share: 0.9,
            now: 0,
            today: "2026-01-01".into(),
            hidden: vec![],
            only: None,
            order: vec![],
            age: "1".into(),
        }
    }

    fn ids(db: &ar_db::Db, v: &Viewer, q: ListQuery) -> Vec<i64> {
        let conn = db.read().unwrap();
        page(&conn, v, &q).unwrap_or_else(|_| panic!("a page")).tiles.iter().map(|t| t.title_id).collect()
    }

    fn some(s: &str) -> Option<String> {
        Some(s.into())
    }

    #[test]
    fn sorts_with_the_unknown_last() {
        let (db, v) = (fixture(), viewer(None));
        assert_eq!(ids(&db, &v, ListQuery::default()), [1, 2, 3, 4]);
        assert_eq!(ids(&db, &v, ListQuery { sort: some("added"), ..Default::default() }), [4, 1, 3, 2]);
        assert_eq!(ids(&db, &v, ListQuery { sort: some("year"), ..Default::default() }), [4, 1, 2, 3]);
        assert_eq!(
            ids(&db, &v, ListQuery { sort: some("year"), order: some("asc"), ..Default::default() }),
            [2, 1, 4, 3]
        );
        assert_eq!(ids(&db, &v, ListQuery { sort: some("rating"), ..Default::default() }), [2, 1, 3, 4]);
        assert_eq!(ids(&db, &v, ListQuery { sort: some("played"), ..Default::default() }), [3, 4, 1, 2]);
    }

    #[test]
    fn filters_and_searches() {
        let (db, v) = (fixture(), viewer(None));
        assert_eq!(ids(&db, &v, ListQuery { genre: some("Comedy"), ..Default::default() }), [1, 2]);
        assert_eq!(ids(&db, &v, ListQuery { person: some("77"), ..Default::default() }), [1]);
        assert_eq!(ids(&db, &v, ListQuery { person: some("exam"), ..Default::default() }), [1]);
        assert_eq!(ids(&db, &v, ListQuery { q: some("100%"), ..Default::default() }), [2]);
        assert_eq!(ids(&db, &v, ListQuery { q: some("_"), ..Default::default() }), Vec::<i64>::new());
        assert_eq!(ids(&db, &v, ListQuery { watched: some("yes"), ..Default::default() }), [1]);
        assert_eq!(ids(&db, &v, ListQuery { watched: some("started"), ..Default::default() }), [3, 4]);
        assert_eq!(ids(&db, &v, ListQuery { watched: some("no"), ..Default::default() }), [2]);
        assert_eq!(ids(&db, &v, ListQuery { show: some("all"), ..Default::default() }), [1, 2, 3, 4, 5]);
    }

    #[test]
    fn keeps_to_the_persons_libraries_and_pages() {
        let db = fixture();
        assert_eq!(ids(&db, &viewer(Some(vec![2])), ListQuery::default()), [4]);
        assert_eq!(ids(&db, &viewer(Some(vec![])), ListQuery::default()), Vec::<i64>::new());
        let (conn, v) = (db.read().unwrap(), viewer(None));
        let first = page(&conn, &v, &ListQuery { limit: Some(3), ..Default::default() }).ok().unwrap();
        assert_eq!((first.total, first.next.as_deref()), (4, Some("3")));
        let rest =
            page(&conn, &v, &ListQuery { limit: Some(3), cursor: first.next, ..Default::default() }).ok().unwrap();
        assert_eq!((rest.tiles[0].title_id, rest.next), (4, None));
        assert_eq!(rest.tiles[0].note.as_deref(), Some("1 of 2 watched"));
        assert_eq!(first.tiles[2].position, 250.0);
    }

    #[test]
    fn titles_that_are_not_here_say_where_they_stand() {
        let (db, v) = (fixture(), viewer(None));
        db.write()
            .execute_batch(
                "INSERT INTO title (id, kind, library_id, name, sort_name, release_date, added_at) VALUES
                   (6, 'movie', 1, 'Soon', 'soon', '2026-05-05', 90), (7, 'series', 2, 'Unaired', 'unaired', NULL, 80),
                   (8, 'series', 2, 'Empty', 'empty', NULL, 0), (9, 'movie', 1, 'Coming down', 'coming down', '1990-01-01', 0);
                 INSERT INTO item (id, title_id, kind, season_number, episode_number, air_date, state, state_changed_at) VALUES
                   (6, 6, 'movie', NULL, NULL, NULL, 'not_on_disk', 0), (71, 7, 'episode', 1, 1, '2026-02-01', 'not_on_disk', 0),
                   (72, 7, 'episode', 1, 2, '2026-02-08', 'not_on_disk', 0), (9, 9, 'movie', NULL, NULL, NULL, 'downloading', 0);",
            )
            .unwrap();
        let conn = db.read().unwrap();
        let q = |show: &str, sort: &str| ListQuery { show: some(show), sort: some(sort), ..Default::default() };
        let missing = page(&conn, &v, &q("missing", "name")).unwrap_or_else(|_| panic!("a page")).tiles;
        let told: Vec<_> = missing
            .iter()
            .map(|t| (t.title_id, t.state.as_deref().unwrap(), t.air_date.as_deref(), t.note.as_deref()))
            .collect();
        assert_eq!(
            told,
            [
                (9, "downloading", None, None),
                (8, "not_on_disk", None, None),
                (5, "not_on_disk", None, None),
                (6, "upcoming", Some("2026-05-05"), None),
                (7, "upcoming", Some("2026-02-01"), Some("2 episodes")),
            ]
        );
        // With the ones that are here: a file has no state, and what was added last comes first.
        let all = page(&conn, &v, &q("all", "added")).unwrap_or_else(|_| panic!("a page")).tiles;
        assert_eq!(all.len(), 9);
        assert_eq!(all[..3].iter().map(|t| t.title_id).collect::<Vec<_>>(), [6, 7, 4]);
        assert_eq!((all[2].state.as_deref(), all[2].air_date.as_deref()), (None, Some("2990-01-01")));
        assert!(page(&conn, &v, &q("some", "name")).is_err());
        // Without asking for them they stay out, and an empty series was not watched.
        assert_eq!(ids(&db, &v, ListQuery::default()), [1, 2, 3, 4]);
        assert_eq!(ids(&db, &v, ListQuery { watched: some("yes"), show: some("all"), ..Default::default() }), [1]);
    }
}
