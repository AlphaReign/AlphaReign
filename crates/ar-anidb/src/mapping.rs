//! Where an AniDB anime sits in a series as TVDB and TMDB count it.
//!
//! AniDB lists each run of a show as an anime of its own, with episodes counted from 1.
//! The series databases list one show with seasons. The community list "anime-lists" says,
//! for each AniDB anime, which TVDB series it belongs to, which season, and how far the
//! episode numbers are shifted. AlphaReign downloads that list; it is not part of AlphaReign.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const LIST_URL: &str = "https://raw.githubusercontent.com/Anime-Lists/anime-lists/master/anime-list.xml";
/// The list changes a few times a week; a copy a week old is good enough.
const MAX_AGE: Duration = Duration::from_secs(7 * 86_400);

/// The season of the series an anime's episodes are in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Season {
    /// A numbered season. Season 0 holds specials.
    Number(i64),
    /// The series counts its episodes from the first one, with no seasons.
    FromFirst,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub tvdb_id: String,
    pub season: Season,
    /// Added to the AniDB episode number to get the number in the season.
    pub offset: i64,
}

#[derive(Debug, Clone, Default)]
pub struct AnimeList {
    places: HashMap<i64, Place>,
}

impl AnimeList {
    /// Read the list from its XML text. Entries without a TVDB series are left out.
    pub fn parse(xml: &str) -> Self {
        let mut places = HashMap::new();
        for tag in xml.split("<anime ").skip(1) {
            let Some(tag) = tag.split('>').next() else { continue };
            let attribute = |name: &str| {
                let start = tag.find(&format!("{name}=\""))? + name.len() + 2;
                let end = tag[start..].find('"')? + start;
                Some(&tag[start..end])
            };
            let (Some(aid), Some(tvdb)) =
                (attribute("anidbid").and_then(|v| v.parse::<i64>().ok()), attribute("tvdbid"))
            else {
                continue;
            };
            // "movie", "OVA", "hentai" and the like stand where there is no series.
            if tvdb.is_empty() || !tvdb.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            let season = match attribute("defaulttvdbseason") {
                Some("a") => Season::FromFirst,
                Some(number) => match number.parse() {
                    Ok(number) => Season::Number(number),
                    Err(_) => continue,
                },
                None => continue,
            };
            let offset = attribute("episodeoffset").and_then(|v| v.parse().ok()).unwrap_or(0);
            places.insert(aid, Place { tvdb_id: tvdb.to_string(), season, offset });
        }
        Self { places }
    }

    pub fn place(&self, aid: i64) -> Option<&Place> {
        self.places.get(&aid)
    }

    pub fn len(&self) -> usize {
        self.places.len()
    }

    pub fn is_empty(&self) -> bool {
        self.places.is_empty()
    }

    /// The list from the copy in `cache_dir`, downloaded first when there is none or it is old.
    /// An old copy is used when the download fails.
    pub async fn load(cache_dir: &Path) -> Result<Self, String> {
        type Cached = Option<(PathBuf, Option<SystemTime>, AnimeList)>;
        static CACHED: std::sync::LazyLock<std::sync::Mutex<Cached>> =
            std::sync::LazyLock::new(|| std::sync::Mutex::new(None));

        let file: PathBuf = cache_dir.join("anime-list.xml");
        let modified = std::fs::metadata(&file).and_then(|m| m.modified()).ok();
        let age = modified.and_then(|at| SystemTime::now().duration_since(at).ok());
        if age.is_some_and(|age| age <= MAX_AGE)
            && let Some((cached_file, cached_mtime, list)) = CACHED.lock().unwrap_or_else(|p| p.into_inner()).as_ref()
            && *cached_file == file
            && *cached_mtime == modified
            && !list.is_empty()
        {
            return Ok(list.clone());
        }
        if age.is_none_or(|age| age > MAX_AGE) {
            match download().await {
                Ok(text) => {
                    std::fs::create_dir_all(cache_dir).map_err(|e| e.to_string())?;
                    std::fs::write(&file, &text).map_err(|e| e.to_string())?;
                    let parsed = Self::parse(&text);
                    let mtime = std::fs::metadata(&file).and_then(|m| m.modified()).ok();
                    *CACHED.lock().unwrap_or_else(|p| p.into_inner()) = Some((file, mtime, parsed.clone()));
                    return Ok(parsed);
                }
                Err(error) if age.is_some() => {
                    tracing::warn!(%error, "the anime list could not be refreshed; the old copy is used")
                }
                Err(error) => return Err(format!("the anime list could not be downloaded: {error}")),
            }
        }
        let parsed = std::fs::read_to_string(&file).map(|text| Self::parse(&text)).map_err(|e| e.to_string())?;
        let mtime = std::fs::metadata(&file).and_then(|m| m.modified()).ok();
        *CACHED.lock().unwrap_or_else(|p| p.into_inner()) = Some((file, mtime, parsed.clone()));
        Ok(parsed)
    }
}

async fn download() -> Result<String, String> {
    let client = reqwest::Client::builder()
        .user_agent(concat!("AlphaReign/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| e.to_string())?;
    let response = client.get(LIST_URL).send().await.map_err(|e| e.without_url().to_string())?;
    if !response.status().is_success() {
        return Err(format!("the server answered {}", response.status()));
    }
    response.text().await.map_err(|e| e.without_url().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_gives_series_season_and_shift() {
        let list = AnimeList::parse(
            r#"<?xml version="1.0"?><anime-list>
  <anime anidbid="1" tvdbid="76885" defaulttvdbseason="1" episodeoffset="" tmdbid="" imdbid="">
    <name>Seikai no Monshou</name>
  </anime>
  <anime anidbid="4" tvdbid="76885" defaulttvdbseason="2" episodeoffset="13">
    <name>Seikai no Senki</name>
  </anime>
  <anime anidbid="69" tvdbid="81797" defaulttvdbseason="a" episodeoffset="">
    <name>One Piece</name>
  </anime>
  <anime anidbid="7" tvdbid="movie" defaulttvdbseason="1" tmdbid="123"><name>A film</name></anime>
  <anime anidbid="8" tvdbid="" defaulttvdbseason="1"><name>Unknown</name></anime>
</anime-list>"#,
        );
        assert_eq!(list.len(), 3);
        assert_eq!(list.place(1), Some(&Place { tvdb_id: "76885".into(), season: Season::Number(1), offset: 0 }));
        assert_eq!(list.place(4).map(|p| (p.season, p.offset)), Some((Season::Number(2), 13)));
        assert_eq!(list.place(69).map(|p| p.season), Some(Season::FromFirst));
        assert_eq!(list.place(7), None);
        assert_eq!(list.place(8), None);
    }
}
