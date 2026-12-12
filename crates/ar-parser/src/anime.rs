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
// "Title 1 - 13", "Title 01 - 13": a batch of the first to the last, read by [`DASHED`] as "Title 1",
// episode 13. The number before the dash must be the first episode and have a space before it.
static BATCH_FROM_FIRST: LazyLock<Regex> = LazyLock::new(|| re(r"^(?P<title>.*\S)[ _]+0{0,2}1$"));
// A word before the 1 that makes it part of the name: "Season 1 - 05" is episode 5 of season 1.
static NUMBERED_WORD: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)(?:^|[ _])(?:season|part|cour|vol|volume|book|arc|no|chapter|#)$"));
// [Group] Title 01~13 [BD]: a batch with a tilde and no dash.
static TILDE: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)^(?:\[(?P<group>[^\]]+)\][ _.]*)?(?P<title>.+?)[ _.]+(?P<ep>\d{1,4})[ _.]*~[ _.]*(?P<last>\d{1,4})(?:$|[ _.\[\(])",
    )
});
static SEASON_TAIL: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)[ _.]+(?:S(?P<a>\d{1,2})|(?P<b>\d)(?:st|nd|rd|th)[ _.]Season|Season[ _.](?P<c>\d{1,2}))$")
});

// Title.With.Dots.55.1080p.HASH and Title.55.p.HEVC-GRP: how Usenet indexers rewrite an anime
// name, with dots for spaces and the brackets gone. With no dash and no bracket to go by, the
// number must be followed by a technical detail, or by the group and nothing else.
static DOTTED: LazyLock<Regex> = LazyLock::new(|| {
    re(concat!(
        r"(?i)^(?P<title>[^\s\[\]\(\)]+?)\.(?:(?P<word>ep|episode)\.?)?(?P<ep>\d{1,4})(?:v(?P<ver>\d))?",
        r"(?:\.(?:\d{3,4}p|p|WEBp|BDp|WEB|WEBRip|WEB-DL|BD|BDRip|BluRay|DVD|DVDRip|HDTV|x26[45]|h26[45]|HEVC|AVC|AAC|FLAC|DDP|DUAL|MULTI|10bit|[0-9A-F]{8})(?:[.\-]|$)",
        r"|-(?P<group>[A-Za-z0-9]+)$)",
    ))
});
// Groups whose name an indexer leaves in front of the title, with no brackets around it.
pub const LEADING_GROUPS: &[&str] = &[
    "Half-Baked",
    "SubsPlease",
    "Erai-raws",
    "HorribleSubs",
    "ASW",
    "Judas",
    "EMBER",
    "Yameii",
    "ToonsHub",
    "YuiSubs",
    "Anime Time",
    "DKB",
    "Tsundere-Raws",
    "New-raws",
    "Ohys-Raws",
    "Commie",
    "GJM",
    "Kawaiika-Raws",
    "LostYears",
    "MTBB",
    "SSA",
];

/// Read an anime name as an indexer posts it, which may be the dotted form of a Usenet indexer:
/// `SubsPlease.Sousou.no.Frieren.12.1080p.ABCD1234`. For names that are known to come from an
/// indexer; a file's name is read with [`parse_anime`].
pub fn parse_anime_posted(name: &str) -> Option<ParsedAnime> {
    if let Some(parsed) = parse_anime(name) {
        return Some(parsed);
    }
    let name = EXTENSION.replace(name.trim(), "");
    let name = name.as_ref();
    let found = DOTTED.captures(name)?;
    let episode: u32 = found.name("ep")?.as_str().parse().ok()?;
    // A year after the name is a movie or a series by its year, not episode 1995.
    if (1900..=2100).contains(&episode) && found.name("word").is_none() {
        return None;
    }
    let mut title = found.name("title")?.as_str().replace(['.', '_'], " ").trim().to_string();
    let mut group = found.name("group").map(|m| m.as_str().to_string());
    for known in LEADING_GROUPS {
        let plain = known.replace('-', " ");
        for form in [*known, plain.as_str()] {
            if title.len() > form.len() + 1
                && title.is_char_boundary(form.len())
                && title[..form.len()].eq_ignore_ascii_case(form)
                && title[form.len()..].starts_with(' ')
            {
                group.get_or_insert_with(|| (*known).to_string());
                title = title[form.len()..].trim().to_string();
            }
        }
    }
    let mut season = None;
    if let Some(tail) = SEASON_TAIL.captures(&title) {
        season = ["a", "b", "c"].iter().find_map(|key| tail.name(key)).and_then(|m| m.as_str().parse().ok());
        title = title[..tail.get(0)?.start()].trim().to_string();
    }
    if !title.chars().any(char::is_alphabetic) {
        return None;
    }
    // The group is what the name ends with, when the number was followed by details.
    if group.is_none() {
        group = name
            .rsplit_once('-')
            .map(|(_, last)| last)
            .filter(|g| !g.is_empty() && !g.contains('.'))
            .map(str::to_string);
    }
    Some(ParsedAnime {
        title,
        season,
        episodes: vec![episode],
        group,
        version: found.name("ver").and_then(|m| m.as_str().parse().ok()).unwrap_or(1),
        quality: parse_quality(name),
    })
}

/// Read an anime release name. `None` when it does not look like one. A name with a season
/// and episode marker such as S01E02 is for [`crate::parse_episode`], not for this.
pub fn parse_anime(name: &str) -> Option<ParsedAnime> {
    let name = EXTENSION.replace(name.trim(), "");
    let name = name.as_ref();
    let found = DASHED
        .captures(name)
        .or_else(|| TILDE.captures(name))
        .or_else(|| TIGHT.captures(name))
        .or_else(|| PLAIN.captures(name))?;
    let mut first: u32 = found.name("ep")?.as_str().parse().ok()?;
    let mut last = found.name("last").and_then(|m| m.as_str().parse::<u32>().ok());
    let mut raw = found.name("title")?.as_str().replace(['.', '_'], " ");
    // "Title 1 - 13" is the batch of episodes 1 to 13, not episode 13 of "Title 1".
    if last.is_none()
        && first > 1
        && let Some(batch) = BATCH_FROM_FIRST.captures(raw.trim_end())
        && !NUMBERED_WORD.is_match(&batch["title"])
    {
        last = Some(first);
        first = 1;
        raw = batch["title"].to_string();
    }
    let episodes = match last {
        Some(last) if last > first && last - first < 500 => (first..=last).collect(),
        _ => vec![first],
    };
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
    fn a_batch_from_the_first_episode_is_read_as_a_batch() {
        let p = parsed("[Group] Made Up Show II 1 - 13 [Dual Audio 1080p 10bit x265 BD]");
        assert_eq!((p.title.as_str(), p.episodes.clone()), ("Made Up Show II", (1..=13).collect::<Vec<_>>()));
        let p = parsed("[Group] Made Up Show 01 - 12 [BD 1080p]");
        assert_eq!((p.title.as_str(), p.episodes.len()), ("Made Up Show", 12));
        let p = parsed("[Group] Made Up Show 01~13 [BD 1080p]");
        assert_eq!((p.title.as_str(), p.episodes.len()), ("Made Up Show", 13));
        // One episode stays one episode.
        let p = parsed("[Group] Made Up Show - 13 [1080p]");
        assert_eq!((p.title.as_str(), p.episodes.clone()), ("Made Up Show", vec![13]));
        let p = parsed("[Group] Made Up Show Season 1 - 05 [1080p]");
        assert_eq!((p.title.as_str(), p.season, p.episodes.clone()), ("Made Up Show", Some(1), vec![5]));
        let p = parsed("[Group] Made Up Show 2 - 05 [1080p]");
        assert_eq!((p.title.as_str(), p.episodes.clone()), ("Made Up Show 2", vec![5]));
    }

    #[test]
    fn the_dotted_names_of_usenet_indexers_are_read() {
        let read = |name: &str| {
            let p = parse_anime_posted(name).unwrap_or_else(|| panic!("{name} was not read"));
            (p.title, p.season, p.episodes, p.group)
        };
        let some = |text: &str| Some(text.to_string());
        assert_eq!(
            read("SubsPlease.Kusuriya.no.Hitorigoto.55.1080p.D6933964"),
            ("Kusuriya no Hitorigoto".to_string(), None, vec![55], some("SubsPlease"))
        );
        assert_eq!(
            read("Kusuriya.no.Hitorigoto.55.p.HEVC-ASW"),
            ("Kusuriya no Hitorigoto".to_string(), None, vec![55], some("ASW"))
        );
        assert_eq!(
            read("Re.Zero.kara.Hajimeru.Isekai.Seikatsu.55.WEBp.x265.DDP.DUAL"),
            ("Re Zero kara Hajimeru Isekai Seikatsu".to_string(), None, vec![55], None)
        );
        assert_eq!(
            read("Cardcaptor.Sakura.55.BDp.DUAL.FLAC.AAC-KINOMOTO"),
            ("Cardcaptor Sakura".to_string(), None, vec![55], some("KINOMOTO"))
        );
        assert_eq!(read("Slam.Dunk.55-AE"), ("Slam Dunk".to_string(), None, vec![55], some("AE")));
        assert_eq!(read("Dr.Slump.Ep.55.1080p.WEB-GRP").0, "Dr Slump");
        assert_eq!(read("Mushoku.Tensei.S2.05.1080p.WEB-GRP").1, Some(2));
        // The usual forms are read as before.
        assert_eq!(read("[SubsPlease] Sousou no Frieren - 12 (1080p) [ABCD1234].mkv").2, vec![12]);
        // A year is not an episode, and a number with no detail after it is not one either.
        assert_eq!(parse_anime_posted("Heat.1995.1080p.BluRay.x264-GRP"), None);
        assert_eq!(parse_anime_posted("Apollo.13.1995.1080p.BluRay.x264-GRP"), None);
        assert_eq!(parse_anime_posted("Some.Show.Part.2.The.Return"), None);
        assert_eq!(parse_anime_posted("no numbers here"), None);
        // A number in the title stays in the title.
        assert_eq!(read("Kaiju.No.8.05.1080p.WEB.H264-GRP").0, "Kaiju No 8");
        assert_eq!(read("86.Eighty.Six.05.1080p.WEB-GRP").0, "86 Eighty Six");
        assert_eq!(read("Steins.Gate.0.05.1080p.BD-GRP").0, "Steins Gate 0");
        // A season and episode marker is for the episode reader, not this one.
        assert_eq!(parse_anime_posted("Mob.Psycho.100.S03E01.1080p.WEB.H264-GRP"), None);
        // A long-running series past episode 1000 is read; a year never is.
        assert_eq!(read("One.Piece.1120.1080p.WEB.H264-GRP").2, vec![1120]);
        assert_eq!(parse_anime_posted("Blade.Runner.2049.2017.1080p.BluRay.x264-GRP"), None);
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
