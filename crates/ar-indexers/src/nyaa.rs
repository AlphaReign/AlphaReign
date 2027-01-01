//! nyaa.si, searched through its RSS feed. No key is needed. The site asks for calm use, so
//! requests to it are two seconds apart.

use std::sync::LazyLock;
use std::time::{Duration, Instant};

use ar_parser::xml::{child_text, opening_tags};
use tokio::sync::Mutex;

use crate::newznab::FoundRelease;
use crate::{IndexerError, meter};

pub const DEFAULT_URL: &str = "https://nyaa.si";
/// The tracker nyaa.si itself runs. It goes in every magnet link made from a result.
const TRACKER: &str = "http://nyaa.tracker.wf:7777/announce";

/// Which part of the site to search.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    /// Anime with English subtitles or sound: what a western library wants.
    Anime,
    /// Live action: dramas and films.
    LiveAction,
    Audio,
}

impl Section {
    fn code(self) -> &'static str {
        match self {
            Self::Anime => "1_2",
            Self::LiveAction => "4_1",
            Self::Audio => "2_0",
        }
    }
}

static LAST_REQUEST: LazyLock<Mutex<Option<Instant>>> = LazyLock::new(Default::default);
const PACE: Duration = Duration::from_secs(2);

async fn fetch(http: &reqwest::Client, base: &str, query: &str, section: Section) -> Result<String, IndexerError> {
    if !meter::may_ask()? {
        return Ok(String::new());
    }
    {
        let mut last = LAST_REQUEST.lock().await;
        if let Some(at) = *last
            && at.elapsed() < PACE
        {
            tokio::time::sleep(PACE - at.elapsed()).await;
        }
        *last = Some(Instant::now());
    }
    let response = http
        .get(base.trim().trim_end_matches('/'))
        .query(&[("page", "rss"), ("q", query), ("c", section.code()), ("f", "0")])
        .send()
        .await
        .map_err(|e| IndexerError::Unreachable(e.without_url().to_string()))?;
    let status = response.status();
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Err(meter::limit_reached("the site says AlphaReign asks too often".into()));
    }
    if !status.is_success() {
        return Err(IndexerError::Unreachable(format!("the site answered {status}")));
    }
    response.text().await.map_err(|e| IndexerError::Unreachable(e.without_url().to_string()))
}

/// Check that the address answers with nyaa's feed.
pub async fn test(http: &reqwest::Client, base: &str) -> Result<(), IndexerError> {
    let body = fetch(http, base, "", Section::Anime).await?;
    if body.contains("<rss") && body.contains("nyaa") {
        Ok(())
    } else {
        Err(IndexerError::Unreachable("the address did not answer like nyaa.si".into()))
    }
}

/// Search with each of `queries` and give every release once.
pub async fn search(
    http: &reqwest::Client,
    base: &str,
    queries: &[String],
    section: Section,
) -> Result<Vec<FoundRelease>, IndexerError> {
    let mut found: Vec<FoundRelease> = Vec::new();
    for query in queries {
        for release in parse_feed(&fetch(http, base, query, section).await?) {
            if !found.iter().any(|known| known.guid == release.guid) {
                found.push(release);
            }
        }
    }
    Ok(found)
}

/// "1.4 GiB" to bytes.
fn size_bytes(text: &str) -> i64 {
    let mut parts = text.split_whitespace();
    let (Some(number), Some(unit)) = (parts.next().and_then(|n| n.parse::<f64>().ok()), parts.next()) else { return 0 };
    let scale: f64 = match unit {
        "KiB" => 1024.0,
        "MiB" => 1024.0 * 1024.0,
        "GiB" => 1024.0 * 1024.0 * 1024.0,
        "TiB" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => 1.0,
    };
    (number * scale) as i64
}

fn percent_encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            other => format!("%{other:02X}"),
        })
        .collect()
}

/// Read the items of nyaa's feed. A result is given as a magnet link made from its info
/// hash, so the torrent file does not have to be fetched from the site.
pub fn parse_feed(xml: &str) -> Vec<FoundRelease> {
    let mut releases = Vec::new();
    for (_, start) in opening_tags(xml, "item") {
        let Some(length) = xml[start..].find("</item>") else { break };
        let item = &xml[start..start + length];
        let title = child_text(item, "title").unwrap_or_default();
        let hash = child_text(item, "nyaa:infoHash").unwrap_or_default();
        if title.is_empty() || hash.len() != 40 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
            continue;
        }
        let guid = child_text(item, "guid").filter(|g| !g.is_empty()).unwrap_or_else(|| format!("nyaa:{hash}"));
        let info_url = Some(guid.clone()).filter(|link| link.starts_with("https://"));
        releases.push(FoundRelease {
            download_url: format!(
                "magnet:?xt=urn:btih:{}&dn={}&tr={}",
                hash.to_lowercase(),
                percent_encode(&title),
                percent_encode(TRACKER)
            ),
            guid,
            size_bytes: child_text(item, "nyaa:size").map(|s| size_bytes(&s)).unwrap_or(0),
            published_at: child_text(item, "pubDate")
                .and_then(|date| chrono::DateTime::parse_from_rfc2822(date.trim()).ok())
                .map(|date| date.timestamp()),
            seeders: child_text(item, "nyaa:seeders").and_then(|s| s.trim().parse().ok()),
            title,
            passworded: false,
            info_url,
            freeleech: false,
        });
    }
    releases
}

#[cfg(test)]
mod tests {
    use super::*;

    const FEED: &str = r#"<rss xmlns:nyaa="https://nyaa.si/xmlns/nyaa" version="2.0"><channel>
<item>
  <title>[SubsPlease] Sousou no Frieren - 12 (1080p) [ABCD1234].mkv</title>
  <link>https://nyaa.si/download/1.torrent</link>
  <guid isPermaLink="true">https://nyaa.si/view/1</guid>
  <pubDate>Fri, 24 Nov 2023 15:31:02 -0000</pubDate>
  <nyaa:seeders>1532</nyaa:seeders>
  <nyaa:infoHash>FDDB51BA15F1A5EFB360CF7330E911E19AB7B591</nyaa:infoHash>
  <nyaa:size>1.4 GiB</nyaa:size>
</item>
<item><title>No hash</title><guid>x</guid></item>
</channel></rss>"#;

    #[test]
    fn the_feed_gives_a_magnet_link_with_seeders_and_size() {
        let releases = parse_feed(FEED);
        assert_eq!(releases.len(), 1);
        let r = &releases[0];
        assert_eq!(r.title, "[SubsPlease] Sousou no Frieren - 12 (1080p) [ABCD1234].mkv");
        assert_eq!(r.guid, "https://nyaa.si/view/1");
        assert_eq!(r.seeders, Some(1532));
        assert_eq!(r.size_bytes, (1.4 * 1024.0 * 1024.0 * 1024.0) as i64);
        assert!(
            r.download_url
                .starts_with("magnet:?xt=urn:btih:fddb51ba15f1a5efb360cf7330e911e19ab7b591&dn=%5BSubsPlease%5D")
        );
        assert!(r.download_url.contains("&tr=http%3A%2F%2Fnyaa.tracker.wf"));
        assert!(r.published_at.is_some());
    }

    #[test]
    fn sizes_are_read() {
        assert_eq!(size_bytes("145.1 MiB"), (145.1 * 1024.0 * 1024.0) as i64);
        assert_eq!(size_bytes("nonsense"), 0);
    }
}
