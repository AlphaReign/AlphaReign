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
    Router::new()
        .route("/play/library", get(list))
        .route("/play/library/filters", get(filters))
        .route("/play/library/letters", get(letters))
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ListQuery {
    library: Option<i64>,
    /// `movie`, `series` or `anime`.
    kind: Option<String>,
    q: Option<String>,
    sort: Option<String>,
    order: Option<String>,
    /// One, or several with `|` between: all of them.
    genre: Option<String>,
    /// A TMDB person id, or a part of a name.
    person: Option<String>,
    /// `1999`, or a range: `1990-1999`, `2020-`, `-1950`.
    year: Option<String>,
    /// At least so much, from 0 to 10.
    rating: Option<String>,
    watched: Option<String>,
    /// `all`: titles without a file too. `missing`: only those.
    show: Option<String>,
    cursor: Option<String>,
    limit: Option<i64>,
}

/// Whether a view a person wants kept for a library is one the list takes: its choices, each as text.
pub fn check_view(view: &serde_json::Map<String, Value>) -> ApiResult<()> {
    let mut q = ListQuery::default();
    for (name, value) in view {
        let Some(text) = value.as_str().filter(|t| t.len() <= 300) else {
            return Err(ApiError::bad_request("What is chosen for a library is kept as text."));
        };
        let text = Some(text.to_string());
        match name.as_str() {
            "sort" => q.sort = text,
            "order" => q.order = text,
            "genre" => q.genre = text,
            "year" => q.year = text,
            "rating" => q.rating = text,
            "watched" => q.watched = text,
            _ => return Err(ApiError::bad_request("A library keeps sort, order, genre, year, rating and watched.")),
        }
    }
    Chosen::of(&q).map(|_| ())
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Sort {
    Name,
    Added,
    Year,
    Rating,
    Played,
}

/// What was asked for, looked at once.
#[derive(Debug, Clone, PartialEq)]
struct Chosen {
    sort: Sort,
    down: bool,
    genres: Vec<String>,
    years: (Option<i64>, Option<i64>),
    rating: Option<f64>,
    watched: Option<&'static str>,
}

pub(crate) fn given(s: &Option<String>) -> Option<&str> {
    s.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

/// `1999`, or a range: `1990-1999`, `2020-`, `-1950`.
pub(crate) fn years_of(text: Option<&str>) -> ApiResult<(Option<i64>, Option<i64>)> {
    let Some(text) = text else { return Ok((None, None)) };
    let year = |t: &str| match t.trim() {
        "" => Some(None),
        t => t.parse::<i64>().ok().filter(|y| (0..=9999).contains(y)).map(Some),
    };
    let range = match text.split_once('-') {
        Some((from, to)) => year(from).zip(year(to)).filter(|r| *r != (None, None)),
        None => year(text).map(|y| (y, y)),
    };
    range.ok_or_else(|| ApiError::bad_request("year is one, or a range as 1990-1999, 2020- or -1950."))
}

/// The titles of a kind. Anime is a series in a library for anime.
fn of_kind(kind: Option<&str>) -> ApiResult<&'static str> {
    Ok(match kind {
        None => "t.kind IN ('movie', 'series')",
        Some("movie") => "t.kind = 'movie'",
        Some("series") => {
            "t.kind = 'series' AND coalesce(t.library_id, 0) NOT IN (SELECT id FROM library WHERE kind = 'anime')"
        }
        Some("anime") => "t.kind = 'series' AND t.library_id IN (SELECT id FROM library WHERE kind = 'anime')",
        Some(_) => return Err(ApiError::bad_request("kind is movie, series or anime.")),
    })
}

/// Whether titles must have a file.
fn with_files(show: Option<&str>) -> ApiResult<&'static str> {
    match show {
        None => Ok(" AND t.newest_file IS NOT NULL"),
        Some("missing") => Ok(" AND t.newest_file IS NULL"),
        Some("all") => Ok(""),
        Some(_) => Err(ApiError::bad_request("show is all or missing.")),
    }
}

impl Chosen {
    fn of(q: &ListQuery) -> ApiResult<Self> {
        let (sort, down) = match given(&q.sort).unwrap_or("name") {
            "name" => (Sort::Name, false),
            "added" => (Sort::Added, true),
            "year" => (Sort::Year, true),
            "rating" => (Sort::Rating, true),
            "played" => (Sort::Played, true),
            _ => return Err(ApiError::bad_request("sort is name, added, year, rating or played.")),
        };
        let down = match given(&q.order) {
            None => down,
            Some("asc") => false,
            Some("desc") => true,
            Some(_) => return Err(ApiError::bad_request("order is asc or desc.")),
        };
        let genres: Vec<String> = given(&q.genre)
            .into_iter()
            .flat_map(|g| g.split('|'))
            .map(|g| g.trim().to_string())
            .filter(|g| !g.is_empty())
            .collect();
        if genres.len() > 10 {
            return Err(ApiError::bad_request("At most ten genres at once."));
        }
        let years = years_of(given(&q.year))?;
        let rating = match given(&q.rating) {
            None => None,
            Some(text) => Some(
                text.parse::<f64>()
                    .ok()
                    .filter(|r| (0.0..=10.0).contains(r))
                    .ok_or_else(|| ApiError::bad_request("rating is a number from 0 to 10."))?,
            ),
        };
        let watched = match given(&q.watched) {
            None => None,
            Some("yes") => Some("t.id IN (SELECT id FROM counted WHERE items > 0 AND seen >= items)"),
            Some("started") => Some("t.id IN (SELECT id FROM counted WHERE seen < items AND (seen > 0 OR begun = 1))"),
            Some("no") => Some("t.id NOT IN (SELECT id FROM counted WHERE seen > 0 OR begun = 1)"),
            Some(_) => return Err(ApiError::bad_request("watched is yes, no or started.")),
        };
        Ok(Self { sort, down, genres, years, rating, watched })
    }
}

/// The items of a title that count for how much of it was watched: of a series only episodes that were shown
/// or are here, and no specials. ?3 is today.
const COUNTS: &str = "(i.kind = 'movie' OR (i.kind = 'episode' AND i.season_number > 0
    AND (i.air_date <= ?3 OR EXISTS (SELECT 1 FROM media_file x WHERE x.item_id = i.id AND x.deleted_at IS NULL))))";

/// How much of each title the viewer (?1) watched, only for those they touched. ?2 is the share that counts as
/// watched.
fn counted() -> String {
    format!(
        "WITH touched AS (SELECT DISTINCT title_id AS id FROM item WHERE id IN
                (SELECT item_id FROM watch_state WHERE user_id = ?1 UNION SELECT item_id FROM play_position WHERE user_id = ?1)),
              counted AS (SELECT i.title_id AS id, count(*) AS items,
                sum(w.item_id IS NOT NULL OR coalesce(p.duration > 0 AND p.position >= p.duration * ?2, 0)) AS seen,
                max(coalesce(p.position >= 1, 0)) AS begun,
                max(max(coalesce(w.played_at, 0), coalesce(p.updated_at, 0))) AS played
               FROM touched JOIN item i ON i.title_id = touched.id
               LEFT JOIN watch_state w ON w.item_id = i.id AND w.user_id = ?1
               LEFT JOIN play_position p ON p.item_id = i.id AND p.user_id = ?1
              WHERE {COUNTS} GROUP BY i.title_id) "
    )
}

/// What a tile needs, worked out for the few titles of a page.
const FACTS: &str = "
  SELECT t.id, t.kind, t.name, t.year, t.poster_path, t.backdrop_path,
         min(CASE WHEN f.item_id IS NOT NULL THEN i.id END) AS file_item,
         count(DISTINCT i.id) AS items,
         count(DISTINCT CASE WHEN w.item_id IS NOT NULL OR (p.duration > 0 AND p.position >= p.duration * ?2)
                        THEN i.id END) AS seen,
         max(CASE WHEN i.kind = 'movie' THEN p.position END) AS position,
         max(CASE WHEN i.kind = 'movie' THEN p.duration END) AS duration
    FROM title t
    LEFT JOIN item i ON i.title_id = t.id AND {COUNTS}
    LEFT JOIN media_file f ON f.item_id = i.id AND f.deleted_at IS NULL
    LEFT JOIN watch_state w ON w.item_id = i.id AND w.user_id = ?1
    LEFT JOIN play_position p ON p.item_id = i.id AND p.user_id = ?1
   WHERE t.id IN ({IDS}) GROUP BY t.id";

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

/// The titles that were asked for, as the end of a statement from FROM on, and the values it needs.
struct Titles {
    with: String,
    from: String,
    binds: Vec<Bind>,
}

fn titles(conn: &Connection, v: &Viewer, q: &ListQuery, chosen: &Chosen) -> ApiResult<Titles> {
    let mut binds: Vec<Bind> = vec![v.user_id.into(), v.watched_share.into(), v.today.clone().into()];
    let mut bind = |value: Bind| {
        binds.push(value);
        format!("?{}", binds.len())
    };
    let mut from = "FROM title t".to_string();
    if chosen.sort == Sort::Rating || chosen.rating.is_some() {
        from.push_str(" LEFT JOIN title_details d ON d.title_id = t.id");
    }
    if chosen.sort == Sort::Played {
        from.push_str(" LEFT JOIN counted c ON c.id = t.id");
    }
    // The values all statements share are named even where none is needed.
    from.push_str(&format!(
        " WHERE {} AND {} AND ?1 IS NOT NULL AND ?2 IS NOT NULL AND ?3 IS NOT NULL{}",
        of_kind(given(&q.kind))?,
        visible(conn, v)?,
        with_files(given(&q.show))?
    ));
    if let Some(text) = given(&q.q) {
        let b = bind(like(text).into());
        from.push_str(&format!(
            " AND (t.name LIKE {b} ESCAPE '\\' OR t.original_name LIKE {b} ESCAPE '\\'
               OR t.id IN (SELECT a.title_id FROM title_alias a WHERE a.name LIKE {b} ESCAPE '\\'))"
        ));
    }
    for genre in &chosen.genres {
        let b = bind(genre.clone().into());
        from.push_str(&format!(" AND t.id IN (SELECT g.title_id FROM title_genre g WHERE g.name = {b})"));
    }
    if let Some(person) = given(&q.person) {
        let (b, how) = match person.parse::<i64>() {
            Ok(id) => (bind(id.into()), "h.person_id = "),
            Err(_) => (bind(like(person).into()), "h.name LIKE "),
        };
        let escape = if how.ends_with("LIKE ") { " ESCAPE '\\'" } else { "" };
        from.push_str(&format!(" AND t.id IN (SELECT h.title_id FROM title_person h WHERE {how}{b}{escape})"));
    }
    for (year, how) in [(chosen.years.0, ">="), (chosen.years.1, "<=")] {
        if let Some(year) = year {
            from.push_str(&format!(" AND t.year {how} {}", bind(year.into())));
        }
    }
    if let Some(rating) = chosen.rating {
        from.push_str(&format!(" AND d.rating >= {}", bind(rating.into())));
    }
    if let Some(watched) = chosen.watched {
        from.push_str(&format!(" AND {watched}"));
    }
    let with = if chosen.sort == Sort::Played || chosen.watched.is_some() { counted() } else { String::new() };
    Ok(Titles { with, from, binds })
}

pub fn page(conn: &Connection, v: &Viewer, q: &ListQuery) -> ApiResult<Page> {
    let chosen = Chosen::of(q)?;
    let Titles { with, from: titles, binds } = titles(conn, v, q, &chosen)?;
    let from: usize = match given(&q.cursor) {
        None => 0,
        Some(c) => c.parse().map_err(|_| ApiError::bad_request("That cursor is not one."))?,
    };
    let limit = q.limit.unwrap_or(60).clamp(1, 200) as usize;
    let column = match chosen.sort {
        Sort::Name => "t.sort_name COLLATE NOCASE",
        Sort::Added => "coalesce(t.newest_file, t.added_at)",
        Sort::Year => "t.year",
        Sort::Rating => "d.rating",
        Sort::Played => "nullif(c.played, 0)",
    };
    let direction = if chosen.down { "DESC" } else { "ASC" };
    // First count and fetch just this page's IDs so large libraries don't materialize every row on
    // every scroll. For Sort::Name, sort_name is NOT NULL so omit `{column} IS NULL` to use the index.
    let order_by = if chosen.sort == Sort::Name {
        format!("t.sort_name COLLATE NOCASE {direction}, t.id {direction}")
    } else {
        format!("{column} IS NULL, {column} {direction}, t.sort_name COLLATE NOCASE, t.id")
    };
    let total: usize = conn
        .prepare_cached(&format!("{with} SELECT count(*) {titles}"))?
        .query_row(params_from_iter(binds.iter()), |r| r.get::<_, i64>(0))?
        .max(0) as usize;
    let ids: Vec<i64> = if from < total {
        conn.prepare_cached(&format!("{with} SELECT t.id {titles} ORDER BY {order_by} LIMIT {limit} OFFSET {from}"))?
            .query_map(params_from_iter(binds.iter()), |r| r.get(0))?
            .collect::<Result<_, _>>()?
    } else {
        Vec::new()
    };
    // Then what the tiles of this page show.
    let list = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    let mut stmt = conn.prepare(&FACTS.replace("{COUNTS}", COUNTS).replace("{IDS}", &list))?;
    let share = v.watched_share;
    let mut tiles = stmt
        .query_map(ar_db::rusqlite::params![v.user_id, v.watched_share, v.today], |r| {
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
    tiles.sort_by_key(|tile| ids.iter().position(|id| *id == tile.title_id));
    if given(&q.show).is_some() {
        for tile in &mut tiles {
            how_far(conn, tile, &v.today)?;
        }
    }
    let after = from + tiles.len();
    Ok(Page { next: (!tiles.is_empty() && after < total).then(|| after.to_string()), tiles, total: total as i64 })
}

/// What a name counts as in the bar with the letters: `#` for digits and signs, `…` for other scripts. The
/// names to sort by are in small letters and without accents (`ar_catalog::sort_name`).
fn letter(sort_name: &str) -> char {
    match sort_name.chars().next() {
        Some(c) if c.is_ascii_alphabetic() => c.to_ascii_uppercase(),
        // As the list is sorted: a sign or a digit after the letters belongs to the end, not to a second '#'.
        Some(c) if c < 'a' => '#',
        None => '#',
        Some(_) => '…',
    }
}

/// Where each letter begins in the list by name, and how many titles it has.
pub fn letters_of(conn: &Connection, v: &Viewer, q: &ListQuery) -> ApiResult<Vec<(char, usize, usize)>> {
    let down = matches!(given(&q.order), Some("desc"));
    let chosen = Chosen { sort: Sort::Name, down, ..Chosen::of(q)? };
    let direction = if chosen.down { "DESC" } else { "ASC" };
    let Titles { with, from, binds } = titles(conn, v, q, &chosen)?;
    let mut stmt = conn.prepare_cached(&format!(
        "{with} SELECT t.sort_name {from} ORDER BY t.sort_name COLLATE NOCASE {direction}, t.id {direction}"
    ))?;
    let mut rows = stmt.query(params_from_iter(binds.iter()))?;
    let mut out: Vec<(char, usize, usize)> = Vec::new();
    let mut at = 0;
    while let Some(row) = rows.next()? {
        let letter = letter(row.get_ref(0)?.as_str().unwrap_or_default());
        match out.last_mut().filter(|l| l.0 == letter) {
            Some(last) => last.2 += 1,
            None => out.push((letter, at, 1)),
        }
        at += 1;
    }
    Ok(out)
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
    let db = state.db.clone();
    let page = tokio::task::spawn_blocking(move || {
        let conn = db.read()?;
        page(&conn, &v, &q)
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(Json(json!({"tiles": page.tiles, "total": page.total, "nextCursor": page.next})))
}

async fn letters(State(state): State<AppState>, user: User, Query(q): Query<ListQuery>) -> ApiResult<Json<Value>> {
    let v = viewer_of(&state, &user, q.library)?;
    let db = state.db.clone();
    let letters = tokio::task::spawn_blocking(move || {
        let conn = db.read()?;
        letters_of(&conn, &v, &q)
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;
    let letters: Vec<Value> = letters
        .into_iter()
        .map(|(letter, at, count)| json!({"letter": letter, "at": at.to_string(), "count": count}))
        .collect();
    Ok(Json(json!({"letters": letters})))
}

#[derive(Deserialize)]
struct FilterQuery {
    library: Option<i64>,
    kind: Option<String>,
    show: Option<String>,
}

/// What there is to filter by.
async fn filters(State(state): State<AppState>, user: User, Query(q): Query<FilterQuery>) -> ApiResult<Json<Value>> {
    let v = viewer_of(&state, &user, q.library)?;
    let db = state.db.clone();
    let out = tokio::task::spawn_blocking(move || {
        let conn = db.read()?;
        filters_of(&conn, &v, given(&q.kind), given(&q.show))
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(Json(out))
}

fn filters_of(conn: &Connection, v: &Viewer, kind: Option<&str>, show: Option<&str>) -> ApiResult<Value> {
    let seen = format!("{}{}", visible(conn, v)?, with_files(show)?);
    let mut kinds = Vec::new();
    for kind in ["movie", "series", "anime"] {
        let sql = format!("SELECT count(*) FROM title t WHERE {} AND {seen}", of_kind(Some(kind))?);
        let count: i64 = conn.query_row(&sql, [], |r| r.get(0))?;
        if count > 0 {
            kinds.push(json!({"kind": kind, "count": count}));
        }
    }
    let here = format!("{} AND {seen}", of_kind(kind)?);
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
    let decades = conn
        .prepare(&format!(
            "SELECT t.year / 10 * 10 AS decade, count(*) FROM title t WHERE {here} AND t.year IS NOT NULL
              GROUP BY decade ORDER BY decade DESC"
        ))?
        .query_map([], |r| Ok(json!({"from": r.get::<_, i64>(0)?, "count": r.get::<_, i64>(1)?})))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(json!({
        "kinds": kinds,
        "genres": genres,
        "decades": decades,
        "years": years.0.zip(years.1).map(|(a, b)| [a, b]),
        "sorts": ["name", "added", "year", "rating", "played"],
    }))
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
        let by = |change: fn(&mut ListQuery)| {
            let mut q = ListQuery::default();
            change(&mut q);
            ids(&db, &v, q)
        };
        assert_eq!(by(|q| q.year = some("2001")), [1]);
        assert_eq!(by(|q| q.year = some("1990-2001")), [1, 2]);
        assert_eq!(by(|q| q.year = some("2002-")), [4]);
        assert_eq!(by(|q| q.year = some("-2000")), [2]);
        assert_eq!(by(|q| q.rating = some("5")), [1, 2]);
        assert_eq!(by(|q| q.rating = some("7.5")), [2]);
        assert_eq!(by(|q| q.genre = some("Comedy|Drama")), Vec::<i64>::new());
        db.write().execute("INSERT INTO title_genre VALUES (1, 'Drama')", []).unwrap();
        assert_eq!(by(|q| q.genre = some("Comedy|Drama")), [1]);
        assert_eq!(by(|q| (q.genre, q.watched) = (some("Drama"), some("started"))), [3]);
        assert_eq!(by(|q| (q.sort, q.watched) = (some("played"), some("no"))), [2]);
    }

    #[test]
    fn a_kind_narrows_the_list_the_letters_and_the_filters() {
        let (db, v) = (fixture(), viewer(None));
        db.write()
            .execute_batch(
                "INSERT INTO library (id, name, kind, folder, quality_profile_id, created_at)
                   SELECT 3, 'Anime', 'anime', 'anime', id, 0 FROM quality_profile LIMIT 1;
                 INSERT INTO title (id, kind, library_id, name, sort_name, year, added_at) VALUES
                   (6, 'series', 3, 'Elder', 'elder', 2015, 0), (7, 'series', NULL, 'Figs', 'figs', 2016, 0);
                 INSERT INTO item (id, title_id, kind, season_number, episode_number, state, state_changed_at) VALUES
                   (6, 6, 'episode', 1, 1, 'on_disk', 0), (7, 7, 'episode', 1, 1, 'on_disk', 0);
                 INSERT INTO media_file (item_id, library_id, path, size_bytes, added_at) VALUES (6, 3, 'f', 1, 5), (7, 2, 'g', 1, 5);",
            )
            .unwrap();
        let of = |kind: &str, show: Option<&str>| {
            ids(&db, &v, ListQuery { kind: some(kind), show: show.map(String::from), ..Default::default() })
        };
        assert_eq!((of("movie", None), of("series", None), of("anime", None)), (vec![1, 2, 3], vec![4, 7], vec![6]));
        assert_eq!((of("movie", Some("missing")), of("anime", Some("missing"))), (vec![5], vec![]));
        let conn = db.read().unwrap();
        let letters = |q| letters_of(&conn, &v, &q).unwrap_or_else(|_| panic!("letters"));
        assert_eq!(letters(ListQuery { kind: some("anime"), ..Default::default() }), [('E', 0, 1)]);
        let filters = |kind, show| filters_of(&conn, &v, kind, show).unwrap_or_else(|_| panic!("filters"));
        let kinds =
            json!([{"kind": "movie", "count": 3}, {"kind": "series", "count": 2}, {"kind": "anime", "count": 1}]);
        let anime = filters(Some("anime"), None);
        assert_eq!((&anime["kinds"], &anime["years"], &anime["genres"]), (&kinds, &json!([2015, 2015]), &json!([])));
        assert_eq!(filters(Some("movie"), Some("missing"))["kinds"], json!([{"kind": "movie", "count": 1}]));
        assert!(page(&conn, &v, &ListQuery { kind: some("music"), ..Default::default() }).is_err());
    }

    #[test]
    fn what_a_library_keeps_is_what_the_list_takes() {
        let check = |view: Value| check_view(view.as_object().unwrap()).is_ok();
        assert!(check(json!({})));
        assert!(check(
            json!({"sort": "added", "order": "asc", "genre": "Comedy|Drama", "year": "2020-", "rating": "6.5", "watched": "no"})
        ));
        for wrong in [
            json!({"sort": "size"}),
            json!({"order": "up"}),
            json!({"year": "-"}),
            json!({"year": "1990-19x"}),
            json!({"rating": "11"}),
            json!({"rating": 7}),
            json!({"watched": "maybe"}),
            json!({"q": "x"}),
            json!({"genre": "a|b|c|d|e|f|g|h|i|j|k"}),
        ] {
            assert!(!check(wrong.clone()), "{wrong}");
        }
    }

    #[test]
    fn letters_lead_into_the_list_by_name() {
        let (db, v) = (fixture(), viewer(None));
        {
            let conn = db.write();
            for (id, name) in [
                (11, "Émile"),
                (12, "12 Rooms"),
                (13, "...and so"),
                (14, "Eaten"),
                (15, "Жук"),
                (16, "Über all"),
                (17, "「Made up」"),
                (18, "{Curly}"),
            ] {
                conn.execute(
                    "INSERT INTO title (id, kind, library_id, name, sort_name, added_at) VALUES (?1, 'movie', 1, ?2, ?3, 0)",
                    ar_db::rusqlite::params![id, name, ar_catalog::sort_name(name)],
                )
                .unwrap();
                conn.execute_batch(&format!(
                    "INSERT INTO item (id, title_id, kind, state, state_changed_at) VALUES ({id}, {id}, 'movie', 'on_disk', 0);
                     INSERT INTO media_file (item_id, library_id, path, size_bytes, added_at) VALUES ({id}, 1, '{id}', 1, 1);"
                ))
                .unwrap();
            }
        }
        let conn = db.read().unwrap();
        let of = |q: &ListQuery| letters_of(&conn, &v, q).unwrap_or_else(|_| panic!("letters"));
        let all = of(&ListQuery::default());
        let told: String = all.iter().map(|(l, at, count)| format!("{l}{at}:{count} ")).collect();
        assert_eq!(told, "#0:2 A2:1 B3:1 C4:1 D5:1 E6:2 U8:1 …9:3 ");
        let back: String = of(&ListQuery { order: some("desc"), ..Default::default() }).iter().map(|l| l.0).collect();
        assert_eq!(back, "…UEDCBA#");
        // Each leads to its own first title.
        for (l, at, _) in all {
            let q = ListQuery { cursor: Some(at.to_string()), limit: Some(1), ..Default::default() };
            let first = page(&conn, &v, &q).unwrap_or_else(|_| panic!("a page")).tiles.remove(0).title_name;
            assert_eq!(letter(&ar_catalog::sort_name(&first)), l, "{first}");
        }
        assert_eq!(
            of(&ListQuery { watched: some("started"), sort: some("year"), ..Default::default() }),
            [('C', 0, 1), ('D', 1, 1)]
        );
    }

    #[test]
    fn the_newest_file_of_a_title_is_kept_whatever_happens_to_its_files() {
        let db = fixture();
        let newest = |title: i64| -> Option<i64> {
            let sql = "SELECT newest_file FROM title WHERE id = ?1";
            db.read().unwrap().query_row(sql, [title], |r| r.get(0)).unwrap()
        };
        let run = |sql: &str| db.write().execute_batch(sql).unwrap();
        assert_eq!((newest(4), newest(5)), (Some(40), None));
        run("UPDATE media_file SET deleted_at = 1 WHERE item_id = 42");
        assert_eq!(newest(4), Some(5));
        run(
            "INSERT INTO media_file (item_id, library_id, path, size_bytes, added_at) VALUES (40, 2, 'special', 1, 90)",
        );
        assert_eq!(newest(4), Some(5), "a special does not count");
        run("UPDATE item SET season_number = 2 WHERE id = 40");
        assert_eq!(newest(4), Some(90));
        run("DELETE FROM media_file WHERE item_id = 40");
        assert_eq!(newest(4), Some(5));
        run("UPDATE media_file SET item_id = 43 WHERE item_id = 41; DELETE FROM item WHERE id = 43");
        assert_eq!(newest(4), None);
        run("UPDATE item SET title_id = 5 WHERE id = 1");
        assert_eq!((newest(1), newest(5)), (None, Some(30)));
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

    /// How long the list takes with 10,000 films and 50,000 episodes. Run by hand, with --release --ignored.
    #[test]
    #[ignore = "a measurement"]
    fn how_long_a_large_library_takes() {
        let db = ar_db::Db::open_temp().unwrap();
        db.write()
            .execute_batch(
                "PRAGMA foreign_keys = OFF;
                 INSERT INTO user (id, username, role, created_at) VALUES (10, 'viewer', 'user', 0);
                 INSERT INTO library (id, name, kind, folder, quality_profile_id, created_at)
                   SELECT 1, 'Films', 'movie', 'films', id, 0 FROM quality_profile LIMIT 1;
                 INSERT INTO library (id, name, kind, folder, quality_profile_id, created_at)
                   SELECT 2, 'Shows', 'series', 'shows', id, 0 FROM quality_profile LIMIT 1;
                 CREATE TEMP TABLE n AS WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < 50000) SELECT x FROM c;
                 INSERT INTO title (id, kind, library_id, name, sort_name, year, added_at)
                   SELECT x, 'movie', 1, 'Film ' || char(65 + (x * 7919) % 26) || x, lower(char(65 + (x * 7919) % 26)) || ' film ' || x,
                          1950 + (x * 31) % 76, x FROM n WHERE x <= 10000;
                 INSERT INTO title (id, kind, library_id, name, sort_name, year, added_at)
                   SELECT 20000 + x, 'series', 2, 'Show ' || x, char(97 + (x * 7919) % 26) || ' show ' || x, 1980 + x % 46, x FROM n WHERE x <= 1000;
                 INSERT INTO item (id, title_id, kind, state, state_changed_at) SELECT x, x, 'movie', 'on_disk', 0 FROM n WHERE x <= 10000;
                 INSERT INTO item (id, title_id, kind, season_number, episode_number, air_date, state, state_changed_at)
                   SELECT 100000 + x, 20001 + (x - 1) / 50, 'episode', 1 + ((x - 1) % 50) / 10, 1 + (x - 1) % 10, '2010-01-01', 'on_disk', 0 FROM n;
                 INSERT INTO media_file (item_id, library_id, path, size_bytes, added_at)
                   SELECT id, CASE kind WHEN 'movie' THEN 1 ELSE 2 END, 'f' || id, 1, 1000 + (id * 7919) % 100000 FROM item;
                 INSERT INTO title_details (title_id, rating, fetched_at) SELECT id, (id * 37 % 100) / 10.0, 1 FROM title;
                 INSERT INTO title_genre SELECT t.id, g.name FROM title t JOIN (SELECT 0 AS n, 'Comedy' AS name UNION ALL SELECT 1, 'Drama'
                   UNION ALL SELECT 2, 'Crime' UNION ALL SELECT 3, 'Family' UNION ALL SELECT 4, 'Horror' UNION ALL SELECT 5, 'Music') g
                   ON (t.id + g.n) % 3 = 0;
                 INSERT INTO title_person SELECT t.id, (t.id * 13 + x * 101) % 20000, 'Person ' || ((t.id * 13 + x * 101) % 20000), 'cast', x
                   FROM title t JOIN n ON x <= 15;
                 INSERT INTO watch_state (user_id, item_id, played_at) SELECT 10, id, id FROM item WHERE kind = 'movie' AND id % 5 = 0;
                 INSERT INTO watch_state (user_id, item_id, played_at) SELECT 10, id, id FROM item WHERE kind = 'episode' AND title_id % 5 = 0;
                 INSERT INTO play_position (user_id, item_id, position, duration, updated_at) SELECT 10, id, 500, 3000, id FROM item WHERE id % 97 = 0;
                 ANALYZE;",
            )
            .unwrap();
        let (v, conn) = (viewer(None), db.read().unwrap());
        type Way = (&'static str, fn(&mut ListQuery));
        let ways: &[Way] = &[
            ("by name", |_| {}),
            ("page 50", |q| q.cursor = some("3000")),
            ("by date added", |q| q.sort = some("added")),
            ("by rating", |q| q.sort = some("rating")),
            ("last played", |q| q.sort = some("played")),
            ("genre", |q| q.genre = some("Comedy")),
            ("person", |q| q.person = some("77")),
            ("a word", |q| q.q = some("film a77")),
            ("not watched", |q| q.watched = some("no")),
            ("begun", |q| q.watched = some("started")),
        ];
        let median = |run: &dyn Fn()| {
            let mut times: Vec<f64> = (0..9)
                .map(|_| {
                    let at = std::time::Instant::now();
                    run();
                    at.elapsed().as_secs_f64() * 1000.0
                })
                .collect();
            times.sort_by(f64::total_cmp);
            times[4]
        };
        for (name, change) in ways {
            let mut q = ListQuery::default();
            change(&mut q);
            let took = median(&|| {
                page(&conn, &v, &q).unwrap_or_else(|_| panic!("a page"));
            });
            println!("{name}: {took:.1} ms");
        }
        // A plain loop, to compare machines with.
        let loops = median(&|| {
            let mut n = 1u64;
            (0..20_000_000u64)
                .for_each(|k| n = std::hint::black_box(n.wrapping_mul(6364136223846793005).wrapping_add(k)));
        });
        println!("a plain loop: {loops:.1} ms");
        println!(
            "letters: {:.1} ms",
            median(&|| {
                letters_of(&conn, &v, &ListQuery::default()).unwrap_or_else(|_| panic!("letters"));
            })
        );
        println!(
            "filters: {:.1} ms",
            median(&|| {
                filters_of(&conn, &v, None, None).unwrap_or_else(|_| panic!("filters"));
            })
        );
    }
}
