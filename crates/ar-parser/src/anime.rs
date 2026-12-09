//! Release names of anime, which count episodes from the first one on and seldom name a
//! season: `[Group] Title - 012 [1080p][ABCD1234].mkv`.

use std::sync::LazyLock;

use regex::Regex;

use crate::parse_quality;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedAnime {
    /// The title as written, with dots and underscores turned into spaces.
    pub title: String,
    /// A season the name gives, as in "Title S2 - 05" or "Title 2nd Season - 05". The episode
    /// numbers then count from the start of that season.
    pub season: Option<u32>,
    /// The episode numbers. Without a season they count from the first episode of the series.
    pub episodes: Vec<u32>,
    pub group: Option<String>,
    /// 2 for a "v2", a corrected release.
    pub version: u32,
    pub quality: &'static str,
}

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("pattern is valid")
}

static EXTENSION: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\.(mkv|mp4|avi|m4v|ts|webm|nzb|torrent)$"));
// [Group] Title - 012, [Group] Title - 01-12, Title - 12v2, Title - Episode 12
static DASHED: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)^(?:\[(?P<group>[^\]]+)\][ _.]*)?(?P<title>.+?)[ _.]+-[ _.]+(?:(?:ep|episode|e)[ _.]?)?(?P<ep>\d{1,4})(?:[ _.]?[-~][ _.]?(?P<last>\d{1,4}))?(?:v(?P<ver>\d))?(?:$|[ _.\[\(])",
    )
});
// [Group] Title 012 [1080p]: no dash, so a group in front and a bracket behind are needed.
static PLAIN: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)^\[(?P<group>[^\]]+)\][ _.]*(?P<title>.+?)[ _.]+(?P<ep>\d{2,4})(?:v(?P<ver>\d))?[ _.]*[\[\(]")
});
// [Group].Title.With.Dots-012.[1080p] and [Group] Title S2-07 [31]: a dash with nothing around it.
// As for the plain form, a group in front and a bracket behind are needed.
static TIGHT: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)^\[(?P<group>[^\]]+)\][ _.]*(?P<title>.+?)-(?P<ep>\d{1,4})(?:v(?P<ver>\d))?[ _.]*[\[\(]")
});
static SEASON_TAIL: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)[ _.]+(?:S(?P<a>\d{1,2})|(?P<b>\d)(?:st|nd|rd|th)[ _.]Season|Season[ _.](?P<c>\d{1,2}))$")
});

/// Read an anime release name. `None` when it does not look like one. A name with a season
/// and episode marker such as S01E02 is for [`crate::parse_episode`], not for this.
pub fn parse_anime(name: &str) -> Option<ParsedAnime> {
    let name = EXTENSION.replace(name.trim(), "");
    let name = name.as_ref();
    let found = DASHED.captures(name).or_else(|| TIGHT.captures(name)).or_else(|| PLAIN.captures(name))?;
    let first: u32 = found.name("ep")?.as_str().parse().ok()?;
    let episodes = match found.name("last").and_then(|m| m.as_str().parse::<u32>().ok()) {
        Some(last) if last > first && last - first < 500 => (first..=last).collect(),
        _ => vec![first],
    };
    let raw = found.name("title")?.as_str().replace(['.', '_'], " ");
    let mut title = raw.trim().to_string();
    let mut season = None;
    if let Some(tail) = SEASON_TAIL.captures(&title) {
        season = ["a", "b", "c"].iter().find_map(|key| tail.name(key)).and_then(|m| m.as_str().parse().ok());
        title = title[..tail.get(0)?.start()].trim().to_string();
    }
    if title.is_empty() {
        return None;
    }
    Some(ParsedAnime {
        title,
        season,
        episodes,
        group: found.name("group").map(|m| m.as_str().trim().to_string()).filter(|g| !g.is_empty()),
        version: found.name("ver").and_then(|m| m.as_str().parse().ok()).unwrap_or(1),
        quality: parse_quality(name),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(name: &str) -> ParsedAnime {
        parse_anime(name).unwrap_or_else(|| panic!("{name} was not read"))
    }

    #[test]
    fn the_usual_forms_are_read() {
        let p = parsed("[SubsPlease] Sousou no Frieren - 12 (1080p) [ABCD1234].mkv");
        assert_eq!(
            (p.title.as_str(), p.episodes.clone(), p.group.as_deref(), p.season),
            ("Sousou no Frieren", vec![12], Some("SubsPlease"), None)
        );
        assert!(p.quality.contains("1080"), "{}", p.quality);

        let p = parsed("[Erai-raws] One Piece - 1071v2 [720p][Multiple Subtitle].mkv");
        assert_eq!((p.episodes, p.version), (vec![1071], 2));

        let p = parsed("[Group]_Some_Show_-_05_[BD_1080p].mkv");
        assert_eq!((p.title.as_str(), p.episodes), ("Some Show", vec![5]));

        let p = parsed("[Group] Mushoku Tensei S2 - 05 [1080p].mkv");
        assert_eq!((p.title.as_str(), p.season, p.episodes), ("Mushoku Tensei", Some(2), vec![5]));

        let p = parsed("[Group] Spy x Family 2nd Season - 03 [1080p]");
        assert_eq!((p.title.as_str(), p.season, p.episodes), ("Spy x Family", Some(2), vec![3]));

        // Posted on Usenet with dots for spaces and no room around the dash.
        let p = parsed("[ASW].Kusuriya.no.Hitorigoto-14.[1080p.HEVC][4462931F]");
        assert_eq!(
            (p.title.as_str(), p.episodes, p.group.as_deref()),
            ("Kusuriya no Hitorigoto", vec![14], Some("ASW"))
        );
        let p = parsed("[Moozzi2] Kusuriya no Hitorigoto S2-07 [ 31 ] [BD 1920x1080 x265-10Bit Flac]");
        assert_eq!((p.title.as_str(), p.season, p.episodes), ("Kusuriya no Hitorigoto", Some(2), vec![7]));
        let p = parsed("[Group] Re-Zero-05 [720p]");
        assert_eq!((p.title.as_str(), p.episodes), ("Re-Zero", vec![5]));

        let p = parsed("[Group] Show Title 08 [1080p].mkv");
        assert_eq!((p.title.as_str(), p.episodes), ("Show Title", vec![8]));
    }

    #[test]
    fn a_batch_names_a_range() {
        let p = parsed("[Group] Show - 01-12 [BD 1080p]");
        assert_eq!(p.episodes, (1..=12).collect::<Vec<u32>>());
    }

    #[test]
    fn other_names_are_not_taken_for_anime() {
        // A resolution or a year after a dash is not an episode number.
        assert_eq!(parse_anime("Some Movie - 1080p BluRay"), None);
        assert_eq!(parse_anime("Heat.1995.1080p.BluRay.x264-GRP"), None);
        assert_eq!(parse_anime("no numbers here"), None);
    }
}
