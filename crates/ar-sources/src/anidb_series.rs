//! A series that AniDB alone knows: an anime with no entry at TVDB or TMDB. Its details and
//! its episodes are read from AniDB, one question every four seconds.

use ar_anidb::AniDb;
use ar_catalog::{AnidbEpisode, AnidbSeries, Catalog};

/// The most episodes that are asked for. One Piece has more; it is at TVDB.
const MOST_EPISODES: i64 = 400;

/// Read an anime from AniDB with its names and its normal episodes. `None` when AniDB does
/// not know it. The error says why AniDB could not be asked.
pub async fn fetch(anidb: &AniDb, aid: i64) -> Result<Option<AnidbSeries>, String> {
    let Some(info) = anidb.anime(aid).await.map_err(|e| e.to_string())? else { return Ok(None) };
    let names = anidb.anime_names(aid).await.map_err(|e| e.to_string())?;
    let mut episodes = Vec::new();
    // An anime that still runs may not say how many episodes it has: ask until one is missing.
    let last = if info.episodes > 0 { info.episodes.min(MOST_EPISODES) } else { MOST_EPISODES };
    for number in 1..=last {
        match anidb.episode(aid, number).await.map_err(|e| e.to_string())? {
            Some(episode) => episodes.push(AnidbEpisode {
                number: episode.number,
                name: episode.name,
                minutes: episode.minutes,
                aired_at: episode.aired_at,
            }),
            None => break,
        }
    }
    Ok(Some(AnidbSeries {
        aid,
        year: info.year,
        romaji: info.romaji,
        english: info.english,
        aired_at: info.aired_at,
        ended_at: info.ended_at,
        picture: info.picture,
        names,
        episodes,
    }))
}

/// Fetch a series that is in the catalogue again from AniDB. Returns how many episodes are new.
pub async fn refresh(catalog: &Catalog, anidb: &AniDb, title_id: i64, aid: i64) -> Result<usize, String> {
    let title = catalog.title(title_id).map_err(|e| e.to_string())?;
    let library = title.library_id.ok_or_else(|| format!("{} is not in a library", title.name))?;
    let before = title.items.len();
    let Some(series) = fetch(anidb, aid).await? else {
        return Err(format!("AniDB does not know anime {aid} any more"));
    };
    catalog.upsert_anidb_series(&series, library).map_err(|e| e.to_string())?;
    Ok(catalog.title(title_id).map_err(|e| e.to_string())?.items.len().saturating_sub(before))
}
