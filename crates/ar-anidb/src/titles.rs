//! The names of every anime at AniDB, to search by name. AniDB's own API cannot search: it
//! gives a file with all names once a day, and the search is done here.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

/// AniDB allows the file to be fetched once a day.
const MAX_AGE: Duration = Duration::from_secs(24 * 3600);
const TITLES_URL: &str = "https://anidb.net/api/anime-titles.xml.gz";

/// One anime of the list.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnimeTitle {
    pub aid: i64,
    /// The main name, in Latin letters.
    pub name: String,
    /// The official English name, when it has one that differs.
    pub english: Option<String>,
    /// Every name, in lower case with other characters as spaces, to search in.
    #[serde(skip)]
    plain: Vec<String>,
}

#[derive(Debug, Default)]
pub struct AnimeTitles {
    entries: Vec<AnimeTitle>,
}

/// Letters and digits in lower case, every run of other characters as one space.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if !out.ends_with(' ') && !out.is_empty() {
            out.push(' ');
        }
    }
    out.trim_end().to_string()
}

fn unescape(text: &str) -> String {
    text.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace('`', "'")
}

impl AnimeTitles {
    /// Read the list from its XML text.
    pub fn parse(xml: &str) -> Self {
        let mut entries = Vec::new();
        for block in xml.split("<anime ").skip(1) {
            let Some(aid) = block
                .split_once("aid=\"")
                .and_then(|(_, rest)| rest.split_once('"'))
                .and_then(|(aid, _)| aid.parse::<i64>().ok())
            else {
                continue;
            };
            let (mut main, mut english, mut names) = (None, None, Vec::new());
            for title in block.split("<title ").skip(1) {
                let Some((attributes, rest)) = title.split_once('>') else { continue };
                let Some((text, _)) = rest.split_once("</title>") else { continue };
                let text = unescape(text.trim());
                if text.is_empty() {
                    continue;
                }
                if attributes.contains("type=\"main\"") {
                    main = Some(text.clone());
                } else if attributes.contains("type=\"official\"") && attributes.contains("xml:lang=\"en\"") {
                    english.get_or_insert(text.clone());
                }
                let searchable = plain(&text);
                if !searchable.is_empty() && !names.contains(&searchable) {
                    names.push(searchable);
                }
            }
            let Some(name) = main.or_else(|| english.clone()) else { continue };
            let english = english.filter(|english| *english != name);
            entries.push(AnimeTitle { aid, name, english, plain: names });
        }
        Self { entries }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The anime whose names hold every word of `query`, the nearest names first: a name that
    /// is the query, then one that starts with it, then the shorter names.
    pub fn search(&self, query: &str, most: usize) -> Vec<AnimeTitle> {
        let query = plain(query);
        let words: Vec<&str> = query.split(' ').filter(|word| !word.is_empty()).collect();
        if words.is_empty() {
            return Vec::new();
        }
        let mut found: Vec<(usize, &AnimeTitle)> = self
            .entries
            .iter()
            .filter_map(|entry| {
                entry
                    .plain
                    .iter()
                    .filter(|name| words.iter().all(|word| name.contains(word)))
                    .map(|name| {
                        if *name == query {
                            0
                        } else if name.starts_with(&query) {
                            1000 + name.len()
                        } else {
                            100_000 + name.len()
                        }
                    })
                    .min()
                    .map(|rank| (rank, entry))
            })
            .collect();
        found.sort_by_key(|(rank, entry)| (*rank, entry.aid));
        found.into_iter().take(most).map(|(_, entry)| entry.clone()).collect()
    }
}

/// The names in memory, with when they were read.
type Loaded = (Instant, Arc<AnimeTitles>);

/// Keeps the list: the file in the cache folder, fetched at most once a day, and the names in
/// memory once they were read.
#[derive(Clone)]
pub struct TitleIndex {
    file: PathBuf,
    loaded: Arc<tokio::sync::Mutex<Option<Loaded>>>,
}

impl TitleIndex {
    pub fn new(cache_dir: &Path) -> Self {
        Self { file: cache_dir.join("anidb-titles.xml"), loaded: Arc::default() }
    }

    /// The list, read from the file or fetched when the file is not there or is a day old.
    /// An old copy is used when the fetch fails.
    pub async fn get(&self) -> Result<Arc<AnimeTitles>, String> {
        let mut loaded = self.loaded.lock().await;
        if let Some((at, titles)) = loaded.as_ref()
            && at.elapsed() < MAX_AGE
        {
            return Ok(titles.clone());
        }
        let age = std::fs::metadata(&self.file)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|at| SystemTime::now().duration_since(at).ok());
        if age.is_none_or(|age| age > MAX_AGE) {
            match download().await {
                Ok(text) => {
                    if let Some(folder) = self.file.parent() {
                        std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
                    }
                    std::fs::write(&self.file, &text).map_err(|e| e.to_string())?;
                }
                Err(error) if age.is_some() => {
                    tracing::warn!(%error, "the list of AniDB's names could not be refreshed; the old copy is used");
                    // Not asked again at every search: the old copy counts as new for an hour.
                    let _ = std::fs::File::options()
                        .write(true)
                        .open(&self.file)
                        .and_then(|file| file.set_modified(SystemTime::now() - MAX_AGE + Duration::from_secs(3600)));
                }
                Err(error) => return Err(format!("the list of AniDB's names could not be fetched: {error}")),
            }
        }
        let text = std::fs::read_to_string(&self.file).map_err(|e| e.to_string())?;
        let titles = Arc::new(AnimeTitles::parse(&text));
        if titles.is_empty() {
            return Err("the list of AniDB's names holds nothing".into());
        }
        *loaded = Some((Instant::now(), titles.clone()));
        Ok(titles)
    }
}

async fn download() -> Result<String, String> {
    let client = reqwest::Client::builder()
        .user_agent(concat!("AlphaReign/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|e| e.to_string())?;
    let response = client.get(TITLES_URL).send().await.map_err(|e| e.without_url().to_string())?;
    if !response.status().is_success() {
        return Err(format!("AniDB answered {}", response.status()));
    }
    let bytes = response.bytes().await.map_err(|e| e.without_url().to_string())?;
    // The file is packed with gzip; when the web library unpacked it already, it is text.
    const MAX_UNPACKED_BYTES: u64 = 64 * 1024 * 1024;
    if bytes.starts_with(&[0x1f, 0x8b]) {
        let mut text = String::new();
        let mut limited = flate2::read::GzDecoder::new(bytes.as_ref()).take(MAX_UNPACKED_BYTES + 1);
        limited.read_to_string(&mut text).map_err(|e| e.to_string())?;
        if text.len() as u64 > MAX_UNPACKED_BYTES {
            return Err("the list of AniDB's names is larger than 64 MB unpacked".into());
        }
        Ok(text)
    } else {
        if bytes.len() as u64 > MAX_UNPACKED_BYTES {
            return Err("the list of AniDB's names is larger than 64 MB".into());
        }
        String::from_utf8(bytes.to_vec()).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?><animetitles>
<anime aid="1"><title xml:lang="x-jat" type="main">Seikai no Monshou</title><title xml:lang="en" type="official">Crest of the Stars</title><title xml:lang="ja" type="official">星界の紋章</title></anime>
<anime aid="4"><title xml:lang="x-jat" type="main">Seikai no Senki</title><title xml:lang="en" type="official">Banner of the Stars</title><title xml:lang="en" type="syn">Battle Flag of the Stars</title></anime>
<anime aid="9"><title xml:lang="x-jat" type="main">Tom &amp; Jerry: Seikai</title></anime>
<anime aid="12"><title xml:lang="en" type="main">Stars</title></anime>
</animetitles>"#;

    #[test]
    fn the_list_is_read_and_searched_by_any_name() {
        let titles = AnimeTitles::parse(LIST);
        assert_eq!(titles.len(), 4);
        let found = titles.search("crest stars", 10);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].aid, found[0].name.as_str()), (1, "Seikai no Monshou"));
        assert_eq!(found[0].english.as_deref(), Some("Crest of the Stars"));
        // A synonym finds it too, and so does the name in another script.
        assert_eq!(titles.search("battle flag", 10)[0].aid, 4);
        assert_eq!(titles.search("星界の紋章", 10)[0].aid, 1);
        // The name that is the query comes first, then the ones that start with it.
        let order: Vec<i64> = titles.search("stars", 10).iter().map(|t| t.aid).collect();
        assert_eq!(order, [12, 1, 4]);
        let order: Vec<i64> = titles.search("seikai", 2).iter().map(|t| t.aid).collect();
        assert_eq!(order, [4, 1]);
        assert_eq!(titles.search("tom & jerry", 10)[0].name, "Tom & Jerry: Seikai");
        assert!(titles.search("  ", 10).is_empty() && titles.search("nothing like it", 10).is_empty());
    }
}
