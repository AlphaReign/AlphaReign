//! Discover: lists and search beyond the library, with filters and pages, and what the server has of each
//! title. A child's profile is refused all of it (`profiles::FOR_A_CHILD`). Contract in docs/streaming/api.md.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use ar_catalog::{Browse, FEW_VOTES, ListPage};
use ar_db::rusqlite::params_from_iter;
use ar_db::rusqlite::types::Value as Bind;
use axum::extract::{Query, State};
use axum::routing::get;
use axum::{Json, Router};
use futures_util::{StreamExt, TryStreamExt, stream};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::auth::User;
use crate::error::{ApiError, ApiResult};
use crate::library_list::{given, years_of};

/// Titles on a page.
const PAGE: usize = 20;
/// Where TMDB filters nothing, the server does it for so many pages of TMDB, of 20 titles each.
const LOOKED_THROUGH: u32 = 10;
/// A page that leaves out what is here reads so many pages of TMDB before it is content with less than 20.
const READ_AT_MOST: u32 = 10;
/// In the numbers of TMDB, for films and series alike.
const ANIMATION: i64 = 16;

pub fn routes() -> Router<AppState> {
    Router::new().route("/discover", get(discover)).route("/discover/filters", get(filters))
}

#[derive(Debug, Default, Deserialize)]
struct Asked {
    kind: Option<String>,
    q: Option<String>,
    list: Option<String>,
    genre: Option<String>,
    year: Option<String>,
    rating: Option<String>,
    sort: Option<String>,
    owned: Option<String>,
    cursor: Option<String>,
}

const SORTS: [&str; 3] = ["popular", "rated", "newest"];

fn lists(series: bool) -> &'static [&'static str] {
    if series {
        &["trending", "popular", "upcoming", "on_the_air", "recommended"]
    } else {
        &["trending", "popular", "upcoming", "recommended"]
    }
}

/// What was asked for, looked at once.
#[derive(Debug)]
struct Ask {
    words: Option<String>,
    browse: Browse,
    hide: bool,
    /// The page of the list and the place on it to begin at.
    from: (u32, usize),
}

impl Ask {
    fn of(kind: &'static str, q: &Asked) -> ApiResult<Self> {
        let bad = |why: &str| ApiError::bad_request(why);
        let (series, anime) = (kind != "movie", kind == "anime");
        let words = given(&q.q).map(String::from);
        let list = given(&q.list).unwrap_or("trending");
        if !lists(series).contains(&list) {
            return Err(bad(&format!("list is one of: {}.", lists(series).join(", "))));
        }
        let genres = given(&q.genre)
            .into_iter()
            .flat_map(|g| g.split('|'))
            .map(|g| g.trim().parse::<i64>())
            .collect::<Result<Vec<_>, _>>()
            .ok()
            .filter(|g| g.len() <= 10)
            .ok_or_else(|| bad("genre is the number of a genre, or up to ten with | between."))?;
        let rating = given(&q.rating)
            .map(|text| text.parse::<f64>().ok().filter(|r| (0.0..=10.0).contains(r)))
            .map(|rating| rating.ok_or_else(|| bad("rating is a number from 0 to 10.")))
            .transpose()?
            .filter(|r| *r > 0.0);
        let sort = given(&q.sort);
        if sort.is_some_and(|s| !SORTS.contains(&s)) {
            return Err(bad("sort is popular, rated or newest."));
        }
        let hide = match given(&q.owned) {
            None => words.is_none(),
            Some("hide") => true,
            Some("show") => false,
            Some(_) => return Err(bad("owned is hide or show.")),
        };
        let from = match given(&q.cursor) {
            None => (1, 0),
            Some(text) => text
                .split_once('.')
                .and_then(|(page, place)| Some((page.parse().ok()?, place.parse().ok()?)))
                .filter(|(page, _)| (1..=500).contains(page))
                .ok_or_else(|| bad("That cursor is not one."))?,
        };
        let years = years_of(given(&q.year))?;
        let (list, sort) = (list.to_string(), sort.map(String::from));
        Ok(Self { words, browse: Browse { series, anime, list, genres, years, rating, sort }, hide, from })
    }

    /// Whether anything is asked of the titles that a list of TMDB without filters does not do.
    fn narrowed(&self) -> bool {
        let b = &self.browse;
        !b.genres.is_empty() || b.years != (None, None) || b.rating.is_some() || b.sort.is_some()
    }

    fn date<'a>(&self, entry: &'a Value) -> &'a str {
        entry[if self.browse.series { "first_air_date" } else { "release_date" }].as_str().unwrap_or_default()
    }

    /// Whether the server lets a title through, where TMDB does not filter.
    fn fits(&self, entry: &Value) -> bool {
        let b = &self.browse;
        let has = |genre: &i64| entry["genre_ids"].as_array().is_some_and(|ids| ids.iter().any(|id| id == *genre));
        if b.anime && !(has(&ANIMATION) && entry["original_language"] == "ja") {
            return false;
        }
        if let (from, to) = b.years
            && (from, to) != (None, None)
        {
            let year = self.date(entry).get(..4).and_then(|y| y.parse::<i64>().ok());
            if !year.is_some_and(|y| from.is_none_or(|f| y >= f) && to.is_none_or(|t| y <= t)) {
                return false;
            }
        }
        let rated = |least| voted(entry) && entry["vote_average"].as_f64().is_some_and(|r| r >= least);
        b.genres.iter().all(has) && b.rating.is_none_or(rated)
    }

    /// The titles that fit, each once, in the order that was asked for.
    fn choose(&self, entries: Vec<Value>) -> Vec<Value> {
        let mut seen = HashSet::new();
        let mut out: Vec<Value> = entries
            .into_iter()
            .filter(|e| self.fits(e) && e["id"].as_i64().is_some_and(|id| seen.insert(id)))
            .collect();
        let number = |e: &Value, name: &str| e[name].as_f64().unwrap_or(0.0);
        match self.browse.sort.as_deref() {
            Some("popular") => out.sort_by(|a, b| number(b, "popularity").total_cmp(&number(a, "popularity"))),
            Some("rated") => out.sort_by(|a, b| {
                let (x, y) = (number(a, "vote_average"), number(b, "vote_average"));
                voted(b).cmp(&voted(a)).then(y.total_cmp(&x))
            }),
            Some("newest") => out.sort_by(|a, b| self.date(b).cmp(self.date(a))),
            _ => {}
        }
        out
    }
}

fn voted(entry: &Value) -> bool {
    entry["vote_count"].as_u64().unwrap_or(0) >= FEW_VOTES
}

/// Where the titles come from.
enum Source {
    /// Page by page, as TMDB has them.
    Pages,
    /// Filtered here, all at once.
    Chosen(Vec<Value>),
}

/// One title for the page.
type Card = Value;

/// A page that is ready.
#[derive(Debug, Default, PartialEq)]
struct Filled {
    cards: Vec<Card>,
    next: Option<(u32, usize)>,
    hidden: usize,
}

/// Fill a page from the list, beginning at `from`: what `card` gives, without what is to be hidden (its second value) and
/// what is there already. When there is a next page it has at least one title: the list is read up to it.
async fn fill<Read>(
    from: (u32, usize),
    mut read: impl FnMut(u32) -> Read,
    mut cards: impl FnMut(&[Value]) -> ApiResult<Vec<(Card, bool)>>,
) -> ApiResult<Filled>
where
    Read: Future<Output = ApiResult<ListPage>>,
{
    let (mut page, mut place) = from;
    let mut seen = HashSet::new();
    let mut out: Vec<(Card, (u32, usize), usize)> = Vec::new();
    let mut hidden = 0;
    let done = |out: Vec<(Card, _, _)>, next, hidden| Filled {
        cards: out.into_iter().map(|(card, _, _)| card).collect(),
        next,
        hidden,
    };
    for count in 1.. {
        let found = match read(page).await {
            Ok(found) => found,
            // What was found is shown; the next page asks again and tells of the error if it stays.
            Err(_) if !out.is_empty() => return Ok(done(out, Some((page, place)), hidden)),
            Err(e) => return Err(e),
        };
        for (at, (card, hide)) in cards(&found.results)?.into_iter().enumerate().skip(place) {
            if hide {
                hidden += 1;
            } else if seen.insert(card["tmdbId"].as_i64()) {
                if out.len() == PAGE {
                    return Ok(done(out, Some((page, at)), hidden));
                }
                out.push((card, (page, at), hidden));
            }
        }
        if page >= found.pages {
            break;
        }
        (page, place) = (page + 1, 0);
        // Long enough: the last one found is where the next page begins.
        if count >= READ_AT_MOST
            && out.len() > 1
            && let Some((_, at, hidden)) = out.pop()
        {
            return Ok(done(out, Some(at), hidden));
        }
    }
    Ok(done(out, None, hidden))
}

async fn discover(State(state): State<AppState>, user: User, Query(q): Query<Asked>) -> ApiResult<Json<Value>> {
    let kind = match given(&q.kind).unwrap_or("movie") {
        "movie" => "movie",
        "series" => "series",
        "anime" => "anime",
        "music" => return music(&state, &user, given(&q.q)).await,
        _ => return Err(ApiError::bad_request("kind is movie, series, anime or music.")),
    };
    let ask = Ask::of(kind, &q)?;
    let tmdb = state.catalog.tmdb();
    let b = &ask.browse;
    let year = b.years.0.filter(|_| b.years.0 == b.years.1);
    let read = |page: u32| {
        let (words, b) = (ask.words.as_deref(), &ask.browse);
        async move {
            Ok::<_, ApiError>(match words {
                Some(words) => tmdb.by_words(b.series, words, year, page).await?,
                None if b.list == "trending" && !b.anime => tmdb.trending(b.series, page).await?,
                None => tmdb.filtered(b, page).await?,
            })
        }
    };
    let recommended = ask.words.is_none() && b.list == "recommended";
    let filters_here = match ask.words {
        Some(_) => b.anime || ask.narrowed(),
        None => b.list == "trending" && !b.anime && ask.narrowed(),
    };
    let (mut among, mut based_on) = (None, None);
    let source = if recommended {
        let (entries, seeds) = crate::catalog_routes::recommendations(&state, &user, kind, b.series).await?;
        based_on = Some(seeds);
        Source::Chosen(ask.choose(entries))
    } else if filters_here {
        let first = read(1).await?;
        if first.pages > LOOKED_THROUGH {
            among = Some(LOOKED_THROUGH as usize * PAGE);
        }
        let rest = stream::iter(2..=first.pages.min(LOOKED_THROUGH)).map(read).buffered(5);
        let rest: Vec<ListPage> = rest.try_collect().await?;
        Source::Chosen(ask.choose(std::iter::once(first).chain(rest).flat_map(|p| p.results).collect()))
    } else {
        Source::Pages
    };

    let table = if b.series { "tmdb_tv" } else { "tmdb_movie" };
    let mut total = None;
    let cards = |entries: &[Value]| {
        let ids: Vec<String> = entries.iter().filter_map(|e| e["id"].as_i64()).map(|id| id.to_string()).collect();
        let here = standing(&state, &user, table, &ids)?;
        let card = |entry: &Value| {
            let id = entry["id"].as_i64()?;
            let known = here.get(&id.to_string());
            let status = known.map_or("none", |k| k.status);
            // What they have seen is no recommendation, also when its file is gone.
            let hide = ask.hide && (status == "in_library" || (recommended && known.is_some_and(|k| k.watched)));
            Some((
                json!({
                    "kind": kind,
                    "tmdbId": id,
                    "name": entry[if b.series { "name" } else { "title" }],
                    "year": ask.date(entry).get(..4).and_then(|y| y.parse::<i64>().ok()),
                    "overview": entry["overview"],
                    "posterPath": entry["poster_path"],
                    "rating": entry["vote_average"],
                    "titleId": known.map(|k| k.title_id),
                    "state": known.and_then(|k| k.state.clone()),
                    "status": status,
                }),
                hide,
            ))
        };
        // An entry without a number keeps its place and is never shown.
        Ok(entries.iter().map(|e| card(e).unwrap_or((Value::Null, true))).collect::<Vec<_>>())
    };
    let filled = match source {
        Source::Chosen(entries) => {
            total = Some(cards(&entries)?.iter().filter(|(_, hide)| !hide).count());
            let one = ListPage { results: entries, pages: 1, total: 0 };
            fill(ask.from, |_| std::future::ready(Ok(one.clone())), cards).await?
        }
        Source::Pages => {
            let of_all = AtomicUsize::new(0);
            let read = |page| {
                let (answer, of_all) = (read(page), &of_all);
                async move { answer.await.inspect(|found| of_all.store(found.total as usize, Relaxed)) }
            };
            let filled = fill(ask.from, read, cards).await?;
            if ask.from == (1, 0) && filled.next.is_none() {
                total = Some(filled.cards.len());
            } else if !ask.hide {
                total = Some(of_all.load(Relaxed));
            }
            filled
        }
    };
    Ok(Json(json!({
        "results": filled.cards,
        "nextCursor": filled.next.map(|(page, place)| format!("{page}.{place}")),
        "total": total,
        "among": among,
        "hidden": filled.hidden,
        "basedOn": based_on,
        "configured": tmdb.is_configured(),
    })))
}

/// Artists have no lists and no filters.
async fn music(state: &AppState, user: &User, words: Option<&str>) -> ApiResult<Json<Value>> {
    let mut results = match words {
        Some(words) => crate::catalog_routes::artists(state, user, words).await?,
        None => Vec::new(),
    };
    let ids: Vec<String> = results.iter().filter_map(|r| r["mbid"].as_str()).map(String::from).collect();
    let here = standing(state, user, "musicbrainz_artist", &ids)?;
    for artist in &mut results {
        let known = artist["mbid"].as_str().and_then(|id| here.get(id));
        artist["status"] = json!(known.map_or("none", |k| k.status));
    }
    Ok(Json(json!({
        "total": results.len(),
        "results": results,
        "nextCursor": null,
        "among": null,
        "hidden": 0,
        "basedOn": null,
        "configured": true,
    })))
}

/// What the server has of a title that was found outside.
struct Known {
    title_id: i64,
    status: &'static str,
    /// By this person, at least a part of it.
    watched: bool,
    state: Option<String>,
}

/// How it stands with these titles, by their ids at `source`: only those in the catalogue that the person may see.
fn standing(state: &AppState, user: &User, source: &str, ids: &[String]) -> ApiResult<HashMap<String, Known>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let marks = vec!["?"; ids.len()].join(",");
    // A request that waits is the business of who asked and of the admins.
    let mut binds: Vec<Bind> = vec![user.is_admin().into(), user.id.into(), source.to_string().into()];
    binds.extend(ids.iter().map(|id| id.clone().into()));
    let found: Vec<(String, i64, &'static str, bool)> = {
        let conn = state.db.read()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT e.value, e.title_id,
                    EXISTS (SELECT 1 FROM item i JOIN media_file f ON f.item_id = i.id AND f.deleted_at IS NULL
                             WHERE i.title_id = e.title_id),
                    EXISTS (SELECT 1 FROM item i WHERE i.title_id = e.title_id AND i.state = 'downloading'),
                    EXISTS (SELECT 1 FROM item i WHERE i.title_id = e.title_id AND i.state = 'wanted')
                      OR EXISTS (SELECT 1 FROM request r WHERE r.title_id = e.title_id AND r.state = 'active'),
                    EXISTS (SELECT 1 FROM request r WHERE r.title_id = e.title_id AND r.state = 'pending'
                             AND (?1 OR r.user_id = ?2)),
                    EXISTS (SELECT 1 FROM item i JOIN watch_state w ON w.item_id = i.id AND w.user_id = ?2
                             WHERE i.title_id = e.title_id)
               FROM external_id e WHERE e.source = ?3 AND e.value IN ({marks})"
        ))?;
        stmt.query_map(params_from_iter(binds), |r| {
            let status = match (r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?) {
                (true, ..) => "in_library",
                (_, true, ..) => "downloading",
                (_, _, true, _) => "requested",
                (_, _, _, true) => "waiting",
                _ => "none",
            };
            Ok((r.get(0)?, r.get(1)?, status, r.get(6)?))
        })?
        .collect::<Result<_, _>>()?
    };
    let mut out = HashMap::new();
    for (id, title_id, status, watched) in found {
        if crate::access::may_see_title(&state.db, user, title_id)? {
            out.insert(id, Known { title_id, status, watched, state: state.catalog.title_state(title_id)? });
        }
    }
    Ok(out)
}

/// What there is to choose from.
async fn filters(State(state): State<AppState>, _user: User, Query(q): Query<Asked>) -> ApiResult<Json<Value>> {
    let kind = given(&q.kind).unwrap_or("movie");
    let series = match kind {
        "movie" => false,
        "series" | "anime" => true,
        "music" => return Ok(Json(json!({"lists": [], "sorts": [], "genres": []}))),
        _ => return Err(ApiError::bad_request("kind is movie, series, anime or music.")),
    };
    // Every anime is animation already.
    let genres =
        state.catalog.tmdb().genres(series).await?.into_iter().filter(|(id, _)| kind != "anime" || *id != ANIMATION);
    let genres: Vec<Value> = genres.map(|(id, name)| json!({"id": id, "name": name})).collect();
    Ok(Json(json!({"lists": lists(series), "sorts": SORTS, "genres": genres})))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A list of `pages` pages of 20, numbered from 1. What is in `owned` is hidden. Gives the page and what was read.
    async fn filled(from: (u32, usize), pages: u32, owned: impl Fn(i64) -> bool) -> (Vec<i64>, Filled, u32) {
        let read = std::cell::Cell::new(0);
        let page = fill(
            from,
            |page| {
                read.set(read.get() + 1);
                let first = i64::from(page - 1) * 20 + 1;
                let results = (first..first + 20).map(|id| json!({"tmdbId": id})).collect();
                std::future::ready(Ok(ListPage { results, pages, total: pages * 20 }))
            },
            |entries| Ok(entries.iter().map(|e| (e.clone(), owned(e["tmdbId"].as_i64().unwrap()))).collect()),
        )
        .await
        .unwrap();
        (page.cards.iter().map(|c| c["tmdbId"].as_i64().unwrap()).collect(), page, read.get())
    }

    /// All pages one after another.
    async fn all(pages: u32, owned: impl Fn(i64) -> bool + Copy) -> Vec<i64> {
        let (mut from, mut out) = ((1, 0), Vec::new());
        loop {
            let (ids, page, _) = filled(from, pages, owned).await;
            assert!(!ids.is_empty() || (from == (1, 0) && page.next.is_none()), "an empty page after {from:?}");
            assert!(ids.len() <= PAGE);
            out.extend(ids);
            match page.next {
                Some(next) => from = next,
                None => return out,
            }
        }
    }

    #[tokio::test]
    async fn every_title_comes_once_and_no_page_is_empty() {
        for owned in [|_| false, |id| id % 3 == 0, |id| id % 37 != 0, |id| id > 25, |id| id < 390, |id| id != 21] {
            let wanted: Vec<i64> = (1..=400).filter(|id| !owned(*id)).collect();
            assert_eq!(all(20, owned).await, wanted);
        }
        assert!(all(20, |_| true).await.is_empty());
        // The very end of a list is the end, also when a page is just full.
        let (ids, page, _) = filled((1, 0), 1, |_| false).await;
        assert_eq!((ids.len(), page.next), (20, None));
        // Where little is left, not the whole list is read for one page.
        let (ids, page, read) = filled((1, 0), 400, |id| id % 100 != 0).await;
        assert_eq!((ids, page.next, read), (vec![100], Some((10, 19)), 10));
    }

    #[test]
    fn the_server_filters_and_sorts_what_tmdb_does_not() {
        let ask = |change: fn(&mut Asked)| {
            let mut q = Asked { q: Some("made".into()), ..Default::default() };
            change(&mut q);
            Ask::of("movie", &q).unwrap_or_else(|_| panic!("{q:?}"))
        };
        let film = |id: i64, date: &str, rating: f64, votes: i64, genres: &[i64]| {
            json!({"id": id, "release_date": date, "vote_average": rating, "vote_count": votes, "genre_ids": genres,
                   "popularity": id})
        };
        let films = vec![
            film(1, "1999-05-01", 7.0, 500, &[35]),
            film(2, "2005-01-01", 9.9, 2, &[35, 18]),
            film(3, "", 6.0, 50, &[18]),
            film(4, "2010-12-31", 8.0, 900, &[]),
            film(1, "1999-05-01", 7.0, 500, &[35]),
        ];
        let ids = |ask: Ask| ask.choose(films.clone()).iter().map(|e| e["id"].as_i64().unwrap()).collect::<Vec<_>>();
        assert_eq!(ids(ask(|_| {})), [1, 2, 3, 4]);
        assert_eq!(ids(ask(|q| q.genre = Some("35".into()))), [1, 2]);
        assert_eq!(ids(ask(|q| q.genre = Some("35|18".into()))), [2]);
        assert_eq!(ids(ask(|q| q.year = Some("2000-2010".into()))), [2, 4]);
        assert_eq!(ids(ask(|q| q.year = Some("-1999".into()))), [1]);
        assert_eq!(ids(ask(|q| q.rating = Some("7".into()))), [1, 4], "two votes are no rating");
        assert_eq!(ids(ask(|q| q.sort = Some("rated".into()))), [4, 1, 3, 2]);
        assert_eq!(ids(ask(|q| q.sort = Some("newest".into()))), [4, 2, 1, 3]);
        assert_eq!(ids(ask(|q| q.sort = Some("popular".into()))), [4, 3, 2, 1]);
        for (name, value) in [
            ("list", "on_the_air"),
            ("genre", "Comedy"),
            ("year", "x"),
            ("rating", "11"),
            ("sort", "name"),
            ("owned", "no"),
            ("cursor", "3"),
            ("cursor", "0.0"),
        ] {
            let q: Asked = serde_json::from_value(json!({name: value})).unwrap();
            assert!(Ask::of("movie", &q).is_err(), "{name}={value}");
        }
    }
}
