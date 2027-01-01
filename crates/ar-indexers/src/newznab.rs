//! Client for Newznab indexers: the capabilities call and movie searches.

use std::time::Duration;

use crate::{IndexerError, meter};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundRelease {
    pub title: String,
    pub guid: String,
    pub download_url: String,
    pub size_bytes: i64,
    /// Seconds since the Unix epoch.
    pub published_at: Option<i64>,
    /// How many peers have the whole torrent. `None` for a Usenet release.
    pub seeders: Option<i64>,
    /// The indexer says the archive needs a password.
    pub passworded: bool,
    /// The page of the release at the indexer.
    pub info_url: Option<String>,
    /// A torrent its site does not count against the download ratio.
    pub freeleech: bool,
}

pub fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(concat!("AlphaReign/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(30))
        // The address has the API key in it: a server it redirects to must not be told.
        .referer(false)
        .build()
        .unwrap_or_default()
}

/// The `/api` address of an indexer, whether the user typed it with or without `/api`.
pub fn api_url(base: &str) -> String {
    let base = base.trim().trim_end_matches('/');
    if base.ends_with("/api") { base.to_string() } else { format!("{base}/api") }
}

async fn call(
    http: &reqwest::Client,
    base: &str,
    api_key: &str,
    query: &[(&str, &str)],
) -> Result<String, IndexerError> {
    if !meter::may_ask()? {
        return Ok("<rss></rss>".into());
    }
    let mut request = http.get(api_url(base)).query(query);
    if !api_key.is_empty() {
        request = request.query(&[("apikey", api_key)]);
    }
    // The address holds the API key, so errors are reported without it.
    let response = request.send().await.map_err(|e| IndexerError::Unreachable(e.without_url().to_string()))?;
    let status = response.status();
    let body = response.text().await.map_err(|e| IndexerError::Unreachable(e.without_url().to_string()))?;
    // The error for a limit comes with any status.
    let error = newznab_error(&body);
    if let Some((_, text)) = error.as_ref().filter(|(code, _)| is_limit(code)) {
        return Err(meter::limit_reached(text.clone()));
    }
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return Err(IndexerError::Refused("the indexer refused the API key".into()));
    }
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Err(meter::limit_reached("the indexer says the request limit is reached".into()));
    }
    if !status.is_success() {
        return Err(IndexerError::Unreachable(format!("the indexer answered {status}")));
    }
    // Newznab reports its own errors as XML with status 200.
    if let Some((_, error)) = error {
        return Err(IndexerError::Refused(error));
    }
    Ok(body)
}

/// Check that the address answers as a Newznab indexer and accepts the key.
pub async fn test(http: &reqwest::Client, base: &str, api_key: &str) -> Result<(), IndexerError> {
    let body = call(http, base, api_key, &[("t", "caps")]).await?;
    if !body.contains("<caps") {
        return Err(IndexerError::Unreachable("the address did not answer like a Newznab indexer".into()));
    }
    // Some indexers answer caps without a key, so make one keyed call as well.
    call(http, base, api_key, &[("t", "search"), ("q", "test"), ("limit", "1")]).await.map(|_| ())
}

/// Search for a movie: by IMDb id when there is one, then by name and year.
pub async fn search_movie(
    http: &reqwest::Client,
    base: &str,
    api_key: &str,
    categories: &str,
    imdb_id: Option<&str>,
    name: &str,
    year: Option<i64>,
) -> Result<Vec<FoundRelease>, IndexerError> {
    let mut found = Vec::new();
    if let Some(imdb) = imdb_id.map(|id| id.trim_start_matches("tt")).filter(|id| !id.is_empty()) {
        let body =
            call(http, base, api_key, &[("t", "movie"), ("imdbid", imdb), ("cat", categories), ("limit", "100")]).await;
        match body {
            Ok(xml) => found = parse_results(&xml)?,
            // An indexer without id search says so with an error; the name search still works.
            Err(IndexerError::Refused(reason)) if reason.to_lowercase().contains("function") => {}
            Err(other) => return Err(other),
        }
    }
    if found.is_empty() {
        let query = match year {
            Some(y) => format!("{name} {y}"),
            None => name.to_string(),
        };
        let xml =
            call(http, base, api_key, &[("t", "search"), ("q", &query), ("cat", categories), ("limit", "100")]).await?;
        found = parse_results(&xml)?;
    }
    Ok(found)
}

use ar_parser::xml::{attribute, child_text, opening_tags};

/// The newznab errors for too many requests and too many downloads.
fn is_limit(code: &str) -> bool {
    matches!(code, "500" | "501" | "429")
}

/// The code and the text of an error document.
fn newznab_error(xml: &str) -> Option<(String, String)> {
    // An error document has `error` as its root element.
    let body = xml.trim_start();
    let body = if body.starts_with("<?xml") { body[body.find("?>")? + 2..].trim_start() } else { body };
    if !body.starts_with("<error") {
        return None;
    }
    let (tag, _) = opening_tags(body, "error").next()?;
    let code = attribute(tag, "code").unwrap_or_default();
    let description = attribute(tag, "description").unwrap_or_else(|| "unknown error".into());
    let text = format!("the indexer said: {description} (code {code})");
    Some((code, text))
}

/// Search for one episode: by TVDB id with season and episode when there is an id, then by name.
#[allow(clippy::too_many_arguments)]
pub async fn search_episode(
    http: &reqwest::Client,
    base: &str,
    api_key: &str,
    categories: &str,
    tvdb_id: Option<&str>,
    name: &str,
    season: i64,
    episode: i64,
) -> Result<Vec<FoundRelease>, IndexerError> {
    let (season_text, episode_text) = (season.to_string(), episode.to_string());
    let mut found = Vec::new();
    if let Some(tvdb) = tvdb_id.filter(|id| !id.is_empty()) {
        let query = [
            ("t", "tvsearch"),
            ("tvdbid", tvdb),
            ("season", &season_text),
            ("ep", &episode_text),
            ("cat", categories),
            ("limit", "100"),
        ];
        match call(http, base, api_key, &query).await {
            Ok(xml) => found = parse_results(&xml)?,
            Err(IndexerError::Refused(reason)) if reason.to_lowercase().contains("function") => {}
            Err(other) => return Err(other),
        }
    }
    if found.is_empty() {
        let query = format!("{name} S{season:02}E{episode:02}");
        let xml =
            call(http, base, api_key, &[("t", "search"), ("q", &query), ("cat", categories), ("limit", "100")]).await?;
        found = parse_results(&xml)?;
    }
    Ok(found)
}

/// Search for a whole season: with the TV search by season alone when the indexer knows the
/// series, and by the words "Name S02".
pub async fn search_season(
    http: &reqwest::Client,
    base: &str,
    api_key: &str,
    categories: &str,
    tvdb_id: Option<&str>,
    name: &str,
    season: i64,
) -> Result<Vec<FoundRelease>, IndexerError> {
    let season_text = season.to_string();
    let mut found = Vec::new();
    if let Some(tvdb) = tvdb_id.filter(|id| !id.is_empty()) {
        let query =
            [("t", "tvsearch"), ("tvdbid", tvdb), ("season", &season_text), ("cat", categories), ("limit", "100")];
        match call(http, base, api_key, &query).await {
            Ok(xml) => found = parse_results(&xml)?,
            Err(IndexerError::Refused(reason)) if reason.to_lowercase().contains("function") => {}
            Err(other) => return Err(other),
        }
    }
    let query = format!("{name} S{season:02}");
    let xml =
        call(http, base, api_key, &[("t", "search"), ("q", &query), ("cat", categories), ("limit", "100")]).await?;
    for release in parse_results(&xml)? {
        if !found.iter().any(|known: &FoundRelease| known.guid == release.guid) {
            found.push(release);
        }
    }
    Ok(found)
}

/// Everything an indexer has for a question, page after page, and whether that is all of it. At most `left` calls, of which it
/// takes what it made. With `tells_total` the indexer says how many there are; else only a short answer is known to be whole.
pub(crate) async fn all_of(
    http: &reqwest::Client,
    base: &str,
    api_key: &str,
    query: &[(&str, &str)],
    tells_total: bool,
    left: &mut i64,
) -> Result<(Vec<FoundRelease>, bool), IndexerError> {
    const PAGE: i64 = 100;
    /// An answer as short as this was cut by no indexer.
    const SHORT: i64 = 50;
    let mut found: Vec<FoundRelease> = Vec::new();
    let mut offset = 0;
    loop {
        let at = offset.to_string();
        let mut query = query.to_vec();
        query.push(("limit", "100"));
        if offset > 0 {
            query.push(("offset", &at));
        }
        *left -= 1;
        let xml = call(http, base, api_key, &query).await?;
        let page = parse_results(&xml)?;
        let came = page.len() as i64;
        offset += came;
        for release in page {
            if !found.iter().any(|known| known.guid == release.guid) {
                found.push(release);
            }
        }
        let whole = match total_of(&xml).filter(|_| tells_total) {
            None => offset < SHORT,
            Some(total) if offset >= total => true,
            Some(total) if came == 0 || (total - offset + PAGE - 1) / PAGE > *left => false,
            Some(_) => continue,
        };
        return Ok((found, whole && !meter::was_cut()));
    }
}

/// How many releases an indexer says that it has for a question.
fn total_of(xml: &str) -> Option<i64> {
    ["newznab:response", "torznab:response"]
        .iter()
        .find_map(|name| opening_tags(xml, name).next().and_then(|(tag, _)| attribute(tag, "total")))
        .and_then(|total| total.trim().parse().ok())
}

/// A plain search by words, in the given categories.
pub async fn search_by_name(
    http: &reqwest::Client,
    base: &str,
    api_key: &str,
    categories: &str,
    query: &str,
) -> Result<Vec<FoundRelease>, IndexerError> {
    let xml =
        call(http, base, api_key, &[("t", "search"), ("q", query), ("cat", categories), ("limit", "100")]).await?;
    parse_results(&xml)
}

/// The newest releases in some categories, with no words to search for: the indexer's feed.
pub async fn latest(
    http: &reqwest::Client,
    base: &str,
    api_key: &str,
    categories: &str,
) -> Result<Vec<FoundRelease>, IndexerError> {
    let xml = call(http, base, api_key, &[("t", "search"), ("cat", categories), ("limit", "100")]).await?;
    parse_results(&xml)
}

/// Search for an album: with the music search when the indexer has it, then by name.
pub async fn search_album(
    http: &reqwest::Client,
    base: &str,
    api_key: &str,
    categories: &str,
    artist: &str,
    album: &str,
) -> Result<Vec<FoundRelease>, IndexerError> {
    let mut found = Vec::new();
    let query = [("t", "music"), ("artist", artist), ("album", album), ("cat", categories), ("limit", "100")];
    match call(http, base, api_key, &query).await {
        Ok(xml) => found = parse_results(&xml)?,
        Err(IndexerError::Refused(reason)) if reason.to_lowercase().contains("function") => {}
        Err(other) => return Err(other),
    }
    if found.is_empty() {
        let query = format!("{artist} {album}");
        let xml =
            call(http, base, api_key, &[("t", "search"), ("q", &query), ("cat", categories), ("limit", "100")]).await?;
        found = parse_results(&xml)?;
    }
    Ok(found)
}

/// Read the `<item>` entries of a Newznab RSS answer.
pub fn parse_results(xml: &str) -> Result<Vec<FoundRelease>, IndexerError> {
    if !xml.contains("<rss") && !xml.contains("<channel") {
        return Err(IndexerError::BadAnswer("it is not an RSS document".into()));
    }
    let mut releases = Vec::new();
    for (_, start) in opening_tags(xml, "item") {
        let Some(length) = xml[start..].find("</item>") else { break };
        let item = &xml[start..start + length];

        let title = child_text(item, "title").unwrap_or_default();
        let link = child_text(item, "link").unwrap_or_default();
        let enclosure = opening_tags(item, "enclosure").next().map(|(tag, _)| tag);
        let download_url =
            enclosure.and_then(|tag| attribute(tag, "url")).filter(|url| !url.is_empty()).unwrap_or(link);
        if title.is_empty() || download_url.is_empty() {
            continue;
        }
        let mut size_bytes =
            enclosure.and_then(|tag| attribute(tag, "length")).and_then(|l| l.parse().ok()).unwrap_or(0i64);
        let (mut seeders, mut magnet) = (None, None);
        let mut passworded = false;
        let mut freeleech = false;
        for prefix in ["newznab:attr", "torznab:attr"] {
            for (tag, _) in opening_tags(item, prefix) {
                let value = attribute(tag, "value");
                match attribute(tag, "name").as_deref() {
                    Some("size") => {
                        if let Some(size) = value.and_then(|v| v.parse::<i64>().ok()) {
                            size_bytes = size_bytes.max(size);
                        }
                    }
                    Some("seeders") => seeders = value.and_then(|v| v.parse::<i64>().ok()),
                    Some("magneturl") => magnet = value.filter(|v| v.starts_with("magnet:")),
                    // 1 is "needs a password". 2 is "may hold another archive", which is no fault.
                    Some("password") => passworded = value.as_deref() == Some("1"),
                    Some("downloadvolumefactor") => {
                        freeleech = value.and_then(|v| v.trim().parse::<f64>().ok()).is_some_and(|f| f == 0.0)
                    }
                    _ => {}
                }
            }
        }
        // A magnet link needs no second call to the indexer and never runs out.
        let download_url = magnet.unwrap_or(download_url);
        let guid = child_text(item, "guid").filter(|g| !g.is_empty()).unwrap_or_else(|| download_url.clone());
        let published_at = child_text(item, "pubDate")
            .and_then(|date| chrono::DateTime::parse_from_rfc2822(date.trim()).ok())
            .map(|date| date.timestamp());
        // The page of the release: its comments link, or its id when that is an address.
        let info_url = child_text(item, "comments")
            .map(|link| link.trim_end_matches("#comments").to_string())
            .or_else(|| Some(guid.clone()))
            .filter(|link| (link.starts_with("https://") || link.starts_with("http://")) && *link != download_url);
        releases.push(FoundRelease {
            title,
            guid,
            download_url,
            size_bytes,
            published_at,
            seeders,
            passworded,
            info_url,
            freeleech,
        });
    }
    Ok(releases)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ar_parser::xml::unescape;

    const ANSWER: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:newznab="http://www.newznab.com/DTD/2010/feeds/attributes/">
<channel>
<title>Example</title>
<newznab:response offset="0" total="2"/>
<item>
  <title>The.Matrix.1999.1080p.BluRay.x264-GROUP</title>
  <guid isPermaLink="true">https://indexer.example/details/abc</guid>
  <link>https://indexer.example/getnzb/abc.nzb&amp;i=1&amp;r=key</link>
  <pubDate>Wed, 21 Jan 2026 10:00:00 +0000</pubDate>
  <enclosure url="https://indexer.example/getnzb/abc.nzb&amp;i=1&amp;r=key" length="8589934592" type="application/x-nzb"/>
  <newznab:attr name="category" value="2040"/>
  <newznab:attr name="size" value="8589934592"/>
</item>
<item>
  <title><![CDATA[The.Matrix.1999.720p.WEB-DL.x264-OTHER]]></title>
  <guid>def</guid>
  <link>https://indexer.example/getnzb/def.nzb</link>
  <newznab:attr name="size" value="2147483648"/>
</item>
<item><title>No link</title></item>
</channel>
</rss>"#;

    #[test]
    fn reads_items_with_sizes_dates_and_escaped_links() {
        let releases = parse_results(ANSWER).unwrap();
        assert_eq!(releases.len(), 2);
        assert_eq!(releases[0].title, "The.Matrix.1999.1080p.BluRay.x264-GROUP");
        assert_eq!(releases[0].guid, "https://indexer.example/details/abc");
        assert_eq!(releases[0].download_url, "https://indexer.example/getnzb/abc.nzb&i=1&r=key");
        assert_eq!(releases[0].size_bytes, 8_589_934_592);
        assert_eq!(releases[0].published_at, Some(1_768_989_600));
        assert_eq!(releases[1].title, "The.Matrix.1999.720p.WEB-DL.x264-OTHER");
        assert_eq!(
            (releases[1].guid.as_str(), releases[1].size_bytes, releases[1].published_at),
            ("def", 2_147_483_648, None)
        );
    }

    #[test]
    fn reads_the_error_document() {
        let xml = r#"<?xml version="1.0"?><error code="100" description="Incorrect user credentials"/>"#;
        assert_eq!(newznab_error(xml).unwrap().1, "the indexer said: Incorrect user credentials (code 100)");
        assert_eq!(newznab_error(ANSWER), None);
    }

    #[test]
    fn entities_and_odd_input() {
        assert_eq!(
            unescape("a &amp; b &lt;c&gt; &quot;d&quot; &#39;e&#x27; &unknown; & alone"),
            "a & b <c> \"d\" 'e' &unknown; & alone"
        );
        assert_eq!(attribute(r#" url="x&amp;y" length='5'"#, "length").as_deref(), Some("5"));
        assert_eq!(attribute(r#" data-url="no" url="yes""#, "url").as_deref(), Some("yes"));
        assert!(parse_results("<html>not a feed</html>").is_err());
        assert!(parse_results("<rss><channel><item><title>cut off").unwrap().is_empty());
    }

    #[test]
    fn the_api_address_is_built_once() {
        assert_eq!(api_url("https://x.example"), "https://x.example/api");
        assert_eq!(api_url("https://x.example/"), "https://x.example/api");
        assert_eq!(api_url("https://x.example/api"), "https://x.example/api");
    }

    #[test]
    fn a_torrent_item_gives_its_seeders_and_prefers_the_magnet_link() {
        let xml = r#"<rss><channel>
<item>
  <title>Big.Buck.Bunny.2008.1080p.BluRay.x264-GRP</title>
  <guid>t1</guid>
  <link>https://tracker.example/download/1.torrent?key=k</link>
  <enclosure url="https://tracker.example/download/1.torrent?key=k" length="1000" type="application/x-bittorrent"/>
  <torznab:attr name="seeders" value="42"/>
  <torznab:attr name="peers" value="50"/>
  <torznab:attr name="magneturl" value="magnet:?xt=urn:btih:abc&amp;dn=bunny"/>
  <torznab:attr name="size" value="734003200"/>
</item>
<item>
  <title>Big.Buck.Bunny.2008.720p.WEB.x264-GRP</title>
  <guid>t2</guid>
  <enclosure url="https://tracker.example/download/2.torrent" length="5" type="application/x-bittorrent"/>
  <torznab:attr name="seeders" value="0"/>
</item>
</channel></rss>"#;
        let releases = parse_results(xml).unwrap();
        assert_eq!(releases[0].seeders, Some(42));
        assert_eq!(releases[0].download_url, "magnet:?xt=urn:btih:abc&dn=bunny");
        assert_eq!(releases[0].size_bytes, 734003200);
        assert_eq!(releases[1].seeders, Some(0));
        assert_eq!(releases[1].download_url, "https://tracker.example/download/2.torrent");
    }
}
