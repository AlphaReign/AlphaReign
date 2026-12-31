//! The watch-first home: the rows a person sees, each worked out for them alone and only from the
//! libraries they may see. Also what a series' Play button starts. See docs/streaming/home.md for
//! the rows, their order and why some were left out.

use ar_db::rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

/// One tile in a row: an item to play (or one that is coming), or a title to open.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Tile {
    pub title_id: i64,
    pub title_name: String,
    pub title_kind: String,
    pub year: Option<i64>,
    pub poster_path: Option<String>,
    pub backdrop_path: Option<String>,
    /// Set when the tile plays one item (a film, an episode).
    pub item_id: Option<i64>,
    pub item_name: Option<String>,
    pub season_number: Option<i64>,
    pub episode_number: Option<i64>,
    /// Where to start, seconds (0 = from the start), and the length when known.
    pub position: f64,
    pub duration: Option<f64>,
    /// Whether the item has a file to play now.
    pub playable: bool,
    /// For an item without a file: wanted, downloading, not_on_disk, unavailable or upcoming.
    pub state: Option<String>,
    pub air_date: Option<String>,
    /// A short line under the name: "Season 2 · 10 episodes", "12 of 24 watched".
    pub note: Option<String>,
    /// How far along, 0 to 1, for a bar on the tile.
    pub progress: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub id: String,
    pub heading: String,
    pub tiles: Vec<Tile>,
}

/// Who the rows are for.
pub struct Viewer {
    pub user_id: i64,
    /// None: every library.
    pub libraries: Option<Vec<i64>>,
    /// The share of an item that counts as watched (0.9).
    pub watched_share: f64,
    /// Unix seconds now, and today as YYYY-MM-DD (UTC).
    pub now: i64,
    pub today: String,
    /// Libraries the person leaves out of "All libraries": with no library chosen, nothing of them
    /// shows on the home, not even what the person is watching.
    pub hidden: Vec<i64>,
    /// The library chosen in the home's selector: every row keeps to it (a left-out one too).
    pub only: Option<i64>,
    /// The person's order of the libraries (ids); empty: the server's order.
    pub order: Vec<i64>,
    /// What a title (`t`) must meet for the person's age, see `access::age_sql`.
    pub age: String,
}

impl Viewer {
    /// Whether things of this library belong on the home as it is shown now.
    pub fn shows(&self, library: Option<i64>) -> bool {
        let may = match (&self.libraries, library) {
            (Some(allowed), Some(l)) => allowed.contains(&l),
            (Some(_), None) => false,
            _ => true,
        };
        may && match self.only {
            Some(only) => library == Some(only),
            None => library.is_none_or(|l| !self.hidden.contains(&l)),
        }
    }
}

const DAY: i64 = 86_400;

/// SQL true when the viewer (?1) has watched item `i`: marked played, or played past the share (?2).
const WATCHED: &str = "(EXISTS (SELECT 1 FROM watch_state w WHERE w.user_id = ?1 AND w.item_id = i.id)
     OR EXISTS (SELECT 1 FROM play_position p WHERE p.user_id = ?1 AND p.item_id = i.id
                AND p.duration > 0 AND p.position >= p.duration * ?2))";
const HAS_FILE: &str = "EXISTS (SELECT 1 FROM media_file f WHERE f.item_id = i.id AND f.deleted_at IS NULL)";

type Sql<T> = Result<T, ar_db::rusqlite::Error>;

struct TitleFacts {
    name: String,
    kind: String,
    year: Option<i64>,
    poster: Option<String>,
    backdrop: Option<String>,
    library: Option<i64>,
}

/// None when there is no such title, or it is not for the viewer's age.
fn title_facts(conn: &Connection, v: &Viewer, title_id: i64) -> Sql<Option<TitleFacts>> {
    let sql = format!(
        "SELECT name, kind, year, poster_path, backdrop_path, library_id FROM title t WHERE id = ?1 AND {}",
        v.age
    );
    conn.query_row(&sql, [title_id], |r| {
        Ok(TitleFacts {
            name: r.get(0)?,
            kind: r.get(1)?,
            year: r.get(2)?,
            poster: r.get(3)?,
            backdrop: r.get(4)?,
            library: r.get(5)?,
        })
    })
    .optional()
}

fn title_tile(title_id: i64, t: &TitleFacts) -> Tile {
    Tile {
        title_id,
        title_name: t.name.clone(),
        title_kind: t.kind.clone(),
        year: t.year,
        poster_path: t.poster.clone(),
        backdrop_path: t.backdrop.clone(),
        item_id: None,
        item_name: None,
        season_number: None,
        episode_number: None,
        position: 0.0,
        duration: None,
        playable: false,
        state: None,
        air_date: None,
        note: None,
        progress: None,
    }
}

/// One episode of a series as the viewer stands with it.
#[derive(Debug, Clone)]
struct Episode {
    id: i64,
    season: i64,
    episode: i64,
    name: Option<String>,
    air_date: Option<String>,
    state: String,
    has_file: bool,
    watched: bool,
    /// Seconds into it and its length, when started and not finished.
    position: Option<(f64, Option<f64>)>,
    /// When the viewer last did something with it (watched, or moved in it).
    touched: Option<i64>,
}

fn episodes(conn: &Connection, v: &Viewer, title_id: i64) -> Sql<Vec<Episode>> {
    let sql = format!(
        "SELECT i.id, i.season_number, i.episode_number, i.name, i.air_date, i.state, {HAS_FILE}, {WATCHED},
                p.position, p.duration,
                max(coalesce((SELECT played_at FROM watch_state w WHERE w.user_id = ?1 AND w.item_id = i.id), 0),
                    coalesce(p.updated_at, 0))
           FROM item i LEFT JOIN play_position p ON p.user_id = ?1 AND p.item_id = i.id
          WHERE i.title_id = ?3 AND i.kind = 'episode' AND i.season_number > 0
          ORDER BY i.season_number, i.episode_number"
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let rows = stmt.query_map(params![v.user_id, v.watched_share, title_id], |r| {
        let watched: bool = r.get(7)?;
        let position: Option<f64> = r.get(8)?;
        let duration: Option<f64> = r.get(9)?;
        let touched: i64 = r.get(10)?;
        Ok(Episode {
            id: r.get(0)?,
            season: r.get(1)?,
            episode: r.get(2)?,
            name: r.get(3)?,
            air_date: r.get(4)?,
            state: r.get(5)?,
            has_file: r.get(6)?,
            watched,
            position: position.filter(|p| !watched && *p >= 1.0).map(|p| (p, duration)),
            touched: (touched > 0).then_some(touched),
        })
    })?;
    rows.collect()
}

/// What a series' Play button does for this viewer.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum Action {
    /// Go on in an episode they stopped in.
    Continue,
    /// The episode after the furthest one they watched.
    Next,
    /// Not started: the first episode.
    Start,
    /// Every aired episode watched: the first again.
    Again,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SeriesPlay {
    pub action: Action,
    pub tile: Tile,
}

fn aired(e: &Episode, today: &str) -> bool {
    e.air_date.as_deref().is_none_or(|d| d <= today) || e.has_file
}

fn episode_tile(title_id: i64, t: &TitleFacts, e: &Episode, today: &str) -> Tile {
    let (position, duration) = e.position.unwrap_or((0.0, None));
    let state = if e.has_file {
        None
    } else if !aired(e, today) {
        Some("upcoming".to_string())
    } else {
        Some(match e.state.as_str() {
            "wanted" | "downloading" | "unavailable" => e.state.clone(),
            _ => "not_on_disk".to_string(),
        })
    };
    Tile {
        item_id: Some(e.id),
        item_name: e.name.clone(),
        season_number: Some(e.season),
        episode_number: Some(e.episode),
        position,
        duration,
        playable: e.has_file,
        state,
        air_date: e.air_date.clone(),
        progress: duration.filter(|d| *d > 0.0).map(|d| (position / d).min(1.0)),
        ..title_tile(title_id, t)
    }
}

/// What to play next in a series, for its Play button and for Next up. `season` keeps to one season.
pub fn series_play(conn: &Connection, v: &Viewer, title_id: i64, season: Option<i64>) -> Sql<Option<SeriesPlay>> {
    let Some(t) = title_facts(conn, v, title_id)? else { return Ok(None) };
    let mut all = episodes(conn, v, title_id)?;
    if let Some(s) = season {
        all.retain(|e| e.season == s);
    }
    let Some(play) = pick(&all, &v.today) else { return Ok(None) };
    Ok(Some(SeriesPlay { action: play.0, tile: episode_tile(title_id, &t, play.1, &v.today) }))
}

fn pick<'a>(all: &'a [Episode], today: &str) -> Option<(Action, &'a Episode)> {
    // Stopped part way in the episode they touched last: go on there.
    let last = all.iter().filter(|e| e.touched.is_some()).max_by_key(|e| e.touched);
    if let Some(e) = last
        && e.position.is_some()
        && e.has_file
    {
        return Some((Action::Continue, e));
    }
    let furthest = all.iter().rposition(|e| e.watched);
    match furthest {
        None => all.iter().find(|e| aired(e, today) || e.has_file).or(all.first()).map(|e| (Action::Start, e)),
        Some(i) => match all[i + 1..].iter().find(|e| !e.watched) {
            Some(e) => Some((Action::Next, e)),
            // The last one is watched; an earlier one may not be, but they went past it.
            None => all.first().map(|e| (Action::Again, e)),
        },
    }
}

/// Series the viewer has watched or started an episode of, the most recent first.
fn series_touched(conn: &Connection, v: &Viewer) -> Sql<Vec<(i64, i64)>> {
    let mut stmt = conn.prepare_cached(
        "SELECT i.title_id, max(a.at) FROM (
             SELECT item_id, played_at AS at FROM watch_state WHERE user_id = ?1
             UNION ALL
             SELECT item_id, updated_at AS at FROM play_position WHERE user_id = ?1 AND position >= 1
         ) a JOIN item i ON i.id = a.item_id
         WHERE i.kind = 'episode' AND i.season_number > 0
         GROUP BY i.title_id ORDER BY max(a.at) DESC LIMIT 200",
    )?;
    let rows = stmt.query_map([v.user_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    rows.collect()
}

/// Films and episodes the viewer stopped in, the most recent first.
pub fn continue_watching(conn: &Connection, v: &Viewer) -> Sql<Vec<Tile>> {
    let sql = format!(
        "SELECT i.id, i.title_id, i.kind, p.position, p.duration FROM play_position p JOIN item i ON i.id = p.item_id
          WHERE p.user_id = ?1 AND p.position >= 1 AND (p.duration IS NULL OR p.duration <= 0 OR p.position < p.duration * ?2)
            AND NOT EXISTS (SELECT 1 FROM watch_state w WHERE w.user_id = ?1 AND w.item_id = i.id AND w.played_at >= p.updated_at)
            AND {HAS_FILE}
          ORDER BY p.updated_at DESC LIMIT 40"
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let found: Vec<(i64, i64, String, f64, Option<f64>)> = stmt
        .query_map(params![v.user_id, v.watched_share], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect::<Sql<_>>()?;
    let mut tiles = Vec::new();
    for (item_id, title_id, kind, position, duration) in found {
        let Some(t) = title_facts(conn, v, title_id)? else { continue };
        if !v.shows(t.library) {
            continue;
        }
        let mut tile = title_tile(title_id, &t);
        if kind == "episode" {
            let (name, season, episode): (Option<String>, Option<i64>, Option<i64>) =
                conn.query_row("SELECT name, season_number, episode_number FROM item WHERE id = ?1", [item_id], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })?;
            (tile.item_name, tile.season_number, tile.episode_number) = (name, season, episode);
        }
        tile.item_id = Some(item_id);
        tile.position = position;
        tile.duration = duration;
        tile.playable = true;
        tile.progress = duration.filter(|d| *d > 0.0).map(|d| (position / d).min(1.0));
        tiles.push(tile);
        if tiles.len() >= 20 {
            break;
        }
    }
    Ok(tiles)
}

/// Next up and Shows you started, worked out together (both walk the series the viewer touched).
pub fn series_rows(conn: &Connection, v: &Viewer) -> Sql<(Vec<Tile>, Vec<Tile>)> {
    let (mut ready, mut coming, mut started) = (Vec::new(), Vec::new(), Vec::new());
    for (title_id, _) in series_touched(conn, v)? {
        let Some(t) = title_facts(conn, v, title_id)? else { continue };
        if !v.shows(t.library) {
            continue;
        }
        let all = episodes(conn, v, title_id)?;
        let aired: Vec<&Episode> = all.iter().filter(|e| aired(e, &v.today)).collect();
        let seen = aired.iter().filter(|e| e.watched).count();
        if seen < aired.len() && started.len() < 30 {
            let mut tile = title_tile(title_id, &t);
            tile.note = Some(format!("{seen} of {} watched", aired.len()));
            tile.progress = Some(seen as f64 / aired.len().max(1) as f64);
            started.push(tile);
        }
        // Next up: the episode after the furthest watched. One they stopped in is in Continue watching.
        if let Some((Action::Next, e)) = pick(&all, &v.today) {
            let tile = episode_tile(title_id, &t, e, &v.today);
            if tile.playable {
                ready.push(tile);
            } else {
                coming.push(tile);
            }
        }
    }
    // What can be played now comes first; what is still to come after, each by the viewer's last watch.
    ready.extend(coming);
    ready.truncate(30);
    Ok((ready, started))
}

/// A title with new files: id, newest file, items, first and last season, first item, watched films.
type Added = (i64, i64, i64, Option<i64>, Option<i64>, i64, i64);

/// Titles with files added in the last 30 days, newest first; a series is one tile however many
/// episodes came (a season pack is one tile). Films the viewer has watched are left out.
pub fn recently_added(conn: &Connection, v: &Viewer) -> Sql<Vec<Tile>> {
    let sql = format!(
        "SELECT t.id, max(f.added_at), count(DISTINCT i.id), min(i.season_number), max(i.season_number),
                min(i.id), sum(CASE WHEN t.kind = 'movie' AND {WATCHED} THEN 1 ELSE 0 END)
           FROM media_file f JOIN item i ON i.id = f.item_id JOIN title t ON t.id = i.title_id
          WHERE f.deleted_at IS NULL AND f.added_at > ?3 AND t.kind IN ('movie', 'series') AND {age}
          GROUP BY t.id ORDER BY max(f.added_at) DESC LIMIT 80",
        age = v.age
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let found: Vec<Added> = stmt
        .query_map(params![v.user_id, v.watched_share, v.now - 30 * DAY], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?))
        })?
        .collect::<Sql<_>>()?;
    let mut tiles = Vec::new();
    for (title_id, _, count, first_season, last_season, first_item, watched_films) in found {
        let Some(t) = title_facts(conn, v, title_id)? else { continue };
        if !v.shows(t.library) || (t.kind == "movie" && watched_films > 0) {
            continue;
        }
        let mut tile = title_tile(title_id, &t);
        if t.kind == "movie" {
            tile.item_id = Some(first_item);
            tile.playable = true;
        } else {
            tile.note = Some(match (count, first_season, last_season) {
                (1, _, _) => {
                    let (s, e): (Option<i64>, Option<i64>) = conn.query_row(
                        "SELECT season_number, episode_number FROM item WHERE id = ?1",
                        [first_item],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )?;
                    format!("S{} E{}", s.unwrap_or(0), e.unwrap_or(0))
                }
                (n, Some(a), Some(b)) if a == b => format!("Season {a} · {n} episodes"),
                (n, _, _) => format!("{n} new episodes"),
            });
        }
        tiles.push(tile);
        if tiles.len() >= 30 {
            break;
        }
    }
    Ok(tiles)
}

/// Episodes aired in the last three weeks of series the viewer has started, not yet watched, the
/// newest first.
pub fn new_episodes(conn: &Connection, v: &Viewer) -> Sql<Vec<Tile>> {
    let since = date_days_ago(v.now, 21);
    let mut tiles = Vec::new();
    for (title_id, _) in series_touched(conn, v)? {
        let Some(t) = title_facts(conn, v, title_id)? else { continue };
        if !v.shows(t.library) {
            continue;
        }
        for e in episodes(conn, v, title_id)? {
            if !e.watched && e.air_date.as_deref().is_some_and(|d| d >= since.as_str() && d <= v.today.as_str()) {
                tiles.push(episode_tile(title_id, &t, &e, &v.today));
            }
        }
    }
    tiles.sort_by(|a, b| {
        b.air_date
            .cmp(&a.air_date)
            .then(b.season_number.cmp(&a.season_number))
            .then(b.episode_number.cmp(&a.episode_number))
    });
    tiles.truncate(20);
    Ok(tiles)
}

/// Films with a file the viewer has not watched or started, and series with files they never
/// started. Shuffled once a day (the same order all day, a new one tomorrow).
pub fn unwatched(conn: &Connection, v: &Viewer) -> Sql<Vec<Tile>> {
    let seed = v.user_id * 7919 + v.now / DAY;
    let sql = format!(
        "SELECT t.id, min(i.id) FROM title t JOIN item i ON i.title_id = t.id
          WHERE t.kind IN ('movie', 'series') AND {HAS_FILE} AND {age}
          GROUP BY t.id
         HAVING sum(CASE WHEN {WATCHED} OR EXISTS (SELECT 1 FROM play_position p
                     WHERE p.user_id = ?1 AND p.item_id = i.id AND p.position >= 1) THEN 1 ELSE 0 END) = 0
          ORDER BY (t.id * 2654435761 + ?3) % 1000003 LIMIT 200",
        age = v.age
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let found: Vec<(i64, i64)> = stmt
        .query_map(params![v.user_id, v.watched_share, seed], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Sql<_>>()?;
    let mut tiles = Vec::new();
    for (title_id, item_id) in found {
        let Some(t) = title_facts(conn, v, title_id)? else { continue };
        if !v.shows(t.library) {
            continue;
        }
        let mut tile = title_tile(title_id, &t);
        if t.kind == "movie" {
            tile.item_id = Some(item_id);
            tile.playable = true;
        }
        tiles.push(tile);
        if tiles.len() >= 30 {
            break;
        }
    }
    Ok(tiles)
}

/// Films the viewer watched more than 30 days ago whose file is still here, the longest ago first.
/// (Series are left out: a finished series often has its files removed after watching.)
pub fn watch_again(conn: &Connection, v: &Viewer) -> Sql<Vec<Tile>> {
    let sql = format!(
        "SELECT t.id, i.id, w.played_at FROM watch_state w JOIN item i ON i.id = w.item_id JOIN title t ON t.id = i.title_id
          WHERE w.user_id = ?1 AND i.kind = 'movie' AND w.played_at < ?2 AND {HAS_FILE}
          ORDER BY w.played_at ASC LIMIT 100"
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let found: Vec<(i64, i64)> =
        stmt.query_map(params![v.user_id, v.now - 30 * DAY], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Sql<_>>()?;
    let mut tiles = Vec::new();
    for (title_id, item_id) in found {
        let Some(t) = title_facts(conn, v, title_id)? else { continue };
        if !v.shows(t.library) {
            continue;
        }
        let mut tile = title_tile(title_id, &t);
        tile.item_id = Some(item_id);
        tile.playable = true;
        tiles.push(tile);
        if tiles.len() >= 20 {
            break;
        }
    }
    Ok(tiles)
}

/// The titles of one library with a file, the newest file first.
pub fn library_row(conn: &Connection, v: &Viewer, library_id: i64) -> Sql<Vec<Tile>> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT t.id, min(i.id), t.kind FROM title t JOIN item i ON i.title_id = t.id
           JOIN media_file f ON f.item_id = i.id AND f.deleted_at IS NULL
          WHERE t.library_id = ?1 AND t.kind IN ('movie', 'series') AND {}
          GROUP BY t.id ORDER BY max(f.added_at) DESC LIMIT 40",
        v.age
    ))?;
    let found: Vec<(i64, i64, String)> =
        stmt.query_map([library_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Sql<_>>()?;
    let mut tiles = Vec::new();
    for (title_id, item_id, kind) in found {
        let Some(t) = title_facts(conn, v, title_id)? else { continue };
        let mut tile = title_tile(title_id, &t);
        if kind == "movie" {
            tile.item_id = Some(item_id);
            tile.playable = true;
        }
        tiles.push(tile);
    }
    Ok(tiles)
}

/// What the viewer asked for that is not here yet: downloading first, then the newest request.
pub fn on_the_way(conn: &Connection, v: &Viewer) -> Sql<Vec<Tile>> {
    let mut stmt = conn.prepare_cached(
        "SELECT r.title_id,
                sum(CASE WHEN i.state = 'downloading' THEN 1 ELSE 0 END),
                sum(CASE WHEN i.state = 'wanted' THEN 1 ELSE 0 END),
                min(CASE WHEN i.state = 'not_on_disk' AND i.air_date > ?2 THEN i.air_date END)
           FROM request r JOIN request_item ri ON ri.request_id = r.id JOIN item i ON i.id = ri.item_id
          WHERE r.user_id = ?1 AND r.state = 'active'
          GROUP BY r.title_id
         HAVING sum(CASE WHEN i.state IN ('downloading', 'wanted') THEN 1 ELSE 0 END) > 0
          ORDER BY sum(CASE WHEN i.state = 'downloading' THEN 1 ELSE 0 END) > 0 DESC, max(r.created_at) DESC
          LIMIT 40",
    )?;
    let found: Vec<(i64, i64, i64, Option<String>)> = stmt
        .query_map(params![v.user_id, v.today], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<Sql<_>>()?;
    let mut tiles = Vec::new();
    for (title_id, downloading, wanted, _) in found {
        let Some(t) = title_facts(conn, v, title_id)? else { continue };
        if !v.shows(t.library) {
            continue;
        }
        let mut tile = title_tile(title_id, &t);
        let series = t.kind == "series";
        tile.state = Some(if downloading > 0 { "downloading" } else { "wanted" }.to_string());
        tile.note = Some(match (series, downloading, wanted) {
            (false, d, _) if d > 0 => "Downloading".to_string(),
            (false, _, _) => "Being looked for".to_string(),
            (true, 0, w) => format!("{w} {} being looked for", if w == 1 { "episode" } else { "episodes" }),
            (true, d, _) => format!("{d} {} downloading", if d == 1 { "episode" } else { "episodes" }),
        });
        tiles.push(tile);
        if tiles.len() >= 20 {
            break;
        }
    }
    Ok(tiles)
}

/// YYYY-MM-DD of `days` before the Unix time `now` (UTC).
pub fn date_days_ago(now: i64, days: i64) -> String {
    civil((now - days * DAY).div_euclid(DAY))
}

/// Today as YYYY-MM-DD (UTC).
pub fn today(now: i64) -> String {
    civil(now.div_euclid(DAY))
}

/// Days since 1970-01-01 to a date (Howard Hinnant's civil_from_days).
fn civil(days: i64) -> String {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Every row of the home for the viewer, in the order shown. Rows with nothing in them are left out.
pub fn rows(conn: &Connection, v: &Viewer) -> Sql<Vec<Row>> {
    let (next_up, started) = series_rows(conn, v)?;
    let mut rows: Vec<(String, String, Vec<Tile>)> = vec![
        ("continue".into(), "Continue watching".into(), continue_watching(conn, v)?),
        ("next-up".into(), "Next up".into(), next_up),
        ("new-episodes".into(), "New episodes".into(), new_episodes(conn, v)?),
        ("recently-added".into(), "Recently added".into(), recently_added(conn, v)?),
        ("started".into(), "Shows you started".into(), started),
        ("unwatched".into(), "Not watched yet".into(), unwatched(conn, v)?),
        ("watch-again".into(), "Watch again".into(), watch_again(conn, v)?),
    ];
    let libraries: Vec<(i64, String)> = conn
        .prepare_cached(
            "SELECT id, name FROM library WHERE kind != 'music'
              ORDER BY position IS NULL, position,
                       CASE kind WHEN 'movie' THEN 0 WHEN 'series' THEN 1 WHEN 'anime' THEN 2 ELSE 3 END,
                       name COLLATE NOCASE",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Sql<_>>()?;
    // The person's own order of the libraries, when they set one.
    let mut libraries = libraries;
    libraries.sort_by_key(|(id, _): &(i64, String)| v.order.iter().position(|o| o == id).unwrap_or(usize::MAX));
    for (id, name) in libraries {
        if v.shows(Some(id)) {
            rows.push((format!("library-{id}"), name, library_row(conn, v, id)?));
        }
    }
    rows.push(("on-the-way".into(), "On the way".into(), on_the_way(conn, v)?));
    Ok(rows.into_iter().filter(|r| !r.2.is_empty()).map(|(id, heading, tiles)| Row { id, heading, tiles }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_781_222_400; // 2026-06-12

    struct Fixture {
        db: ar_db::Db,
    }

    impl Fixture {
        fn new() -> Self {
            let db = ar_db::Db::open_temp().unwrap();
            {
                let c = db.write();
                c.execute_batch(
                    "INSERT INTO user (id, username, role, created_at) VALUES (10, 'viewer', 'user', 0);
                     INSERT INTO library (id, name, kind, folder, quality_profile_id, created_at)
                       SELECT 1, 'Films', 'movie', 'films', id, 0 FROM quality_profile LIMIT 1;
                     INSERT INTO library (id, name, kind, folder, quality_profile_id, created_at)
                       SELECT 2, 'Shows', 'series', 'shows', id, 0 FROM quality_profile LIMIT 1;",
                )
                .unwrap();
            }
            Fixture { db }
        }

        fn title(&self, id: i64, kind: &str, library: i64) {
            self.db
                .write()
                .execute(
                    "INSERT INTO title (id, kind, library_id, name, sort_name, added_at) VALUES (?1, ?2, ?3, ?4, ?4, 0)",
                    params![id, kind, library, format!("Title {id}")],
                )
                .unwrap();
        }

        /// An item; `file_age_days` adds a file added that many days ago.
        fn item(
            &self,
            id: i64,
            title: i64,
            se: Option<(i64, i64)>,
            air: Option<&str>,
            state: &str,
            file_age_days: Option<i64>,
        ) {
            let c = self.db.write();
            let kind = if se.is_some() { "episode" } else { "movie" };
            c.execute(
                "INSERT INTO item (id, title_id, kind, season_number, episode_number, air_date, state, state_changed_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0)",
                params![id, title, kind, se.map(|s| s.0), se.map(|s| s.1), air, state],
            )
            .unwrap();
            if let Some(age) = file_age_days {
                c.execute(
                    "INSERT INTO media_file (item_id, library_id, path, size_bytes, added_at)
                     SELECT ?1, library_id, 'x', 1, ?2 FROM title WHERE id = ?3",
                    params![id, NOW - age * DAY, title],
                )
                .unwrap();
            }
        }

        fn watched(&self, item: i64, days_ago: i64) {
            self.db
                .write()
                .execute(
                    "INSERT INTO watch_state (user_id, item_id, played_at) VALUES (10, ?1, ?2)",
                    params![item, NOW - days_ago * DAY],
                )
                .unwrap();
        }

        fn stopped(&self, item: i64, position: f64, days_ago: i64) {
            self.db
                .write()
                .execute(
                    "INSERT INTO play_position (user_id, item_id, position, duration, updated_at) VALUES (10, ?1, ?2, 1000, ?3)",
                    params![item, position, NOW - days_ago * DAY],
                )
                .unwrap();
        }

        fn viewer(&self, libraries: Option<Vec<i64>>) -> Viewer {
            Viewer {
                user_id: 10,
                libraries,
                watched_share: 0.9,
                now: NOW,
                today: today(NOW),
                hidden: vec![],
                only: None,
                order: vec![],
                age: "1".into(),
            }
        }
    }

    fn ids(tiles: &[Tile]) -> Vec<i64> {
        tiles.iter().map(|t| t.item_id.unwrap_or(t.title_id)).collect()
    }

    #[test]
    fn dates() {
        assert_eq!(today(NOW), "2026-06-12");
        assert_eq!(date_days_ago(NOW, 21), "2026-05-22");
        assert_eq!(today(0), "1970-01-01");
    }

    #[test]
    fn series_play_button() {
        let f = Fixture::new();
        f.title(1, "series", 2);
        f.item(11, 1, Some((1, 1)), Some("2026-01-01"), "on_disk", Some(90));
        f.item(12, 1, Some((1, 2)), Some("2026-01-08"), "on_disk", Some(90));
        f.item(13, 1, Some((2, 1)), Some("2026-05-01"), "wanted", None);
        f.item(14, 1, Some((2, 2)), Some("2027-01-01"), "not_on_disk", None);
        let v = f.viewer(None);
        let conn = f.db.read().unwrap();
        // Not started: the first episode.
        let p = series_play(&conn, &v, 1, None).unwrap().unwrap();
        assert_eq!((p.action.clone(), p.tile.item_id), (Action::Start, Some(11)));
        // Stopped in the first: continue there, with the position.
        f.stopped(11, 300.0, 2);
        let p = series_play(&conn, &v, 1, None).unwrap().unwrap();
        assert_eq!((p.action.clone(), p.tile.item_id, p.tile.position), (Action::Continue, Some(11), 300.0));
        // Watched the first: the second.
        f.watched(11, 1);
        let p = series_play(&conn, &v, 1, None).unwrap().unwrap();
        assert_eq!((p.action.clone(), p.tile.item_id, p.tile.playable), (Action::Next, Some(12), true));
        // Watched the second: the next is wanted, not on disk, and shown as such.
        f.watched(12, 0);
        let p = series_play(&conn, &v, 1, None).unwrap().unwrap();
        assert_eq!((p.action.clone(), p.tile.item_id, p.tile.playable), (Action::Next, Some(13), false));
        assert_eq!(p.tile.state.as_deref(), Some("wanted"));
        // One season only.
        let p = series_play(&conn, &v, 1, Some(1)).unwrap().unwrap();
        assert_eq!((p.action, p.tile.item_id), (Action::Again, Some(11)));
    }

    #[test]
    fn next_up_and_started() {
        let f = Fixture::new();
        f.title(1, "series", 2);
        f.item(11, 1, Some((1, 1)), Some("2026-01-01"), "on_disk", Some(90));
        f.item(12, 1, Some((1, 2)), Some("2026-01-08"), "on_disk", Some(90));
        f.title(2, "series", 2);
        f.item(21, 2, Some((1, 1)), Some("2026-01-01"), "on_disk", Some(90));
        f.item(22, 2, Some((1, 2)), Some("2026-06-10"), "wanted", None);
        f.title(3, "series", 2);
        f.item(31, 3, Some((1, 1)), Some("2026-01-01"), "on_disk", Some(90));
        f.watched(21, 1); // series 2: the next is wanted
        f.watched(11, 3); // series 1: the next is on disk
        f.watched(31, 2); // series 3: all watched
        let v = f.viewer(None);
        let conn = f.db.read().unwrap();
        let (next, started) = series_rows(&conn, &v).unwrap();
        // Playable first, then the one still coming.
        assert_eq!(ids(&next), vec![12, 22]);
        assert_eq!(next[1].state.as_deref(), Some("wanted"));
        // Started and not finished, the most recent first.
        assert_eq!(ids(&started), vec![2, 1]);
        assert_eq!(started[0].note.as_deref(), Some("1 of 2 watched"));
        // New episodes: the one aired two days ago in a series they started.
        assert_eq!(ids(&new_episodes(&conn, &v).unwrap()), vec![22]);
        // Not shown to someone without the library.
        let (next, started) = series_rows(&conn, &f.viewer(Some(vec![1]))).unwrap();
        assert!(next.is_empty() && started.is_empty());
    }

    #[test]
    fn films_rows() {
        let f = Fixture::new();
        for (id, age) in [(1, 2), (2, 5), (3, 40), (4, 100)] {
            f.title(id, "movie", 1);
            f.item(id * 10, id, None, None, "on_disk", Some(age));
        }
        f.title(5, "series", 2);
        for e in 1..=10 {
            f.item(50 + e, 5, Some((2, e)), Some("2026-01-01"), "on_disk", Some(1));
        }
        f.stopped(30, 500.0, 1); // film 3 started
        f.watched(20, 1); // film 2 watched lately
        f.watched(40, 60); // film 4 watched long ago
        let v = f.viewer(None);
        let conn = f.db.read().unwrap();
        assert_eq!(ids(&continue_watching(&conn, &v).unwrap()), vec![30]);
        // Newest first; the season pack is one tile; the watched film is left out.
        let recent = recently_added(&conn, &v).unwrap();
        assert_eq!(ids(&recent), vec![5, 10]);
        assert_eq!(recent[0].note.as_deref(), Some("Season 2 · 10 episodes"));
        let mut unwatched = ids(&unwatched(&conn, &v).unwrap());
        unwatched.sort();
        assert_eq!(unwatched, vec![5, 10]);
        assert_eq!(ids(&watch_again(&conn, &v).unwrap()), vec![40]);
        let all = rows(&conn, &v).unwrap();
        let names: Vec<&str> = all.iter().map(|r| r.heading.as_str()).collect();
        assert_eq!(
            names,
            vec!["Continue watching", "Recently added", "Not watched yet", "Watch again", "Films", "Shows"]
        );
        // Films left out of "All libraries": nothing of them on the home, not even what was
        // started there.
        let mut hiding = f.viewer(None);
        hiding.hidden = vec![1];
        let names: Vec<String> = rows(&conn, &hiding).unwrap().into_iter().map(|r| r.heading).collect();
        assert_eq!(names, vec!["Recently added", "Not watched yet", "Shows"]);
        assert!(continue_watching(&conn, &hiding).unwrap().is_empty());
        // Films chosen in the selector, left out or not: every row keeps to them.
        hiding.only = Some(1);
        let names: Vec<String> = rows(&conn, &hiding).unwrap().into_iter().map(|r| r.heading).collect();
        assert_eq!(names, vec!["Continue watching", "Recently added", "Not watched yet", "Watch again", "Films"]);
        assert_eq!(ids(&recently_added(&conn, &hiding).unwrap()), vec![10]);
    }
}
