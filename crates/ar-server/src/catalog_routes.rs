//! Catalogue endpoints: search, titles, libraries, quality profiles, images.

use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::auth::{Admin, User};
use crate::error::{ApiError, ApiResult};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/search", get(search))
        .route("/genres", get(genres))
        .route("/titles/{id}/refresh", axum::routing::post(refresh_title))
        .route("/discover/{kind}/{tmdb_id}", get(discover_title))
        .route("/people/{id}", get(person))
        .route("/collections/{id}", get(collection))
        .route("/collections/{id}/request", axum::routing::post(request_collection))
        .route("/titles", get(list_titles).post(add_title))
        .route("/artists", axum::routing::post(add_artist))
        .route("/titles/{id}", get(get_title).delete(remove_title))
        .route("/libraries", get(list_libraries).post(create_library))
        .route("/libraries/{id}", axum::routing::put(update_library).delete(delete_library))
        .route("/titles/{id}/search", axum::routing::post(search_title))
        .route("/titles/{id}/files/delete", axum::routing::post(delete_title_files))
        .route("/items/{id}/file", axum::routing::delete(delete_item_file))
        .route("/titles/{id}/retention", axum::routing::put(set_title_retention))
        .route("/titles/{id}/quality-profile", axum::routing::put(set_title_quality_profile))
        .route("/titles/{id}/library", axum::routing::put(move_title))
        .route("/libraries/order", axum::routing::put(set_library_order))
        .route("/libraries/type-settings", get(type_settings))
        .route("/libraries/{id}/default", axum::routing::put(set_default_library))
        .route("/libraries/{id}/name", axum::routing::put(rename_library))
        .route("/libraries/{id}/type-settings", axum::routing::put(set_type_settings))
        .route("/titles/{id}/preferences", axum::routing::put(set_title_preferences))
        .route("/libraries/{id}/indexers", axum::routing::put(set_library_indexers))
        .route("/libraries/{id}/convert", axum::routing::put(set_conversion))
        .route("/libraries/{id}/by-season", axum::routing::put(set_by_season))
        .route("/libraries/{id}/season-folders", axum::routing::put(set_season_folders))
        .route("/libraries/{id}/preferences", axum::routing::put(set_release_preferences))
        .route("/libraries/{id}/scan", get(last_scan).post(start_scan))
        .route("/libraries/{id}/assign", axum::routing::post(assign_file))
        .route("/libraries/{id}/subtitle-languages", axum::routing::put(set_subtitle_languages))
        .route("/quality-profiles", get(quality_profiles).post(create_profile))
        .route("/quality-profiles/{id}", axum::routing::put(update_profile).delete(delete_profile))
        .route("/images/tmdb/{size}/{file}", get(image))
}

#[derive(Deserialize)]
struct SearchQuery {
    #[serde(default)]
    q: String,
    #[serde(default)]
    kind: Option<String>,
    /// With no words to search for: `trending`, `popular` or `upcoming`.
    #[serde(default)]
    list: Option<String>,
    /// With no words to search for: only titles of this TMDB genre, ordered by `sort`
    /// (`popular`, `rated` or `newest`).
    #[serde(default)]
    genre: Option<i64>,
    #[serde(default)]
    sort: Option<String>,
    #[serde(default)]
    page: Option<u32>,
    /// `show` keeps titles already in a library in the lists to browse and in Recommended;
    /// anything else leaves them out. A typed search always shows them.
    #[serde(default)]
    owned: Option<String>,
    /// TMDB ids, joined by commas, of titles added during this visit to the page. They stay in
    /// the list even when titles already in a library are hidden.
    #[serde(default)]
    keep: Option<String>,
}

/// A list to browse that leaves out titles already in a library reads up to this many more
/// TMDB pages to fill a page, so the page is not short or empty while the list goes on.
const EXTRA_PAGES: u32 = 4;
/// What TMDB gives on one page.
const TMDB_PAGE: usize = 20;

/// One search hit: TMDB id, name, year, overview, poster and rating.
/// Search the metadata source. Each result says whether it is already in the catalogue.
async fn search(State(state): State<AppState>, user: User, Query(query): Query<SearchQuery>) -> ApiResult<Json<Value>> {
    let kind = query.kind.as_deref().unwrap_or("movie");
    if kind == "music" {
        return Ok(Json(json!({"results": artists(&state, &user, &query.q).await?, "configured": true})));
    }
    let series = match kind {
        "movie" => false,
        "series" | "anime" => true,
        _ => return Err(ApiError::bad_request("Search movies, series, anime or music.")),
    };
    let browsing = query.q.trim().is_empty();
    let show_owned = query.owned.as_deref() == Some("show");
    if browsing && query.list.as_deref() == Some("recommended") {
        return recommended(&state, &user, kind, series, show_owned).await;
    }
    // A person who types a name is often looking for their own copy, so a search hides nothing.
    let hide_owned = browsing && !show_owned;
    let tmdb = state.catalog.tmdb();
    let list = query.list.as_deref().unwrap_or("trending");
    let sort = query.sort.as_deref().unwrap_or("popular");
    let (tmdb_ref, query_ref) = (&tmdb, &query);
    let keep: Vec<i64> = query
        .keep
        .as_deref()
        .unwrap_or_default()
        .split(',')
        .filter_map(|id| id.trim().parse().ok())
        .take(200)
        .collect();
    let filled = fill_page(
        query.page.unwrap_or(1).max(1),
        hide_owned,
        &keep,
        move |page| async move {
            let (tmdb, query) = (tmdb_ref, query_ref);
            // With nothing typed, a list to browse is given.
            Ok(if browsing {
                tmdb.browse(series, kind == "anime", list, query.genre, sort, page).await?
            } else {
                tmdb.search_page(series, &query.q, page).await?
            })
        },
        |entry| {
            Ok(tmdb_card(&state, &user, entry, Some(series))?.map(|mut card| {
                // The kind that was asked for stays: an anime library is chosen by it.
                card["kind"] = json!(kind);
                card
            }))
        },
    )
    .await?;
    // `page` is the last TMDB page read, so the next request goes on after it.
    Ok(Json(json!({
        "results": filled.results,
        "page": filled.page,
        "pages": filled.pages,
        "hidden": filled.hidden,
        "configured": tmdb.is_configured(),
    })))
}

/// One page for Discover, and the last TMDB page read for it.
#[derive(Debug)]
struct Filled {
    results: Vec<Value>,
    page: u32,
    pages: u32,
    /// Titles left out because they are in a library already.
    hidden: usize,
}

/// Read TMDB page `start` and make cards of it. With `hide_owned`, a card of a title in the
/// catalogue is left out, and the next pages are read too (at most `EXTRA_PAGES`) until there
/// are a page's worth of cards or the list ends. A title whose TMDB id is in `keep` is never left out.
async fn fill_page<Read>(
    start: u32,
    hide_owned: bool,
    keep: &[i64],
    mut read: impl FnMut(u32) -> Read,
    mut card: impl FnMut(&Value) -> ApiResult<Option<Value>>,
) -> ApiResult<Filled>
where
    Read: std::future::Future<Output = ApiResult<(Vec<Value>, u32)>>,
{
    let mut filled = Filled { results: Vec::new(), page: start, pages: 1, hidden: 0 };
    for extra in 0..=EXTRA_PAGES {
        let (found, pages) = read(filled.page).await?;
        filled.pages = pages;
        for entry in &found {
            let Some(card) = card(entry)? else { continue };
            let kept = card["tmdbId"].as_i64().is_some_and(|id| keep.contains(&id));
            if hide_owned && !card["titleId"].is_null() && !kept {
                filled.hidden += 1;
            } else {
                filled.results.push(card);
            }
        }
        // TMDB gives no page past 500.
        if !hide_owned || filled.results.len() >= TMDB_PAGE || filled.page >= pages.min(500) || extra == EXTRA_PAGES {
            break;
        }
        filled.page += 1;
    }
    Ok(filled)
}

#[derive(Deserialize)]
struct SubtitleLanguages {
    /// Left out or empty takes the setting for all libraries.
    #[serde(default)]
    languages: Option<String>,
}

async fn set_subtitle_languages(
    State(state): State<AppState>,
    _admin: Admin,
    Path(id): Path<i64>,
    Json(body): Json<SubtitleLanguages>,
) -> ApiResult<Json<Value>> {
    let library = state.catalog.set_subtitle_languages(id, body.languages.as_deref())?;
    state.publish("libraries", json!({"id": id}));
    Ok(Json(json!({"library": library})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AssignBody {
    /// The file, as the look through the folder named it: its path inside the library folder.
    path: String,
    item_id: i64,
}

/// Tie a file the look through the folder did not recognise to a movie, an episode or an album.
async fn assign_file(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(body): Json<AssignBody>,
) -> ApiResult<Json<Value>> {
    state.lifecycle.adopt_file(id, &body.path, body.item_id, admin.id)?;
    state.publish("titles", json!({}));
    Ok(Json(json!({"ok": true})))
}

/// Fetch a title's details again now: new episodes or albums, a changed date, a new poster.
async fn refresh_title(State(state): State<AppState>, _admin: Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let added = state.catalog.refresh_title(id).await?;
    // A new episode may be owed to somebody.
    state.lifecycle.top_up_all(Some(id))?;
    Ok(Json(json!({"title": state.catalog.title(id)?, "added": added})))
}

/// Titles a person may like, from what they watched and asked for lately: what TMDB recommends
/// for each of those, the ones that come up most first. What the person has already is left out.
async fn recommended(
    state: &AppState,
    user: &User,
    kind: &str,
    series: bool,
    show_owned: bool,
) -> ApiResult<Json<Value>> {
    let (ranked, seeds) = recommendations(state, user, kind, series).await?;
    let mut results = Vec::new();
    for entry in ranked {
        let Some(mut card) = tmdb_card(state, user, &entry, Some(series))? else { continue };
        // In the catalogue already: nothing new, unless asked for.
        if !show_owned && !card["titleId"].is_null() {
            continue;
        }
        card["kind"] = json!(kind);
        results.push(card);
        if results.len() == 40 {
            break;
        }
    }
    Ok(Json(json!({
        "results": results,
        "page": 1,
        "pages": 1,
        "configured": state.catalog.tmdb().is_configured(),
        "basedOn": seeds,
    })))
}

/// What TMDB recommends for the person's latest titles, as TMDB sends it, the best first, without what they saved for
/// later; and from how many titles it was made.
pub(crate) async fn recommendations(
    state: &AppState,
    user: &User,
    kind: &str,
    series: bool,
) -> ApiResult<(Vec<Value>, usize)> {
    let tmdb = state.catalog.tmdb();
    // The person's latest titles of this kind: watched, requested or saved for later.
    let seeds: Vec<(i64, String)> = {
        let conn = state.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT t.id, e.value, max(seen.at) AS latest
               FROM (SELECT i.title_id AS title_id, w.played_at AS at FROM watch_state w JOIN item i ON i.id = w.item_id
                      WHERE w.user_id = ?1
                     UNION ALL
                     SELECT r.title_id, r.created_at FROM request r
                      WHERE r.user_id = ?1 AND r.state IN ('active', 'done')) seen
               JOIN title t ON t.id = seen.title_id
               JOIN library l ON l.id = t.library_id
               JOIN external_id e ON e.title_id = t.id AND e.source = ?2
              WHERE t.kind = ?3 AND (l.kind = 'anime') = ?4
              GROUP BY t.id ORDER BY latest DESC LIMIT 8",
        )?;
        stmt.query_map(
            ar_db::rusqlite::params![
                user.id,
                if series { "tmdb_tv" } else { "tmdb_movie" },
                if series { "series" } else { "movie" },
                kind == "anime"
            ],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?
        .collect::<Result<_, _>>()?
    };
    // What the person saved for later is theirs already too.
    let saved: Vec<i64> = {
        let conn = state.db.read()?;
        let mut stmt = conn.prepare("SELECT tmdb_id FROM watchlist WHERE user_id = ?1 AND (kind = 'movie') = ?2")?;
        stmt.query_map(ar_db::rusqlite::params![user.id, !series], |r| r.get(0))?.collect::<Result<_, _>>()?
    };
    // Each title gives its recommendations, best first. A title recommended by several of the
    // person's titles, and high in their lists, comes first. The latest titles weigh a little more.
    let mut scores: std::collections::HashMap<i64, (f64, Value)> = std::collections::HashMap::new();
    for (index, (_, tmdb_id)) in seeds.iter().enumerate() {
        let Ok(id) = tmdb_id.parse::<i64>() else { continue };
        // One title TMDB cannot answer for does not spoil the list.
        let Ok(list) = tmdb.recommendations(series, id).await else { continue };
        let weight = 1.0 - index as f64 * 0.05;
        for (place, entry) in list.iter().take(20).enumerate() {
            let Some(found) = entry["id"].as_i64() else { continue };
            let gain = weight * (1.0 - place as f64 / 40.0);
            scores.entry(found).and_modify(|(score, _)| *score += gain).or_insert((gain, entry.clone()));
        }
    }
    let mut ranked: Vec<(f64, Value)> = scores.into_values().collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
    let ranked = ranked.into_iter().map(|(_, entry)| entry);
    // Anime is told from other series the way the lists do it.
    let ranked = ranked.filter(|entry| !series || is_anime(entry) == (kind == "anime"));
    let ranked = ranked.filter(|entry| entry["id"].as_i64().is_some_and(|id| !saved.contains(&id)));
    Ok((ranked.collect(), seeds.len()))
}

/// Animation made in Japan is anime here, as in the lists of Discover.
fn is_anime(entry: &Value) -> bool {
    entry["original_language"] == "ja"
        && (entry["genre_ids"].as_array().is_some_and(|ids| ids.iter().any(|id| id == 16))
            || entry["genres"].as_array().is_some_and(|genres| genres.iter().any(|g| g["id"] == 16)))
}

/// The genres a list of movies, series or anime can be narrowed to.
async fn genres(
    State(state): State<AppState>,
    _user: User,
    Query(query): Query<SearchQuery>,
) -> ApiResult<Json<Value>> {
    let kind = query.kind.as_deref().unwrap_or("movie");
    let genres: Vec<Value> = state
        .catalog
        .tmdb()
        .genres(kind != "movie")
        .await?
        .into_iter()
        // Every anime is animation already.
        .filter(|(id, _)| !(kind == "anime" && *id == 16))
        .map(|(id, name)| json!({"id": id, "name": name}))
        .collect();
    Ok(Json(json!({"genres": genres})))
}

/// A card for a movie or a series from a TMDB list, with what the catalogue knows about it.
/// `None` for anything that is neither, such as a person in a mixed list.
fn tmdb_card(state: &AppState, user: &User, entry: &Value, series: Option<bool>) -> ApiResult<Option<Value>> {
    let series = match series {
        Some(series) => series,
        None => match entry["media_type"].as_str() {
            Some("tv") => true,
            Some("movie") => false,
            _ => return Ok(None),
        },
    };
    let Some(tmdb_id) = entry["id"].as_i64() else { return Ok(None) };
    let kind = if series && is_anime(entry) {
        "anime"
    } else if series {
        "series"
    } else {
        "movie"
    };
    let date = entry[if series { "first_air_date" } else { "release_date" }].as_str().unwrap_or_default();
    let title_id = state.catalog.title_id_for(if series { "tmdb_tv" } else { "tmdb_movie" }, &tmdb_id.to_string())?;
    // A title in a library this person may not see is shown as not in the catalogue.
    let title_id = match title_id {
        Some(id) if !crate::access::may_see_title(&state.db, user, id)? => None,
        other => other,
    };
    let item_state = match title_id {
        Some(id) => state.catalog.title_state(id)?,
        None => None,
    };
    Ok(Some(json!({
        "kind": kind,
        "tmdbId": tmdb_id,
        "name": entry[if series { "name" } else { "title" }],
        "year": date.get(..4).and_then(|y| y.parse::<i64>().ok()),
        "overview": entry["overview"],
        "posterPath": entry["poster_path"],
        "rating": entry["vote_average"],
        "titleId": title_id,
        "state": item_state,
    })))
}

/// The page of a movie or a series that need not be in the catalogue: what it is about, who is
/// in it, a trailer, where it streams and what is like it.
async fn discover_title(
    State(state): State<AppState>,
    user: User,
    Path((kind, tmdb_id)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    let series = match kind.as_str() {
        "movie" => false,
        "series" | "anime" => true,
        _ => return Err(ApiError::bad_request("Only movies, series and anime have a page here.")),
    };
    let d = state.catalog.tmdb().details(series, tmdb_id).await?;
    let Some(mut card) = tmdb_card(&state, &user, &d, Some(series))? else {
        return Err(ApiError::bad_request("TMDB sent no title."));
    };
    // The kind the page was opened as stays: an anime library is chosen by it.
    card["kind"] = json!(kind);
    let people = |list: &Value, role: &str, most: usize| -> Vec<Value> {
        list.as_array()
            .into_iter()
            .flatten()
            .take(most)
            .map(|p| json!({"id": p["id"], "name": p["name"], "role": p[role], "profilePath": p["profile_path"]}))
            .collect()
    };
    let mut crew: Vec<Value> = people(&d["created_by"], "job", 4)
        .into_iter()
        .map(|mut p| {
            p["role"] = json!("Creator");
            p
        })
        .collect();
    // A person who directed and wrote is shown once, with both jobs.
    for p in d["credits"]["crew"].as_array().into_iter().flatten() {
        let Some(job) = p["job"]
            .as_str()
            .filter(|job| matches!(*job, "Director" | "Screenplay" | "Writer" | "Original Music Composer"))
        else {
            continue;
        };
        let job = if job == "Original Music Composer" { "Music" } else { job };
        let room = crew.len() < 8;
        if let Some(known) = crew.iter_mut().find(|known| known["id"] == p["id"]) {
            let roles = known["role"].as_str().unwrap_or_default().to_string();
            if !roles.split(", ").any(|role| role == job) {
                known["role"] = json!(format!("{roles}, {job}"));
            }
        } else if room {
            crew.push(json!({"id": p["id"], "name": p["name"], "role": job, "profilePath": p["profile_path"]}));
        }
    }
    let videos = d["videos"]["results"].as_array().cloned().unwrap_or_default();
    let on_youtube = |kind: &str| {
        videos
            .iter()
            .find(|v| v["site"] == "YouTube" && v["type"] == kind && v["key"].is_string())
            .map(|v| v["key"].clone())
    };
    let trailer = on_youtube("Trailer").or_else(|| on_youtube("Teaser"));
    let region = state.settings.get_text("metadata.region").trim().to_uppercase();
    let offers = &d["watch/providers"]["results"][region.as_str()];
    let mut providers = Vec::new();
    for (way, label) in
        [("flatrate", "Stream"), ("free", "Free"), ("ads", "Free with ads"), ("rent", "Rent"), ("buy", "Buy")]
    {
        for p in offers[way].as_array().into_iter().flatten() {
            if !providers.iter().any(|known: &Value| known["name"] == p["provider_name"]) {
                providers.push(json!({"name": p["provider_name"], "logoPath": p["logo_path"], "way": label}));
            }
        }
    }
    let mut similar = Vec::new();
    for entry in d["recommendations"]["results"].as_array().into_iter().flatten().take(18) {
        if let Some(card) = tmdb_card(&state, &user, entry, Some(series))? {
            similar.push(card);
        }
    }
    let runtime = if series { d["episode_run_time"][0].clone() } else { d["runtime"].clone() };
    Ok(Json(json!({
        "title": card,
        "backdropPath": d["backdrop_path"],
        "tagline": d["tagline"],
        "status": d["status"],
        "runtime": runtime,
        "seasons": d["number_of_seasons"],
        "episodes": d["number_of_episodes"],
        "genres": d["genres"].as_array().into_iter().flatten().filter_map(|g| g["name"].as_str()).collect::<Vec<_>>(),
        "imdbId": if series { d["external_ids"]["imdb_id"].clone() } else { d["imdb_id"].clone() },
        "collection": if d["belongs_to_collection"]["id"].is_i64() {
            json!({"id": d["belongs_to_collection"]["id"], "name": d["belongs_to_collection"]["name"]})
        } else {
            Value::Null
        },
        "cast": people(&d["credits"]["cast"], "character", 18),
        "crew": crew,
        "trailer": trailer,
        "region": region,
        "providers": providers,
        "similar": similar,
    })))
}

/// The movies of a collection, oldest first, each with what the catalogue knows about it.
async fn collection_parts(state: &AppState, user: &User, id: i64) -> ApiResult<(Value, Vec<Value>)> {
    let c = state.catalog.tmdb().collection(id).await?;
    let mut parts = Vec::new();
    for entry in c["parts"].as_array().into_iter().flatten() {
        if let Some(card) = tmdb_card(state, user, entry, Some(false))? {
            parts.push((entry["release_date"].as_str().unwrap_or("9999").to_string(), card));
        }
    }
    // A movie with no date yet is the last to come.
    parts.sort_by(|a, b| (a.0.is_empty(), &a.0).cmp(&(b.0.is_empty(), &b.0)));
    Ok((c, parts.into_iter().map(|(_, card)| card).collect()))
}

/// A collection of movies that belong together, such as a trilogy.
async fn collection(State(state): State<AppState>, user: User, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let (c, parts) = collection_parts(&state, &user, id).await?;
    Ok(Json(json!({
        "id": c["id"],
        "name": c["name"],
        "overview": c["overview"],
        "posterPath": c["poster_path"],
        "backdropPath": c["backdrop_path"],
        "movies": parts,
    })))
}

/// Request every movie of a collection that the person has not got or asked for yet. A movie
/// that is not out yet waits for its day, as any requested movie does.
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct CollectionRequest {
    /// The movie library the movies that are not in the catalogue yet go in. Left out, the default one.
    library_id: Option<i64>,
}

async fn request_collection(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<i64>,
    Query(choice): Query<CollectionRequest>,
) -> ApiResult<Json<Value>> {
    if let Some(library) = choice.library_id {
        if !crate::access::libraries_of(&state.db, &user)?.is_none_or(|a| a.contains(&library)) {
            return Err(ApiError::not_found("There is no such library."));
        }
        let library = state.catalog.library(library)?;
        if library.kind != "movie" {
            return Err(ApiError::bad_request(format!("{} is not a movie library.", library.name)));
        }
    }
    let (c, parts) = collection_parts(&state, &user, id).await?;
    let mine: Vec<i64> = state.lifecycle.requests(Some(user.id))?.into_iter().map(|r| r.title_id).collect();
    let (mut requested, mut skipped) = (0, 0);
    let mut stopped: Option<String> = None;
    for part in &parts {
        let on_its_way =
            part["state"].as_str().is_some_and(|s| !matches!(s, "not_on_disk" | "deleted" | "unavailable"));
        if on_its_way || part["titleId"].as_i64().is_some_and(|title| mine.contains(&title)) {
            skipped += 1;
            continue;
        }
        let Some(tmdb_id) = part["tmdbId"].as_i64() else { continue };
        // A part already in a library this person does not see is passed over.
        let title_id = match add_from_tmdb(&state, &user, tmdb_id, Some("movie"), choice.library_id).await {
            Ok(id) => id,
            Err(e) if e.code == "not_available" => {
                skipped += 1;
                continue;
            }
            Err(e) => return Err(e),
        };
        match state.lifecycle.request_title(user.id, user.is_admin(), title_id) {
            Ok(_) => requested += 1,
            // The person's limit of titles is reached: what was asked for so far stays.
            Err(error @ ar_lifecycle::LifecycleError::LimitReached(_)) => {
                stopped = Some(error.to_string());
                break;
            }
            Err(error) => return Err(error.into()),
        }
    }
    tracing::info!(collection = %c["name"], requested, by = %user.username, "collection requested");
    state.publish("titles", json!({}));
    state.publish("requests", json!({}));
    Ok(Json(json!({"requested": requested, "skipped": skipped, "stopped": stopped})))
}

/// A person, and the movies and series they are known for.
async fn person(State(state): State<AppState>, user: User, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let p = state.catalog.tmdb().person(id).await?;
    let mut seen = std::collections::HashSet::new();
    let mut credits: Vec<(f64, Value)> = Vec::new();
    for (list, role) in [("cast", "character"), ("crew", "job")] {
        for entry in p["combined_credits"][list].as_array().into_iter().flatten() {
            // Talk shows and award nights are not what somebody is known for.
            if entry["genre_ids"].as_array().is_some_and(|ids| ids.iter().any(|g| g == 10767 || g == 10763)) {
                continue;
            }
            let key = (entry["media_type"].as_str().unwrap_or_default().to_string(), entry["id"].as_i64().unwrap_or(0));
            if !seen.insert(key) {
                continue;
            }
            if let Some(mut card) = tmdb_card(&state, &user, entry, None)? {
                card["role"] = entry[role].clone();
                credits.push((entry["popularity"].as_f64().unwrap_or(0.0), card));
            }
        }
    }
    credits.sort_by(|a, b| b.0.total_cmp(&a.0));
    Ok(Json(json!({
        "id": p["id"],
        "name": p["name"],
        "biography": p["biography"],
        "profilePath": p["profile_path"],
        "birthday": p["birthday"],
        "deathday": p["deathday"],
        "placeOfBirth": p["place_of_birth"],
        "knownFor": p["known_for_department"],
        "credits": credits.into_iter().take(60).map(|(_, card)| card).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
struct TitlesQuery {
    kind: Option<String>,
}

async fn list_titles(
    State(state): State<AppState>,
    user: User,
    Query(query): Query<TitlesQuery>,
) -> ApiResult<Json<Value>> {
    let mut titles = state.catalog.titles(query.kind.as_deref())?;
    if let Some(allowed) = crate::access::libraries_of(&state.db, &user)? {
        titles.retain(|t| t.library_id.is_some_and(|l| allowed.contains(&l)));
    }
    if user.child.is_some() {
        let conn = state.db.read()?;
        let mut stmt = conn.prepare(&format!("SELECT t.id FROM title t WHERE {}", crate::access::age_sql(&user)))?;
        let fit: std::collections::HashSet<i64> = stmt.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
        titles.retain(|t| fit.contains(&t.id));
    }
    Ok(Json(json!({"titles": titles})))
}

/// Look through a library's folder for files that were there before AlphaReign. The work is a job;
/// the answer to `GET` is how the last look went.
async fn start_scan(State(state): State<AppState>, Admin(admin): Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let library = state.catalog.library(id)?;
    let job = state.jobs.enqueue("library_scan", json!({"libraryId": id}), 5)?;
    tracing::info!(library = %library.name, by = %admin.username, "looking for files that are already there");
    Ok(Json(json!({"jobId": job})))
}

async fn last_scan(State(state): State<AppState>, _admin: Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    use ar_db::rusqlite::OptionalExtension;
    type ScanRow = (String, Option<String>, Option<String>, Option<i64>);
    let row: Option<ScanRow> = state
        .db
        .read()?
        .query_row(
            "SELECT state, result, error, finished_at FROM job
             WHERE kind = 'library_scan' AND json_extract(payload, '$.libraryId') = ?1 ORDER BY id DESC LIMIT 1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    Ok(Json(match row {
        None => json!({"scan": null}),
        Some((job_state, result, error, finished_at)) => json!({"scan": {
            "state": job_state,
            "report": result.and_then(|raw| serde_json::from_str::<Value>(&raw).ok()),
            "error": error,
            "finishedAt": finished_at,
        }}),
    }))
}

/// Take a title out of the catalogue, with its files and everything AlphaReign knows about it.
async fn remove_title(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    // Stop its downloads first, and clear their folders while the rows that name them are still there.
    for download in state.lifecycle.open_downloads(id)? {
        if state.protocol_of(download)? == "torrent" {
            state.torrents.cancel(download).await?;
            state.torrents.remove(download).await;
        } else {
            state.usenet.cancel(download)?;
            state.usenet.remove_folder(download);
        }
    }
    // Torrents of this title that still seed are stopped too: their files are about to go.
    for download in state.lifecycle.seeding_downloads(id)? {
        state.torrents.remove(download).await;
    }
    let (name, freed) = state.lifecycle.remove_title(id, admin.id)?;
    tracing::info!(title = %name, freed, by = %admin.username, "title removed");
    for kind in ["titles", "requests", "downloads"] {
        state.publish(kind, json!({}));
    }
    Ok(Json(json!({"ok": true, "freedBytes": freed})))
}

async fn get_title(State(state): State<AppState>, user: User, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    if !crate::access::may_see_title(&state.db, &user, id)? {
        return Err(ApiError::not_found("The title was not found."));
    }
    let title = state.catalog.title(id)?;
    let downloading = title.items.iter().any(|i| i.state == "downloading");
    let mut title = serde_json::to_value(title).unwrap_or(Value::Null);
    // It came with the import from other apps, or some of its files did, and nothing is changed about them.
    title["handsOff"] = json!(match ar_db::hands_off::whole_title(&state.db, id)? {
        Some(_) => Some("title"),
        None => ar_db::hands_off::title(&state.db, id)?.map(|_| "files"),
    });
    // How far each download is. The list of downloads is the admin's; this much is for whoever sees
    // the title.
    if downloading {
        let downloads = crate::download_routes::current(&state)?;
        for item in title["items"].as_array_mut().into_iter().flatten() {
            if item["state"] != "downloading" {
                continue;
            }
            let share = downloads
                .iter()
                .find(|d| Some(d.item_id) == item["id"].as_i64() && d.total_bytes > 0)
                .map(|d| (d.done_bytes as f64 / d.total_bytes as f64).clamp(0.0, 1.0));
            item["progress"] = json!(share);
        }
    }
    Ok(Json(json!({"title": title})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AddTitle {
    tmdb_id: i64,
    /// `movie` (the default), `series` or `anime`.
    kind: Option<String>,
    /// Needed only when more than one library fits the kind.
    library_id: Option<i64>,
}

/// Put a movie, a series or an anime from TMDB in the catalogue and give its title id.
/// A title that is there already is left as it is. Nothing is requested. Only libraries the
/// person may see are used, and a title already in a library they may not see is refused.
pub(crate) async fn add_from_tmdb(
    state: &AppState,
    user: &User,
    tmdb_id: i64,
    kind: Option<&str>,
    library_id: Option<i64>,
) -> ApiResult<i64> {
    let kind = kind.unwrap_or("movie");
    // Anime is a series that goes in an anime library.
    if !matches!(kind, "movie" | "series" | "anime") {
        return Err(ApiError::bad_request("Choose a movie, a series or an anime."));
    }
    let allowed = crate::access::libraries_of(&state.db, user)?;
    let open = |id: i64| allowed.as_ref().is_none_or(|a| a.contains(&id));
    let library_id = match library_id {
        Some(id) if open(id) => id,
        Some(_) => return Err(ApiError::not_found("There is no such library.")),
        // No library named: the default one of the kind, else the first of the kind this person sees.
        None => match state.catalog.default_library(kind)? {
            Some(library) if open(library.id) => library.id,
            _ => match state.catalog.libraries()?.into_iter().find(|l| l.kind == kind && open(l.id)) {
                Some(library) => library.id,
                None => {
                    return Err(ApiError::conflict(format!(
                        "There is no {kind} library for you yet. An admin can add one or give you one in Settings."
                    )));
                }
            },
        },
    };
    let id = if kind == "series" || kind == "anime" {
        state.catalog.add_series(tmdb_id, library_id).await?.id
    } else {
        state.catalog.add_movie(tmdb_id, library_id).await?.id
    };
    // Already in the catalogue, in a library this person does not see.
    if !crate::access::may_see_title(&state.db, user, id)? {
        return Err(ApiError::new(
            axum::http::StatusCode::FORBIDDEN,
            "not_available",
            "This title is not available to you. Ask an admin.",
        ));
    }
    Ok(id)
}

/// Artists at MusicBrainz. Each result says whether the artist is already in the catalogue.
pub(crate) async fn artists(state: &AppState, user: &User, query: &str) -> ApiResult<Vec<Value>> {
    let found = state.catalog.musicbrainz().search_artists(query).await?;
    let mut results = Vec::with_capacity(found.len());
    for artist in found {
        let title_id = state.catalog.title_id_for("musicbrainz_artist", &artist.id)?;
        let title_id = match title_id {
            Some(id) if !crate::access::may_see_title(&state.db, user, id)? => None,
            other => other,
        };
        // What tells artists of the same name apart, then what and where they are.
        let overview = [artist.disambiguation.clone(), artist.kind.clone(), artist.country.clone()]
            .into_iter()
            .flatten()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        results.push(json!({
            "kind": "music",
            "mbid": artist.id,
            "name": artist.name,
            "year": artist.year(),
            "overview": overview,
            "posterPath": null,
            "rating": null,
            "titleId": title_id,
            "state": null,
        }));
    }
    Ok(results)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AddArtist {
    mbid: String,
    library_id: Option<i64>,
}

/// Put an artist and the artist's albums in the catalogue. Nothing is downloaded: albums are
/// requested one by one on the artist's page. Calling it again brings the album list up to date.
async fn add_artist(State(state): State<AppState>, user: User, Json(body): Json<AddArtist>) -> ApiResult<Json<Value>> {
    if body.mbid.len() != 36 || !body.mbid.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        return Err(ApiError::bad_request("That is not a MusicBrainz artist id."));
    }
    let library_id = match body.library_id {
        Some(id) => id,
        None => match state.catalog.default_library("music")? {
            Some(library) => library.id,
            None => {
                return Err(ApiError::conflict("There is no music library yet. An admin must add one in Settings."));
            }
        },
    };
    crate::access::ensure_library(&state.db, &user, library_id)?;
    let title = state.catalog.add_artist(&body.mbid, library_id).await?;
    crate::access::ensure_title(&state.db, &user, title.id)?;
    state.publish("titles", json!({"id": title.id}));
    Ok(Json(json!({"title": title})))
}

/// Add a title to the catalogue without requesting a download, so that its settings can be
/// changed before anything is searched for.
async fn add_title(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Json(body): Json<AddTitle>,
) -> ApiResult<Json<Value>> {
    let id = add_from_tmdb(&state, &admin, body.tmdb_id, body.kind.as_deref(), body.library_id).await?;
    let title = state.catalog.title(id)?;
    tracing::info!(title = %title.name, by = %admin.username, "title added without a request");
    state.publish("titles", json!({"id": id}));
    Ok(Json(json!({"title": title})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MoveTitle {
    library_id: i64,
}

/// Move a title and its files to another library of a kind that fits.
async fn move_title(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(body): Json<MoveTitle>,
) -> ApiResult<Json<Value>> {
    // Renaming is quick, but a file on another disk is copied: that must not hold up the server.
    let importer = crate::file_import_routes::importer(&state);
    let moved = tokio::task::spawn_blocking(move || importer.move_title(id, body.library_id, admin.id))
        .await
        .map_err(|e| ApiError::bad_request(format!("The move did not finish: {e}")))??;
    let title = state.catalog.title(id)?;
    let title_item_ids: std::collections::HashSet<i64> = title.items.iter().map(|i| i.id).collect();
    for s in state.streaming.sessions() {
        if title_item_ids.contains(&s.item_id) {
            let keep = match crate::profiles::person_by_id(&state.db, s.user_id)? {
                Some(viewer) => crate::access::may_see_title(&state.db, &viewer, id)?,
                None => false,
            };
            if !keep {
                state.streaming.end(&s.session_id);
                tracing::info!(
                    user = s.user_id,
                    session = %s.session_id,
                    title = id,
                    "a stream ended: the title moved to a library the user may not see"
                );
            }
        }
    }
    // Whoever may not see it there cannot see or take back their request either: it ends.
    for request in state.lifecycle.requests(None)?.into_iter().filter(|r| r.title_id == id) {
        let keep = match crate::profiles::person_by_id(&state.db, request.user_id)? {
            Some(user) => crate::access::may_see_title(&state.db, &user, id)?,
            None => true,
        };
        if !keep {
            state.lifecycle.cancel_request(request.user_id, true, request.id)?;
            state.publish("requests", json!({"id": request.id}));
        }
    }
    tracing::info!(title = %title.name, library = body.library_id, moved, by = %admin.username, "title moved to another library");
    state.publish("titles", json!({"id": id}));
    state.publish("libraries", json!({}));
    Ok(Json(json!({"title": title, "moved": moved})))
}

/// Make a library the one that requests of its kind go to when no library is named.
async fn set_default_library(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let library = state.catalog.set_default_library(id)?;
    tracing::info!(library = %library.name, by = %admin.username, "library made the default of its kind");
    state.publish("libraries", json!({"id": id}));
    Ok(Json(json!({"library": library})))
}

#[derive(Deserialize)]
struct TitleRetention {
    /// `keep`, `jit`, or null for what the title's library does.
    retention: Option<String>,
}

/// Choose for one title whether its files are kept, whatever its library does.
async fn set_title_retention(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(body): Json<TitleRetention>,
) -> ApiResult<Json<Value>> {
    state.catalog.set_title_retention(id, body.retention.as_deref())?;
    tracing::info!(title = id, retention = ?body.retention, by = %admin.username, "retention of a title changed");
    // What the requests on the title ask for changes with it: with Keep, every episode that
    // was not watched. That starts now and does not wait for the next regular look.
    state.lifecycle.top_up_all(Some(id))?;
    state.publish("titles", json!({"id": id}));
    Ok(Json(json!({"title": state.catalog.title(id)?})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TitleQualityProfile {
    /// `null` follows the library's profile again.
    quality_profile_id: Option<i64>,
}

/// Give a title its own quality profile, or let it follow its library's again. Files on disk
/// stay; the title's files are looked at first by the next search for upgrades.
async fn set_title_quality_profile(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(body): Json<TitleQualityProfile>,
) -> ApiResult<Json<Value>> {
    state.catalog.set_title_quality_profile(id, body.quality_profile_id)?;
    tracing::info!(title = id, profile = ?body.quality_profile_id, by = %admin.username, "quality profile of a title changed");
    state.db.write().execute("UPDATE item SET upgrade_checked_at = NULL WHERE title_id = ?1", [id])?;
    state.jobs.enqueue("upgrade_search", json!({}), 5)?;
    state.publish("titles", json!({"id": id}));
    Ok(Json(json!({"title": state.catalog.title(id)?})))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct FileRemoval {
    /// Only the episodes of this season. Absent means the whole title.
    season: Option<i64>,
    /// Look for another release at once.
    search_again: bool,
    /// Put the release the file came from on the blocklist.
    block: bool,
}

/// Remove the file of one movie or episode by hand.
async fn delete_item_file(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    axum::extract::Query(options): axum::extract::Query<FileRemoval>,
) -> ApiResult<Json<Value>> {
    let freed = state.lifecycle.remove_file(id, admin.id, options.search_again, options.block)?;
    tracing::info!(item = id, search_again = options.search_again, block = options.block, by = %admin.username, "file removed by hand");
    state.publish("titles", json!({}));
    Ok(Json(json!({"ok": true, "freedBytes": freed})))
}

/// The items of a title, or of one season of it, in one of the given states.
fn items_in(state: &AppState, title_id: i64, season: Option<i64>, states: &[&str]) -> ApiResult<Vec<i64>> {
    let title = state.catalog.title(title_id)?;
    let today = ar_catalog::today();
    Ok(title
        .items
        .iter()
        .filter(|item| season.is_none_or(|season| item.season_number == Some(season)))
        .filter(|item| states.contains(&item.state.as_str()))
        // An episode that has not aired has nothing to search for. An album is asked for on its own.
        .filter(|item| item.kind != "album" && item.has_aired(&today))
        .map(|item| item.id)
        .collect())
}

/// Remove every file of a title, or of one season of it, by hand.
async fn delete_title_files(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(options): Json<FileRemoval>,
) -> ApiResult<Json<Value>> {
    let (mut files, mut freed) = (0usize, 0u64);
    for item_id in items_in(&state, id, options.season, &["on_disk", "watched"])? {
        freed += state.lifecycle.remove_file(item_id, admin.id, options.search_again, options.block)?;
        files += 1;
    }
    tracing::info!(title = id, season = ?options.season, files, by = %admin.username, "files removed by hand");
    state.publish("titles", json!({"id": id}));
    Ok(Json(json!({"ok": true, "files": files, "freedBytes": freed})))
}

#[derive(Deserialize, Default)]
struct SearchScope {
    /// Only the episodes of this season. Absent means the whole title.
    season: Option<i64>,
}

/// Search now for everything of a title, or of one season, that has aired and has no file.
async fn search_title(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(scope): Json<SearchScope>,
) -> ApiResult<Json<Value>> {
    let mut items = items_in(&state, id, scope.season, &["not_on_disk", "deleted", "unavailable", "wanted"])?;
    // Specials are searched for only when their own season is asked for.
    if scope.season.is_none() {
        let title = state.catalog.title(id)?;
        items.retain(|item| !title.items.iter().any(|i| i.id == *item && i.season_number == Some(0)));
    }
    let started = state.lifecycle.search_items(&items)?;
    tracing::info!(title = id, season = ?scope.season, started, by = %admin.username, "search started by hand");
    state.publish("titles", json!({"id": id}));
    Ok(Json(json!({"ok": true, "searching": started})))
}

#[derive(Deserialize)]
struct LibraryListQuery {
    /// `default`: the server's order (for the admin's sorting), not the person's own.
    order: Option<String>,
}

async fn list_libraries(
    State(state): State<AppState>,
    user: User,
    Query(q): Query<LibraryListQuery>,
) -> ApiResult<Json<Value>> {
    let mut libraries = state.catalog.libraries()?;
    if let Some(allowed) = crate::access::libraries_of(&state.db, &user)? {
        libraries.retain(|l| allowed.contains(&l.id));
    }
    // In the person's own order, when they set one; else the server's (the admin's default).
    if q.order.as_deref() != Some("default") {
        let order = crate::access::library_order(&state.db, user.id)?;
        crate::access::sort_by_library_order(&order, &mut libraries, |l| l.id);
    }
    // Per person: whether the library is part of "All libraries" and the home, or only opens on its own.
    let hidden = crate::access::hidden_libraries(&state.db, user.id)?;
    let libraries: Vec<Value> = libraries
        .into_iter()
        .map(|l| {
            let shown = !hidden.contains(&l.id);
            let mut v = serde_json::to_value(l).unwrap_or(Value::Null);
            v["shownInAll"] = json!(shown);
            v
        })
        .collect();
    Ok(Json(json!({"libraries": libraries})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NewLibrary {
    name: String,
    kind: String,
    #[serde(default = "keep")]
    retention: String,
    quality_profile_id: i64,
    /// The folder and the other things that can be chosen when a library is made.
    #[serde(flatten)]
    options: ar_catalog::LibraryOptions,
}

fn keep() -> String {
    "keep".into()
}

async fn create_library(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Json(body): Json<NewLibrary>,
) -> ApiResult<Json<Value>> {
    let library = state.catalog.create_library_with(
        &body.name,
        &body.kind,
        &body.retention,
        body.quality_profile_id,
        &body.options,
    )?;
    tracing::info!(library = %library.name, by = %admin.username, "library created");
    state.publish("libraries", json!({"id": library.id}));
    Ok(Json(json!({"library": library})))
}

/// What the type settings of each kind of library may be, for an app that draws them.
async fn type_settings(Admin(_): Admin) -> Json<Value> {
    let kinds = ["movie", "series", "anime", "music"];
    let all: serde_json::Map<String, Value> =
        kinds.iter().map(|kind| (kind.to_string(), json!(ar_catalog::type_fields::fields(kind)))).collect();
    Json(json!({"typeSettings": all}))
}

/// Save the settings only this type of library has: an anime library's dual audio, AniDB and
/// absolute numbers, a movie library's wait after release, a music library's album kinds.
async fn set_type_settings(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(body): Json<ar_catalog::TypeSettings>,
) -> ApiResult<Json<Value>> {
    let library = state.catalog.set_type_settings(id, &body)?;
    tracing::info!(library = %library.name, by = %admin.username, "type settings of a library changed");
    state.publish("libraries", json!({"id": id}));
    Ok(Json(json!({"library": library})))
}

#[derive(Deserialize)]
struct LibraryName {
    name: String,
}

/// Give a library another name. Its folder is not renamed.
async fn rename_library(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(body): Json<LibraryName>,
) -> ApiResult<Json<Value>> {
    let library = state.catalog.rename_library(id, &body.name)?;
    tracing::info!(library = %library.name, by = %admin.username, "library renamed");
    state.publish("libraries", json!({"id": id}));
    Ok(Json(json!({"library": library})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LibraryUpdate {
    retention: String,
    keep_ahead: Option<i64>,
    quality_profile_id: i64,
}

async fn update_library(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(body): Json<LibraryUpdate>,
) -> ApiResult<Json<Value>> {
    let library = state.catalog.update_library(id, &body.retention, body.keep_ahead, body.quality_profile_id)?;
    tracing::info!(library = %library.name, retention = %library.retention, by = %admin.username, "library changed");
    state.publish("libraries", json!({"id": id}));
    Ok(Json(json!({"library": library})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReleasePreferences {
    preferences: Vec<String>,
    #[serde(default)]
    required: Vec<String>,
    #[serde(default)]
    same_group: bool,
    /// Words a release must not have. Left out, the saved list stays.
    #[serde(default)]
    forbidden: Option<Vec<String>>,
}

/// What one title prefers and requires of a release. A search under way keeps its old lists;
/// the next one uses the new.
async fn set_title_preferences(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(body): Json<ReleasePreferences>,
) -> ApiResult<Json<Value>> {
    state.catalog.set_title_preferences(id, &body.preferences, &body.required)?;
    if let Some(forbidden) = &body.forbidden {
        state.catalog.set_forbidden(true, id, forbidden)?;
    }
    tracing::info!(title = id, by = %admin.username, "release preferences of a title changed");
    state.publish("titles", json!({"id": id}));
    Ok(Json(json!({"title": state.catalog.title(id)?})))
}

async fn set_release_preferences(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(body): Json<ReleasePreferences>,
) -> ApiResult<Json<Value>> {
    if let Some(forbidden) = &body.forbidden {
        state.catalog.set_forbidden(false, id, forbidden)?;
    }
    let library = state.catalog.set_release_preferences(id, &body.preferences, &body.required, body.same_group)?;
    tracing::info!(library = %library.name, by = %admin.username, "release preferences changed");
    state.publish("libraries", json!({"id": id}));
    Ok(Json(json!({"library": library})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LibraryIndexers {
    indexers: Vec<i64>,
    #[serde(default)]
    indexers_only: bool,
}

async fn set_library_indexers(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(body): Json<LibraryIndexers>,
) -> ApiResult<Json<Value>> {
    let library = state.catalog.set_library_indexers(id, &body.indexers, body.indexers_only)?;
    tracing::info!(library = %library.name, by = %admin.username, "indexers of a library changed");
    state.publish("libraries", json!({"id": id}));
    Ok(Json(json!({"library": library})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SeasonFolders {
    season_folders: bool,
}

async fn set_season_folders(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(body): Json<SeasonFolders>,
) -> ApiResult<Json<Value>> {
    let library = state.catalog.set_season_folders(id, body.season_folders)?;
    tracing::info!(library = %library.name, season_folders = body.season_folders, by = %admin.username, "library changed");
    state.publish("libraries", json!({"id": id}));
    Ok(Json(json!({"library": library})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BySeason {
    by_season: bool,
}

async fn set_by_season(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(body): Json<BySeason>,
) -> ApiResult<Json<Value>> {
    let library = state.catalog.set_by_season(id, body.by_season)?;
    tracing::info!(library = %library.name, by_season = body.by_season, by = %admin.username, "library changed");
    // What each request is owed changes with the mode.
    state.lifecycle.top_up_all(None)?;
    state.publish("libraries", json!({"id": id}));
    state.publish("titles", json!({}));
    Ok(Json(json!({"library": library})))
}

#[derive(Deserialize)]
struct ConversionBody {
    /// Null turns conversion off.
    convert: Option<ar_catalog::Conversion>,
}

async fn set_conversion(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(body): Json<ConversionBody>,
) -> ApiResult<Json<Value>> {
    // Conversion profiles took its place: a library that has it keeps it, and may change it or switch it off.
    if body.convert.is_some() && state.catalog.library(id)?.convert.is_none() {
        return Err(ApiError::bad_request("This way of converting is not offered any more. Use a conversion profile."));
    }
    let library = state.catalog.set_conversion(id, body.convert.as_ref())?;
    tracing::info!(library = %library.name, on = library.convert.is_some(), by = %admin.username, "conversion of a library changed");
    state.publish("libraries", json!({"id": id}));
    Ok(Json(json!({"library": library})))
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct DeleteLibrary {
    /// Take the titles of the library out of the catalogue with it. Their files stay on disk.
    with_titles: bool,
}

/// Remove a library. One that holds titles goes only with `withTitles`: the titles leave the
/// catalogue, their downloads stop, and the files that are in the folder stay there.
async fn delete_library(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Query(query): Query<DeleteLibrary>,
) -> ApiResult<Json<Value>> {
    let mut titles = 0;
    if query.with_titles {
        for title in state.lifecycle.titles_of_library(id)? {
            for download in state.lifecycle.open_downloads(title)? {
                if state.protocol_of(download)? == "torrent" {
                    state.torrents.cancel(download).await?;
                    state.torrents.remove(download).await;
                } else {
                    state.usenet.cancel(download)?;
                    state.usenet.remove_folder(download);
                }
            }
            for download in state.lifecycle.seeding_downloads(title)? {
                state.torrents.remove(download).await;
            }
        }
        titles = state.lifecycle.forget_library_titles(id, admin.id)?;
        state.publish("titles", json!({}));
    }
    state.catalog.delete_library(id)?;
    tracing::info!(library = id, titles, by = %admin.username, "library removed");
    state.publish("libraries", json!({"id": id}));
    Ok(Json(json!({"ok": true})))
}

async fn quality_profiles(State(state): State<AppState>, _user: User) -> ApiResult<Json<Value>> {
    Ok(Json(json!({
        "qualityProfiles": state.catalog.quality_profiles()?,
        "qualities": ar_catalog::KNOWN_QUALITIES,
    })))
}

async fn create_profile(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Json(body): Json<ar_catalog::QualityProfileInput>,
) -> ApiResult<Json<Value>> {
    let profile = state.catalog.save_quality_profile(None, &body)?;
    tracing::info!(profile = %profile.name, by = %admin.username, "quality profile created");
    state.publish("quality-profiles", json!({"id": profile.id}));
    Ok(Json(json!({"qualityProfile": profile})))
}

async fn update_profile(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
    Json(body): Json<ar_catalog::QualityProfileInput>,
) -> ApiResult<Json<Value>> {
    let profile = state.catalog.save_quality_profile(Some(id), &body)?;
    tracing::info!(profile = %profile.name, by = %admin.username, "quality profile changed");
    state.publish("quality-profiles", json!({"id": id}));
    Ok(Json(json!({"qualityProfile": profile})))
}

async fn delete_profile(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    state.catalog.delete_quality_profile(id)?;
    tracing::info!(profile = id, by = %admin.username, "quality profile removed");
    state.publish("quality-profiles", json!({"id": id}));
    Ok(Json(json!({"ok": true})))
}

/// Posters and backdrops, served from AlphaReign's cache.
async fn image(
    State(state): State<AppState>,
    _user: User,
    Path((size, file)): Path<(String, String)>,
) -> ApiResult<Response> {
    // The picture of a series that AniDB alone knows is at AniDB, in one size, cached locally.
    if let Some(name) = file.strip_prefix("anidb-") {
        let fine =
            !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-');
        if !fine || name.contains("..") {
            return Err(ApiError::bad_request("That is not the name of a picture."));
        }
        let content_type = if name.ends_with(".png") { "image/png" } else { "image/jpeg" };
        let cache_dir = state.data_dir.join("cache").join("images").join("anidb");
        let cached = cache_dir.join(name);
        if let Ok(bytes) = tokio::fs::read(&cached).await {
            return Ok((
                [(header::CONTENT_TYPE, content_type), (header::CACHE_CONTROL, "private, max-age=604800")],
                bytes,
            )
                .into_response());
        }
        static ANIDB_IMAGES: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
        let client = ANIDB_IMAGES.get_or_init(|| {
            reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(15))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new())
        });
        let mut answer = client
            .get(format!("https://cdn.anidb.net/images/main/{name}"))
            .send()
            .await
            .and_then(|answer| answer.error_for_status())
            .map_err(|e| ApiError::new(axum::http::StatusCode::BAD_GATEWAY, "upstream", e.without_url().to_string()))?;
        const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;
        if answer.content_length().is_some_and(|len| len > MAX_IMAGE_BYTES as u64) {
            return Err(ApiError::new(axum::http::StatusCode::BAD_GATEWAY, "upstream", "The picture is too large."));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = answer
            .chunk()
            .await
            .map_err(|e| ApiError::new(axum::http::StatusCode::BAD_GATEWAY, "upstream", e.without_url().to_string()))?
        {
            if bytes.len().saturating_add(chunk.len()) > MAX_IMAGE_BYTES {
                return Err(ApiError::new(
                    axum::http::StatusCode::BAD_GATEWAY,
                    "upstream",
                    "The picture is too large.",
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        if tokio::fs::create_dir_all(&cache_dir).await.is_ok() {
            let tmp = cache_dir.join(format!(".{name}.tmp"));
            if tokio::fs::write(&tmp, &bytes).await.is_ok() {
                let _ = tokio::fs::rename(&tmp, &cached).await;
            }
        }
        return Ok(([(header::CONTENT_TYPE, content_type), (header::CACHE_CONTROL, "private, max-age=604800")], bytes)
            .into_response());
    }
    let (bytes, content_type) = state.catalog.tmdb().image(&size, &file).await?;
    Ok(([(header::CONTENT_TYPE, content_type), (header::CACHE_CONTROL, "private, max-age=604800")], bytes)
        .into_response())
}

#[derive(Deserialize)]
struct LibraryOrder {
    /// Library ids, first to last.
    ids: Vec<i64>,
}

/// The server's default order of the libraries (an admin drags them in Settings, Libraries).
async fn set_library_order(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Json(body): Json<LibraryOrder>,
) -> ApiResult<Json<Value>> {
    {
        let conn = state.db.write();
        conn.execute("UPDATE library SET position = NULL", [])?;
        for (n, id) in body.ids.iter().enumerate() {
            conn.execute("UPDATE library SET position = ?1 WHERE id = ?2", ar_db::rusqlite::params![n as i64, id])?;
        }
    }
    tracing::info!(by = %admin.username, "library order changed");
    state.publish("libraries", json!({}));
    Ok(Json(json!({"libraries": state.catalog.libraries()?})))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up TMDB list of `pages` pages of 20; each title whose id is in `owned` is in a library.
    async fn fill(start: u32, hide: bool, pages: u32, owned: &[i64]) -> (Filled, Vec<u32>) {
        fill_keeping(start, hide, pages, owned, &[]).await
    }

    async fn fill_keeping(start: u32, hide: bool, pages: u32, owned: &[i64], keep: &[i64]) -> (Filled, Vec<u32>) {
        let read_pages = std::cell::RefCell::new(Vec::new());
        let filled = fill_page(
            start,
            hide,
            keep,
            |page| {
                read_pages.borrow_mut().push(page);
                let first = i64::from(page - 1) * 20 + 1;
                async move { Ok(((first..first + 20).map(|id| json!({"id": id})).collect(), pages)) }
            },
            |entry| {
                let id = entry["id"].as_i64().unwrap();
                Ok(Some(json!({"tmdbId": id, "titleId": owned.contains(&id).then_some(id + 1000)})))
            },
        )
        .await
        .unwrap();
        (filled, read_pages.into_inner())
    }

    #[tokio::test]
    async fn titles_already_in_a_library_are_left_out_and_the_page_is_filled_from_the_next() {
        // Five of the first twenty are in a library: the next page fills up the gap.
        let (filled, read) = fill(1, true, 10, &[2, 5, 7, 11, 19]).await;
        assert_eq!(read, [1, 2]);
        assert_eq!(filled.hidden, 5);
        assert_eq!(filled.results.len(), 35);
        assert!(filled.results.iter().all(|card| card["titleId"].is_null()));
        assert_eq!((filled.page, filled.pages), (2, 10));

        // Shown: all twenty, five of them with their title.
        let (filled, read) = fill(1, false, 10, &[2, 5, 7, 11, 19]).await;
        assert_eq!(read, [1]);
        assert_eq!((filled.results.len(), filled.hidden), (20, 0));
        assert_eq!(filled.results.iter().filter(|card| !card["titleId"].is_null()).count(), 5);
    }

    #[tokio::test]
    async fn a_title_added_during_the_visit_stays_in_the_list() {
        let (filled, read) = fill_keeping(1, true, 10, &[2, 5], &[5]).await;
        assert_eq!(read, [1, 2]);
        assert_eq!(filled.hidden, 1);
        let card = filled.results.iter().find(|card| card["tmdbId"] == 5).expect("the added title is still there");
        assert_eq!(card["titleId"], 1005);
    }

    #[tokio::test]
    async fn a_page_whose_titles_are_all_in_a_library_is_not_empty_while_the_list_goes_on() {
        let owned: Vec<i64> = (1..=60).collect();
        let (filled, read) = fill(1, true, 10, &owned).await;
        assert_eq!(read, [1, 2, 3, 4]);
        assert_eq!((filled.results.len(), filled.hidden, filled.page), (20, 60, 4));

        // At most four more pages are read for one request; the next request goes on from there.
        let owned: Vec<i64> = (1..=200).collect();
        let (filled, read) = fill(1, true, 10, &owned).await;
        assert_eq!(read, [1, 2, 3, 4, 5]);
        assert!(filled.results.is_empty());
        assert_eq!(filled.page, 5);

        // The list ends: nothing more is read.
        let (filled, read) = fill(1, true, 2, &owned).await;
        assert_eq!(read, [1, 2]);
        assert_eq!((filled.page, filled.pages), (2, 2));
    }
}
