//! Reads what a release name says: title, year, quality, codec, group.
//!
//! This is the first cut for movies. It follows the same order of rules as
//! Radarr's parser (source and resolution give the quality; the title is what
//! stands before the year), with far fewer special cases.

pub mod anime;
pub mod language;
pub mod quality;

pub use anime::{LEADING_GROUPS, ParsedAnime, parse_anime, parse_anime_posted};
pub mod xml;

use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;

/// Every quality AlphaReign knows, best first within each resolution.
pub const QUALITIES: &[&str] = &[
    "Remux-2160p",
    "Bluray-2160p",
    "WEB-2160p",
    "HDTV-2160p",
    "Remux-1080p",
    "Bluray-1080p",
    "WEB-1080p",
    "HDTV-1080p",
    "Bluray-720p",
    "WEB-720p",
    "HDTV-720p",
    "Bluray-480p",
    "WEB-480p",
    "DVD",
    "SDTV",
    "CAM",
    "Raw-HD",
    "BR-DISK",
    "Unknown",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Remux,
    Bluray,
    Web,
    Hdtv,
    Dvd,
    Cam,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedRelease {
    /// The title as written, with dots and underscores turned into spaces.
    pub title: String,
    pub year: Option<i32>,
    pub source: Source,
    /// Lines of vertical resolution: 2160, 1080, 720, 480.
    pub resolution: Option<u32>,
    /// One of [`QUALITIES`].
    pub quality: &'static str,
    pub video_codec: Option<&'static str>,
    pub release_group: Option<String>,
    pub proper: bool,
    pub repack: bool,
    pub hdr: bool,
    /// Burned-in subtitles, which cannot be turned off.
    pub hardcoded_subs: bool,
    pub three_d: bool,
}

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("pattern is valid")
}

// A year between brackets, dots or spaces. The last one in the name is the release year,
// so "2001 A Space Odyssey 1968" and "Blade Runner 2049 2017" both come out right.
static YEAR: LazyLock<Regex> = LazyLock::new(|| re(r"(?:18|19|20)\d{2}"));
// "www.site.org - " in front of the real name.
static WEBSITE_PREFIX: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^\[?\s*www\.[\w-]+\.[a-z]{2,6}\s*\]?\s*[-–]\s*"));
// Source words that are safe to treat as the end of a title: unlike "web" or "cam", none is an everyday word.
static STRICT_SOURCE: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)\b(?:blu[-_. ]?ray|bd[-_. ]?rip|br[-_. ]?rip|web[-_. ]?dl|web[-_. ]?rip|hdtv|hd[-_. ]?rip|dvd[-_. ]?rip|dvdr|dvdscr|hdcam|telesync)\b",
    )
});
// Language markers that sit between the title and the release details.
static LANGUAGE_MARK: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\b(?:german|truefrench)\b"));
// Edition and language words left at the end of a title, as in "World War Z EXTENDED".
static TITLE_TAIL: LazyLock<Regex> = LazyLock::new(|| {
    re(concat!(
        r"(?i)\s+(?:extended(?:\s+(?:cut|edition))?|imax|unrated|uncut|remastered|theatrical(?:\s+cut)?|",
        r"director'?s(?:\s+cut)?|final\s+cut|special\s+edition|german|truefrench|dl|ac3|dubbed)$"
    ))
});
/// Titles that really do end in one of the words above.
const TITLE_TAIL_EXCEPTIONS: &[&str] = &["goodgerman"];
static RESOLUTION: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)\b(?:(2160|1080|720|576|540|480)[pi]|(4k|uhd)|(?:\d{3,4}x(2160|1080|720|576|480)))\b"));
static REMUX: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\b(?:bd)?remux\b"));
static BLURAY: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)\b(?:blu[-_. ]?ray|bd(?:rip|mv|iso|25|50)?|brrip|hd[-_. ]?dvd|uhd[-_. ]?bd)\b"));
static WEB: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)\b(?:web[-_. ]?dl|webdl|web[-_. ]?rip|webrip|web[-_. ]?hd|webcap|web|amzn|nf|dsnp|hmax|atvp|itunes|hulu)\b",
    )
});
static HDTV: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\b(?:hdtv|pdtv|sdtv|dsr|tvrip|hdtvrip)\b"));
static DVD: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\b(?:dvd(?:rip|r|9|5)?|ntsc|pal|xvid(?:vd)?)\b"));
static CODEC: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)\b(?:(x265|h[-_. ]?265|hevc)|(x264|h[-_. ]?264|avc)|(av1)|(xvid|divx)|(mpeg[-_. ]?2|vc[-_. ]?1))\b")
});
static GROUP: LazyLock<Regex> = LazyLock::new(|| re(r"-([A-Za-z0-9]{2,})(?:\[[^\]]+\])?$"));
static PROPER: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\bproper\b"));
static REPACK: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\b(?:repack|rerip)\d?\b"));
static HDR: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)\b(?:hdr(?:10)?(?:\+|plus)?|dv|dovi|dolby[-_. ]?vision|hlg)\b"));
static HARDCODED: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\b(?:hc|korsub|hardsub(?:s|bed)?|hardcoded)\b"));
static THREE_D: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\b(?:3d|sbs|h[-_. ]?sbs|half[-_. ]?ou)\b"));
static EXTENSION: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\.(?:mkv|mp4|avi|m4v|ts|wmv|mov|nzb|par2|rar)$"));
/// Things that are not part of a group name even though they follow a dash.
const NOT_A_GROUP: &[&str] = &["DL", "RIP", "HD", "DTS", "HDR", "X264", "X265", "H264", "H265", "RAY", "5"];

/// Parse a movie release name. Returns `None` when no title can be read from it.
pub fn parse_movie(name: &str) -> Option<ParsedRelease> {
    let name = EXTENSION.replace(name.trim(), "");
    let name = WEBSITE_PREFIX.replace(name.as_ref(), "");
    let name = name.as_ref();
    // "[Group] Movie Name 2019": the group in front is not part of the title. "[REC] 2007" and
    // "[Movie Name] [2019]" have their title in the brackets: nothing but a year is left after them.
    if let Some(bracket) = LEADING_BRACKET.find(name) {
        let inside = bracket.as_str().trim().trim_start_matches('[').split(']').next().unwrap_or("").trim();
        let is_year = |text: &str| text.len() == 4 && text.parse::<u32>().is_ok_and(|y| (1880..=2099).contains(&y));
        if !is_year(inside)
            && !inside.eq_ignore_ascii_case("rec")
            && let Some(mut parsed) = parse_movie_name(&name[bracket.end()..], name)
            && !(parsed.year.is_none() && is_year(&parsed.title))
        {
            let names_group = !inside.is_empty()
                && !inside.chars().all(|c| c.is_ascii_digit())
                && quality::parse(inside) == quality::parse("");
            if parsed.release_group.is_none() && names_group {
                parsed.release_group = Some(inside.to_string());
            }
            return Some(parsed);
        }
    }
    parse_movie_name(name, name)
}

/// `name` is what the title is read from, `full_name` what the quality is read from.
fn parse_movie_name(name: &str, full_name: &str) -> Option<ParsedRelease> {
    // The title ends at the release year. Without a year it ends at the first quality word.
    let year_match = last_year(name);
    let mut year = year_match.and_then(|(start, end)| name[start..end].parse::<i32>().ok());
    let first_marker =
        |text: &str, patterns: &[&Regex]| patterns.iter().filter_map(|r| r.find(text)).map(|m| m.start()).min();
    let mut title_start = 0;
    let title_end = match year_match {
        // "(1995) Movie Name": the year comes first and the title follows it — unless quality
        // markers follow immediately ("1917.1080p.BluRay.x264-GRP"), where the number is the title.
        Some((year_start, year_end)) if clean_title(&name[..year_start]).is_empty() => {
            let after = &name[year_end..];
            let marker =
                first_marker(after, &[&RESOLUTION, &REMUX, &BLURAY, &WEB, &HDTV, &DVD, &CODEC, &LANGUAGE_MARK]);
            let candidate_end = year_end + marker.unwrap_or(after.len());
            // "(1995) Web of Lies": a number in brackets is a year, and "Web" is a word of the title.
            let in_brackets = name[..year_start].ends_with(['(', '[']);
            if !in_brackets && marker.is_some() && clean_title(&name[year_end..candidate_end]).is_empty() {
                year = None;
                year_end
            } else {
                title_start = year_end;
                year_end
                    + first_marker(after, &[&RESOLUTION, &CODEC, &STRICT_SOURCE, &LANGUAGE_MARK]).unwrap_or(after.len())
            }
        }
        Some((year_start, _)) => {
            // A resolution, codec, source or language before the year means the year sits among the
            // release details ("Film.German.BluRay.x264.2019-GRP"), so the title ends at that word.
            // Everyday words such as "Web" and "Cam" are not used here: they can be part of a title.
            let before = &name[..year_start];
            first_marker(before, &[&RESOLUTION, &CODEC, &STRICT_SOURCE]).unwrap_or(year_start)
        }
        None => [first_marker(name, &[&RESOLUTION, &REMUX, &BLURAY, &WEB, &HDTV, &DVD, &CODEC]), complete_mark(name)]
            .into_iter()
            .flatten()
            .min()?,
    };
    let title = trim_title_tail(&clean_title(&name[title_start..title_end]));
    if title.is_empty() {
        return None;
    }
    // Everything after the title describes the release. Looking only there keeps
    // words in the title ("Cam", "TS", "Web of Lies") from being read as a source.
    Some(details(title, year, full_name, &name[title_end..]))
}

/// Where a name says the release is complete ("Film Complete 1080p", "Film Complete Collection").
/// The word is part of many titles too, such as "A Complete Unknown".
fn complete_mark(name: &str) -> Option<usize> {
    COMPLETE.find_iter(name).map(|m| m.start()).find(|start| {
        let after = name[*start..].to_lowercase();
        let rest = after
            .split_once("complete")
            .map_or("", |(_, rest)| rest)
            .trim_start_matches(|c: char| !c.is_alphanumeric());
        rest.is_empty()
            || ["series", "collection", "season", "saga", "trilogy", "box"].iter().any(|word| rest.starts_with(word))
            || [&RESOLUTION, &REMUX, &BLURAY, &WEB, &HDTV, &DVD, &CODEC]
                .iter()
                .any(|mark| mark.find(rest).is_some_and(|m| m.start() == 0))
    })
}

/// Whether a name says the picture is HDR or Dolby Vision.
pub fn says_hdr(name: &str) -> bool {
    HDR.is_match(name)
}

/// Read the quality from the whole name, and the codec, group and flags from the part after the title.
fn details(title: String, year: Option<i32>, full_name: &str, rest: &str) -> ParsedRelease {
    let quality = quality::parse(full_name);
    let resolution = ["2160", "1080", "720", "480"].iter().find(|r| quality.contains(*r)).and_then(|r| r.parse().ok());
    let source = match quality.split('-').next().unwrap_or("") {
        "Remux" => Source::Remux,
        "Bluray" | "BR" => Source::Bluray,
        "WEB" => Source::Web,
        "HDTV" | "SDTV" | "Raw" => Source::Hdtv,
        "DVD" => Source::Dvd,
        "CAM" => Source::Cam,
        _ => Source::Unknown,
    };

    let video_codec = CODEC.captures(rest).map(|c| {
        if c.get(1).is_some() {
            "h265"
        } else if c.get(2).is_some() {
            "h264"
        } else if c.get(3).is_some() {
            "av1"
        } else if c.get(4).is_some() {
            "xvid"
        } else {
            "mpeg2"
        }
    });

    let release_group = GROUP
        .captures(rest)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())
        .filter(|g| !NOT_A_GROUP.contains(&g.to_uppercase().as_str()) && !g.chars().all(|c| c.is_ascii_digit()));

    ParsedRelease {
        title,
        year,
        source,
        resolution,
        quality,
        video_codec,
        release_group,
        proper: PROPER.is_match(rest),
        repack: REPACK.is_match(rest),
        hdr: HDR.is_match(rest),
        hardcoded_subs: HARDCODED.is_match(rest),
        three_d: THREE_D.is_match(rest),
    }
}

/// The quality a release name or file name states. See [`quality`] for the rules.
pub fn parse_quality(name: &str) -> &'static str {
    quality::parse(name)
}

/// An episode release: which episodes it holds, and the usual release details.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedEpisode {
    pub season: u32,
    /// Episode numbers in the release. Empty for a whole season.
    pub episodes: Vec<u32>,
    /// A season pack: `S01` with no episode number.
    pub full_season: bool,
    /// Title, quality and the rest. `release.year` is a year written in the series name, such as "Doctor Who 2005".
    pub release: ParsedRelease,
    /// The day of a daily show, as `2026-11-27`, when the release names a day and no episode
    /// number: "The.Daily.Show.2026.11.27.1080p". `season` is then 0 and `episodes` is empty.
    pub air_date: Option<String>,
}

// S01E02, S01E02E03, S01E02-E03, S01E02-03-04, s1e2, S01E02v2, S06E01b. The episode list may repeat.
static SEASON_EPISODE: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)(?:^|[\s._\[(-])S(\d{1,4})((?:[-._ ]?E\d{1,4})+)((?:-\d{1,4})*)(?:v\d|[a-d])?(?:$|[\s._\])-])")
});
// 1x02, 01x02, 2x04x05, 1x02-04
static CROSS: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)(?:^|[\s._\[(-])(\d{1,4})((?:x\d{2,3})+)(?:-(\d{2,3}))?(?:$|[\s._\])-])"));
// "Season 1 Episode 5", "Season 01 Episode 05-06"
static SEASON_WORD_EPISODE: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)(?:^|[\s._\[(-])Season[\s._]?(\d{1,4})[\s._]+Episode[\s._]?(\d{1,4})(?:-(\d{1,4}))?(?:$|[\s._\])-])")
});
// 2026.11.27 or 2026-11-27: the day of a daily show.
static DAILY: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?:^|[\s._\[(-])((?:19|20)\d{2})[\s._-](0[1-9]|1[0-2])[\s._-](0[1-9]|[12]\d|3[01])(?:$|[\s._\])-])")
});
// S01 alone, or "Season 1": a whole season.
static SEASON_ONLY: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)(?:^|[\s._\[(-])(?:S(\d{1,4})|Season[\s._]?(\d{1,4}))(?:$|[\s._\])-])"));
static EPISODE_NUMBER: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)E(\d{1,4})"));
static NUMBER: LazyLock<Regex> = LazyLock::new(|| re(r"\d{1,4}"));
// A release group or site in brackets in front of the name: "[Group] Series - S01E02".
static LEADING_BRACKET: LazyLock<Regex> = LazyLock::new(|| re(r"^\s*\[[^\]]*\]\s*[-_. ]*"));

/// The seasons a pack release holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackSeasons {
    /// One whole season: "Show.S02.1080p", "Show Season 2".
    One(i64),
    /// Several whole seasons: "Show.S01-S03", "Show Seasons 1-3".
    Span(i64, i64),
    /// The whole series: "Show Complete Series", "Show.Complete.1080p".
    All,
}

impl PackSeasons {
    pub fn holds(&self, season: i64) -> bool {
        match *self {
            PackSeasons::One(one) => one == season,
            PackSeasons::Span(first, last) => (first..=last).contains(&season),
            PackSeasons::All => season > 0,
        }
    }
}

// "S01-S03", "S1 - S3", "S01 to S03", or "S01-03" written tight. "Title S2 - 07" is an anime
// episode (season 2, episode 7), not seasons 2 to 7.
static SEASON_SPAN: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)(?:^|[\s._\[(-])S(?:(\d{1,2})[\s._]*(?:-|to)[\s._]*S(\d{1,2})|(\d{1,2})-(\d{1,2}))(?:$|[\s._\])+-])")
});
// "Seasons 1-3", "Season 1 - 3", "Season 1 to 3".
static SEASON_WORD_SPAN: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)(?:^|[\s._\[(-])Seasons?[\s._]*(\d{1,2})[\s._]*(?:-|to)[\s._]*(\d{1,2})(?:$|[\s._\])-])")
});
// "Complete Series", "Complete Collection", "Complete" on its own.
static COMPLETE: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)(?:^|[\s._\[(-])(?:The[\s._]+)?Complete(?:[\s._]+(?:Series|Collection|Seasons))?(?:$|[\s._\])-])")
});

/// The seasons a release name says it holds whole, and where in the name that is said, so that
/// what comes before it is the series name. `None` for a release of single episodes.
pub fn pack_seasons(release_title: &str) -> Option<(PackSeasons, usize)> {
    let start = |m: regex::Match| m.start() + usize::from(m.as_str().starts_with([' ', '.', '_', '[', '(', '-']));
    for pattern in [&*SEASON_SPAN, &*SEASON_WORD_SPAN] {
        if let Some(c) = pattern.captures(release_title) {
            // Written tight, both numbers have the same width ("S1-3", "S01-04"); "S2-07" is
            // episode 7 of season 2 the anime way.
            if let (Some(first), Some(last)) = (c.get(3), c.get(4))
                && first.as_str().len() != last.as_str().len()
            {
                continue;
            }
            let first = c.get(1).or(c.get(3))?.as_str().parse::<i64>().ok()?;
            let last = c.get(2).or(c.get(4))?.as_str().parse::<i64>().ok()?;
            if last > first {
                return Some((PackSeasons::Span(first, last), start(c.get(0)?)));
            }
        }
    }
    if let Some(parsed) = parse_episode(release_title) {
        // "Title S2 - 07" is episode 7 of season 2 the anime way, not all of season 2.
        let anime_episode =
            crate::parse_anime(release_title).is_some_and(|p| p.season.is_some() && !p.episodes.is_empty());
        if parsed.full_season && parsed.air_date.is_none() && !anime_episode {
            // The series name is what the reader found before the season.
            let at = release_title.len() - release_title.trim_start().len();
            return Some((PackSeasons::One(i64::from(parsed.season)), at));
        }
        return None;
    }
    let c = COMPLETE.find(release_title)?;
    Some((PackSeasons::All, start(c)))
}

// An episode number just before a season word: "#05 ", "Ep05 ", "E05 ", " - 05 ", with "v2" allowed.
static EPISODE_BEFORE_SEASON: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)(?:#\s*|(?:^|[\s._])Ep(?:isode)?\.?\s*|(?:^|[\s._])E|[\s._]-[\s._]*)(\d{1,4})(?:v\d)?[\s._]*$")
});
// A bare number of two or three digits just before a season word: "Title 05 S01".
static BARE_BEFORE_SEASON: LazyLock<Regex> = LazyLock::new(|| re(r"(?:^|[\s._])(\d{2,3})(?:v\d)?[\s._]*$"));
// An episode number just after a season word: " - 05", " #05", " Ep05", " - E06", " - Episode 01",
// or a bare " 05". A tight "-04" is a span of seasons ("S01-04"), not an episode.
static EPISODE_AFTER_SEASON: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)^(?P<sep>\s+-\s+|[\s._]*#\s*|[\s._]+)?(?P<ep>Ep(?:isode)?\.?\s*|E)?(?P<n>\d{1,4})(?:v\d)?(?:$|[\s._\[\]()-])",
    )
});

/// The episode number standing right beside a season word without its own "E", and where the
/// title ends. The season word runs from `start` to `end` in `name`. A year is no episode.
/// A bare number before the season counts only in a name with a group in brackets in front,
/// so that a series named with a number ("Made Up Show 100 S01") is still a season.
fn episode_beside_season(name: &str, start: usize, end: usize, grouped: bool) -> Option<(u32, usize)> {
    let not_year = |n: &u32| !(1900..=2100).contains(n);
    let before = &name[..start];
    if let Some(c) = EPISODE_BEFORE_SEASON.captures(before) {
        if let Some(episode) = c.get(1)?.as_str().parse().ok().filter(not_year) {
            return Some((episode, c.get(0)?.start()));
        }
    } else if grouped && let Some(c) = BARE_BEFORE_SEASON.captures(before) {
        // "Mobile Suit Gundam 00 S01": a 0 is part of the name, not an episode.
        if let Some(episode) = c.get(1)?.as_str().parse::<u32>().ok().filter(|n| *n > 0) {
            return Some((episode, c.get(0)?.start()));
        }
    }
    let c = EPISODE_AFTER_SEASON.captures(&name[end..])?;
    let marked = c.name("ep").is_some() || c.name("sep").is_some_and(|m| m.as_str().contains(['#', '-']));
    if !marked && !grouped {
        return None;
    }
    let episode = c.name("n")?.as_str().parse().ok().filter(not_year)?;
    Some((episode, start))
}

// A season marker at the end of a series name: "Title IV", "Title 3", "Title 2nd Season",
// "Title Season 2", "Title S2". "Part 2" is left out: it is often the second half of one season.
static NAME_SEASON: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)^(?P<base>.+?)[\s._:-]+(?:(?P<roman>II|III|IV|V|VI|VII|VIII|IX|X)|(?P<digit>[2-9])|(?P<nth>\d{1,2})(?:st|nd|rd|th)[\s._]+Season|Season[\s._]+(?P<word>\d{1,2})|S(?P<s>\d{1,2}))$",
    )
});

// "Title 05 S01 (29)": an episode, its season, and in brackets its number from the first episode.
static ABSOLUTE_AFTER_SEASON: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)(?:^|[\s._#])\d{1,4}[\s._]+S\d{1,2}[\s._]+\((\d{1,4})\)"));

/// The episode number counted from the first episode, when a release writes it in brackets after
/// its season and episode: 29 in "[Group] Made Up Show 05 S01 (29) (WEB-DL 1080p)". Some groups
/// count each part of a long season as its own season 1, and the number in brackets is the one
/// that tells the episode.
pub fn absolute_in_brackets(name: &str) -> Option<u32> {
    ABSOLUTE_AFTER_SEASON.captures(name)?.get(1)?.as_str().parse().ok().filter(|n| *n > 0)
}

/// The season a release's series name stands for, when it is one of the series' names with a
/// season marker at its end: "Made Up Show IV" is season 4 when "Made Up Show" is a name of the
/// series. Anime is often posted under such a name with its episodes counted inside that season
/// ("Made Up Show IV - 12" is season 4 episode 12). `None` when the name carries no marker, or
/// what comes before the marker is not a name of the series.
pub fn season_named(series: &str, known: &[&str]) -> Option<u32> {
    let c = NAME_SEASON.captures(series.trim())?;
    let base = normalize_title(&c["base"]);
    if base.is_empty() || !known.iter().any(|name| normalize_title(name) == base) {
        return None;
    }
    if let Some(roman) = c.name("roman") {
        return ["ii", "iii", "iv", "v", "vi", "vii", "viii", "ix", "x"]
            .iter()
            .position(|r| roman.as_str().eq_ignore_ascii_case(r))
            .map(|index| index as u32 + 2);
    }
    ["digit", "nth", "word", "s"].iter().find_map(|key| c.name(key)).and_then(|m| m.as_str().parse().ok())
}

/// Parse an episode or season release name. Returns `None` when it names no season.
pub fn parse_episode(name: &str) -> Option<ParsedEpisode> {
    let name = EXTENSION.replace(name.trim(), "");
    let name = WEBSITE_PREFIX.replace(name.as_ref(), "");
    // A group in brackets in front marks the anime way of naming, where "Title 05 S01" is an episode.
    let grouped = LEADING_BRACKET.is_match(name.as_ref());
    let name = LEADING_BRACKET.replace(name.as_ref(), "");
    let name = name.as_ref();
    // Where a match starts, after its leading separator.
    let start_of =
        |whole: regex::Match| whole.start() + usize::from(whole.as_str().starts_with([' ', '.', '_', '[', '(', '-']));
    let range =
        |first: u32, last: u32| if last > first && last - first < 100 { (first..=last).collect() } else { vec![first] };

    let mut air_date = None;
    let (token_start, season, episodes, full_season) = if let Some(c) = SEASON_EPISODE.captures(name) {
        let season = c.get(1)?.as_str().parse().ok()?;
        let mut episodes: Vec<u32> =
            EPISODE_NUMBER.captures_iter(c.get(2)?.as_str()).filter_map(|e| e.get(1)?.as_str().parse().ok()).collect();
        // "S01E02-E04" names a range, unlike "S01E02E04".
        if let [first, last] = episodes[..]
            && c.get(2)?.as_str().contains('-')
        {
            episodes = range(first, last);
        }
        // "S01E02-04" names a range too, and "S01E01-02-03" a list.
        let tail: Vec<u32> =
            NUMBER.find_iter(c.get(3).map_or("", |m| m.as_str())).filter_map(|n| n.as_str().parse().ok()).collect();
        if let (Some(&first), [last]) = (episodes.last(), &tail[..]) {
            episodes.extend(range(first, *last).into_iter().skip(1));
        } else {
            episodes.extend(tail);
        }
        episodes.sort_unstable();
        episodes.dedup();
        (start_of(c.get(0)?), season, episodes, false)
    } else if let Some(c) = SEASON_WORD_EPISODE.captures(name) {
        let first: u32 = c.get(2)?.as_str().parse().ok()?;
        let episodes = match c.get(3).and_then(|m| m.as_str().parse::<u32>().ok()) {
            Some(last) => range(first, last),
            None => vec![first],
        };
        (start_of(c.get(0)?), c.get(1)?.as_str().parse().ok()?, episodes, false)
    } else if let Some(c) = CROSS.captures(name).filter(|c| !is_picture_size(&c[1])) {
        let mut episodes: Vec<u32> =
            NUMBER.find_iter(c.get(2)?.as_str()).filter_map(|n| n.as_str().parse().ok()).collect();
        if let (Some(&first), Some(last)) = (episodes.last(), c.get(3).and_then(|m| m.as_str().parse::<u32>().ok())) {
            episodes.extend(range(first, last).into_iter().skip(1));
        }
        episodes.sort_unstable();
        episodes.dedup();
        (start_of(c.get(0)?), c.get(1)?.as_str().parse().ok()?, episodes, false)
    } else if let Some(c) = DAILY.captures(name) {
        // A day and no episode number: a talk show or the news.
        air_date = Some(format!("{}-{}-{}", &c[1], &c[2], &c[3]));
        (start_of(c.get(0)?), 0, vec![], false)
    } else {
        let c = SEASON_ONLY.captures(name)?;
        let number = c.get(1).or(c.get(2))?;
        // The season word starts where the match does, after its leading separator.
        let whole = c.get(0)?;
        let start = whole.start() + usize::from(whole.as_str().starts_with([' ', '.', '_', '[', '(', '-']));
        let season = number.as_str().parse().ok()?;
        // An episode number right beside the season word makes it one episode, not the season:
        // "Title #05 S01", "Title - 05 S01", "Title 05 S01", "Title S01 - 05", "Title Season 1 05".
        match episode_beside_season(name, start, number.end(), grouped) {
            Some((episode, title_end)) => (title_end.min(start), season, vec![episode], false),
            None => (start, season, vec![], true),
        }
    };

    let before = &name[..token_start];
    let year = last_year(before).and_then(|(start, end)| before[start..end].parse::<i32>().ok());
    // A file inside its series folder often has no title of its own; that is still an episode.
    let title = clean_title(before);
    // In "Show.2026.11.27" the year belongs to the day, not to the name of the show.
    let year = if air_date.is_some() { None } else { year };
    Some(ParsedEpisode {
        season,
        episodes,
        full_season,
        release: details(title, year, name, &name[token_start..]),
        air_date,
    })
}

/// Where the last stand-alone year (1900 to 2099) sits in the name. The last one is the
/// release year, so "2001 A Space Odyssey 1968" and "Blade Runner 2049 2017" come out right.
fn last_year(name: &str) -> Option<(usize, usize)> {
    let is_edge = |c: Option<char>| c.is_none_or(|c| matches!(c, ' ' | '.' | '_' | '-' | '(' | ')' | '[' | ']'));
    YEAR.find_iter(name)
        .filter(|m| is_edge(name[..m.start()].chars().next_back()) && is_edge(name[m.end()..].chars().next()))
        .map(|m| (m.start(), m.end()))
        .last()
}

/// Drop edition and language words from the end of a title.
fn trim_title_tail(title: &str) -> String {
    let mut title = title.to_string();
    loop {
        if TITLE_TAIL_EXCEPTIONS.contains(&normalize_title(&title).as_str()) {
            return title;
        }
        let trimmed = TITLE_TAIL.replace(&title, "").into_owned();
        if trimmed == title || trimmed.is_empty() {
            return title;
        }
        title = trimmed;
    }
}

fn clean_title(raw: &str) -> String {
    let spaced: String =
        raw.chars().map(|c| if matches!(c, '.' | '_' | '(' | '[' | ')' | ']') { ' ' } else { c }).collect();
    spaced
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_matches(|c: char| c == '-' || c.is_whitespace())
        .to_string()
}

/// A title reduced to what must match: lower case letters and digits, no articles
/// or punctuation, `&` as `and`. "The Lord of the Rings: The Two Towers" and
/// "lord.of.the.rings.the.two.towers" compare equal.
/// "1280" in "1280x720" is a picture size, not a season. A season of three or four digits is a
/// year, as some shows number their seasons.
fn is_picture_size(season: &str) -> bool {
    season.len() >= 3 && !season.parse::<u32>().is_ok_and(|year| (1900..=2100).contains(&year))
}

pub fn normalize_title(title: &str) -> String {
    let lower = title.to_lowercase().replace('&', " and ");
    let words: Vec<String> =
        lower.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(fold_accents).collect();
    let skip_leading = usize::from(words.len() > 1 && matches!(words[0].as_str(), "the" | "a" | "an"));
    words[skip_leading..].concat()
}

/// Letters with accents as the ones without; for a word in small letters.
pub fn fold_accents(word: &str) -> String {
    let mut out = String::with_capacity(word.len());
    for c in word.chars() {
        match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => out.push('a'),
            'æ' => out.push_str("ae"),
            'ç' | 'ć' | 'č' => out.push('c'),
            'ď' | 'đ' => out.push('d'),
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => out.push('e'),
            'ğ' | 'ģ' => out.push('g'),
            'ì' | 'í' | 'î' | 'ï' | 'ī' | 'ĭ' | 'į' | 'ı' => out.push('i'),
            'ł' => out.push('l'),
            'ñ' | 'ń' | 'ň' => out.push('n'),
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => out.push('o'),
            'œ' => out.push_str("oe"),
            'ř' => out.push('r'),
            'ś' | 'š' | 'ş' => out.push('s'),
            'ß' => out.push_str("ss"),
            'ť' | 'ț' => out.push('t'),
            'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => out.push('u'),
            'ý' | 'ÿ' => out.push('y'),
            'ź' | 'ż' | 'ž' => out.push('z'),
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(name: &str) -> ParsedRelease {
        parse_movie(name).unwrap_or_else(|| panic!("could not parse {name}"))
    }

    #[test]
    fn common_scene_and_p2p_names() {
        let r = p("The.Matrix.1999.1080p.BluRay.x264-GROUP");
        assert_eq!((r.title.as_str(), r.year), ("The Matrix", Some(1999)));
        assert_eq!(
            (r.quality, r.video_codec, r.release_group.as_deref()),
            ("Bluray-1080p", Some("h264"), Some("GROUP"))
        );

        let r = p("Dune.Part.Two.2024.2160p.WEB-DL.DDP5.1.Atmos.DV.HDR.H.265-FLUX");
        assert_eq!((r.title.as_str(), r.year, r.quality), ("Dune Part Two", Some(2024), "WEB-2160p"));
        assert_eq!((r.video_codec, r.hdr, r.release_group.as_deref()), (Some("h265"), true, Some("FLUX")));

        let r = p("Oppenheimer (2023) 1080p UHD BluRay REMUX HEVC TrueHD 7.1 Atmos-FraMeSToR");
        assert_eq!((r.title.as_str(), r.quality), ("Oppenheimer", "Remux-1080p"));

        let r = p("Heat 1995 2160p UHD BluRay REMUX DV HDR HEVC DTS-HD MA 5.1-GRP");
        assert_eq!(r.quality, "Remux-2160p");

        let r = p("Parasite.2019.KOREAN.720p.HDTV.x264-ABC.mkv");
        assert_eq!((r.title.as_str(), r.quality, r.release_group.as_deref()), ("Parasite", "HDTV-720p", Some("ABC")));

        let r = p("Some.Movie.2021.AMZN.WEBRip.x265-XYZ");
        assert_eq!(r.quality, "WEB-480p");

        let r = p("Alien.1979.Directors.Cut.DVDRip.XviD-OLD");
        assert_eq!((r.quality, r.video_codec), ("DVD", Some("xvid")));
    }

    #[test]
    fn years_inside_titles() {
        let r = p("Blade.Runner.2049.2017.1080p.BluRay.x264-SPARKS");
        assert_eq!((r.title.as_str(), r.year), ("Blade Runner 2049", Some(2017)));
        let r = p("2001.A.Space.Odyssey.1968.2160p.UHD.BluRay.x265-TERMiNAL");
        assert_eq!((r.title.as_str(), r.year, r.quality), ("2001 A Space Odyssey", Some(1968), "Bluray-2160p"));
        let r = p("1917.2019.1080p.WEB-DL.H264-GRP");
        assert_eq!((r.title.as_str(), r.year), ("1917", Some(2019)));
        let r = p("1917.1080p.BluRay.x264-GRP");
        assert_eq!((r.title.as_str(), r.year), ("1917", None));
        let r = p("[SubsPlease] Made Up Anime Complete Series (1080p)");
        assert_eq!((r.title.as_str(), r.release_group.as_deref()), ("Made Up Anime", Some("SubsPlease")));
        assert_eq!(normalize_title("Shōgun"), "shogun");
        assert_eq!(parse_episode("Show.1x02-04.720p.WEB-DL").unwrap().episodes, [2, 3, 4]);
    }

    #[test]
    fn words_in_the_title_are_not_read_as_a_source() {
        let r = p("Cam.2018.1080p.NF.WEB-DL.x264-NTG");
        assert_eq!((r.title.as_str(), r.quality), ("Cam", "WEB-1080p"));
        let r = p("The.Web.of.Lies.2020.720p.BluRay.x264-AAA");
        assert_eq!((r.title.as_str(), r.quality), ("The Web of Lies", "Bluray-720p"));
    }

    #[test]
    fn cam_screeners_and_flags() {
        assert_eq!(p("New.Film.2026.HDCAM.x264-BAD").quality, "CAM");
        assert_eq!(p("New.Film.2026.1080p.TELESYNC.x264-BAD").quality, "CAM");
        assert_eq!(p("New.Film.2026.DVDScr.XviD-BAD").quality, "CAM");
        let r = p("New.Film.2026.PROPER.1080p.WEB.h264-GOOD");
        assert!(r.proper && !r.repack);
        let r = p("New.Film.2026.REPACK.720p.WEB.h264-GOOD");
        assert!(r.repack);
        assert!(p("New.Film.2026.1080p.HC.WEBRip.x264-SUBS").hardcoded_subs);
        assert!(p("New.Film.2026.3D.HSBS.1080p.BluRay.x264-DEEP").three_d);
    }

    #[test]
    fn names_without_a_year_or_a_group() {
        let r = p("Some.Old.Film.720p.BluRay.x264");
        assert_eq!((r.title.as_str(), r.year, r.release_group), ("Some Old Film", None, None));
        let r = p("Movie.2020.1080p.WEB-DL");
        assert_eq!((r.quality, r.release_group), ("WEB-1080p", None));
        assert!(parse_movie("just some words").is_none());
        assert!(parse_movie("1080p.BluRay.x264-GRP").is_none());
    }

    #[test]
    fn episode_names() {
        let e = parse_episode("Breaking.Bad.S01E02.1080p.BluRay.x264-GRP").unwrap();
        assert_eq!(
            (e.release.title.as_str(), e.season, e.episodes.as_slice(), e.full_season),
            ("Breaking Bad", 1, &[2][..], false)
        );
        assert_eq!((e.release.quality, e.release.release_group.as_deref()), ("Bluray-1080p", Some("GRP")));

        let e = parse_episode("the.office.us.s05e14e15.720p.web-dl.h264-abc").unwrap();
        assert_eq!((e.release.title.as_str(), e.season, e.episodes.as_slice()), ("the office us", 5, &[14, 15][..]));
        assert_eq!(parse_episode("Show.S02E01-E03.720p.HDTV.x264-G").unwrap().episodes, [1, 2, 3]);
        assert_eq!(parse_episode("Show.S02E01-03.720p.HDTV.x264-G").unwrap().episodes, [1, 2, 3]);
        assert_eq!(
            parse_episode("Show S2 E4 720p HDTV").unwrap().episodes,
            [4],
            "a space between season and episode is read too"
        );

        let e = parse_episode("Doctor.Who.2005.S13E01.1080p.WEB.H264-GRP").unwrap();
        assert_eq!((e.release.title.as_str(), e.release.year, e.season), ("Doctor Who 2005", Some(2005), 13));

        let e = parse_episode("Show Name - 3x07 - Episode Title [720p WEB-DL]").unwrap();
        assert_eq!(
            (e.release.title.as_str(), e.season, e.episodes.as_slice(), e.release.quality),
            ("Show Name", 3, &[7][..], "WEB-720p")
        );

        let e = parse_episode("Severance.S02.2160p.ATVP.WEB-DL.DV.H.265-FLUX").unwrap();
        assert_eq!((e.release.title.as_str(), e.season, e.full_season, e.episodes.len()), ("Severance", 2, true, 0));
        assert_eq!(e.release.quality, "WEB-2160p");
        let e = parse_episode("Some Show Season 4 1080p BluRay x265-PACK").unwrap();
        assert_eq!((e.release.title.as_str(), e.season, e.full_season), ("Some Show", 4, true));

        assert!(parse_episode("The.Matrix.1999.1080p.BluRay.x264-GROUP").is_none());
        // A file inside its series folder has no title; it is still read as an episode.
        let e = parse_episode("S01E01.1080p.WEB-G").unwrap();
        assert_eq!((e.release.title.as_str(), e.season, e.episodes.as_slice()), ("", 1, &[1][..]));
        assert_eq!(parse_episode("[Group] Show Name - S01E27 - Title").unwrap().release.title, "Show Name");
        assert_eq!(parse_episode("Show Season 01 Episode 05-06 720p").unwrap().episodes, [5, 6]);
        assert_eq!(parse_episode("Show - S01E01-02-03").unwrap().episodes, [1, 2, 3]);
        assert_eq!(parse_episode("2x04x05.720p.BluRay-G").unwrap().episodes, [4, 5]);
        assert_eq!(parse_episode("Show.S06E01b.Part.2.1080p.WEB-DL-G").unwrap().episodes, [1]);
    }

    #[test]
    fn every_quality_name_is_known() {
        for name in [
            "A.2020.2160p.BluRay.REMUX-G",
            "A.2020.2160p.BluRay-G",
            "A.2020.2160p.WEB-G",
            "A.2020.2160p.HDTV-G",
            "A.2020.1080p.REMUX-G",
            "A.2020.1080p.BluRay-G",
            "A.2020.1080p.WEB-G",
            "A.2020.1080p.HDTV-G",
            "A.2020.720p.BluRay-G",
            "A.2020.720p.WEB-G",
            "A.2020.720p.HDTV-G",
            "A.2020.480p.BluRay-G",
            "A.2020.480p.WEB-G",
            "A.2020.DVDRip-G",
            "A.2020.HDTV-G",
            "A.2020.CAM-G",
            "A.2020.x264-G",
        ] {
            assert!(QUALITIES.contains(&p(name).quality), "{name}");
        }
    }

    #[test]
    fn titles_compare_without_punctuation_articles_or_accents() {
        assert_eq!(
            normalize_title("The Lord of the Rings: The Two Towers"),
            normalize_title("lord.of.the.rings.the.two.towers")
        );
        assert_eq!(normalize_title("Amélie"), "amelie");
        assert_eq!(normalize_title("Fast & Furious"), normalize_title("Fast and Furious"));
        assert_eq!(normalize_title("The"), "the");
        assert_ne!(normalize_title("Alien"), normalize_title("Aliens"));
    }

    #[test]
    fn the_seasons_a_pack_holds_are_read_and_an_anime_episode_is_not_a_span() {
        let seasons = |name: &str| pack_seasons(name).map(|p| p.0);
        assert_eq!(seasons("Made.Up.Show.S01-S03.1080p"), Some(PackSeasons::Span(1, 3)));
        assert_eq!(seasons("Made.Up.Show.S01-03.1080p"), Some(PackSeasons::Span(1, 3)));
        assert_eq!(seasons("Made Up Show S1 - S3 720p"), Some(PackSeasons::Span(1, 3)));
        assert_eq!(seasons("Made Up Show Seasons 1 to 4"), Some(PackSeasons::Span(1, 4)));
        assert_eq!(seasons("[Group] Made Up Anime S2 - 07 (1080p)"), None);
        assert_eq!(seasons("Made.Up.Anime.S02.1080p.WEB-DL.x264-GRP"), Some(PackSeasons::One(2)));
        assert_eq!(seasons("[Group] Made Up Anime S2 (BD 1080p)"), Some(PackSeasons::One(2)));
        assert_eq!(seasons("Made Up Show Complete Series 1080p"), Some(PackSeasons::All));
        assert_eq!(seasons("[Group] Made Up Show (S1-3 + Movies + OVA + Specials)"), Some(PackSeasons::Span(1, 3)));
        assert_eq!(seasons("Made Up Show S1-3 1080p"), Some(PackSeasons::Span(1, 3)));
        assert_eq!(seasons("Made.Up.Show.S01-S03.1080p"), Some(PackSeasons::Span(1, 3)));
        assert_eq!(seasons("Made Up Show Seasons 1-3 1080p"), Some(PackSeasons::Span(1, 3)));
        assert_ne!(seasons("[Group] Made Up Show S2-07 [1080p]"), Some(PackSeasons::Span(2, 7)));
        assert_eq!(seasons("Made.Up.Show.S02E03.1080p"), None);
    }

    #[test]
    fn an_episode_number_beside_a_season_word_is_one_episode_and_not_the_season() {
        let read = |name: &str| {
            let p = parse_episode(name).unwrap_or_else(|| panic!("{name} was not read"));
            (p.season, p.episodes, p.full_season)
        };
        let one = |season: u32, episode: u32| (season, vec![episode], false);
        assert_eq!(read("[Moe-Raws] Made Up Show #05 S01 (AT-X 1920x1080 x264 AAC)"), one(1, 5));
        assert_eq!(read("[NanakoRaws] Made Up Show 04 S01 (AT-X 1920x1080 x265 AAC)"), one(1, 4));
        assert_eq!(read("[Group] Made Up Show - 05 S01 [1080p]"), one(1, 5));
        assert_eq!(read("[Group] Made Up Show Ep05 S01 [1080p]"), one(1, 5));
        assert_eq!(read("[Group] Made Up Show 05v2 S01 [1080p]"), one(1, 5));
        assert_eq!(read("[Group] Made Up Show S01 - 05 [1080p]"), one(1, 5));
        assert_eq!(read("[Group] Made Up Show S01 #05 [1080p]"), one(1, 5));
        assert_eq!(read("Made Up Show Season 1 Episode 5 1080p"), one(1, 5));
        assert_eq!(read("[Group] Made Up Show Season 1 05 [1080p]"), one(1, 5));
        // The name stops before the episode number.
        assert_eq!(
            parse_episode("[Moe-Raws] Made Up Show #05 S01 (AT-X 1920x1080)").unwrap().release.title,
            "Made Up Show"
        );
        // Whole seasons stay whole seasons.
        for name in [
            "Made.Up.Show.S01.1080p.BluRay.x264-GRP",
            "Made Up Show S02 2160p WEB-DL",
            "Made.Up.Show.S01.10bit.1080p",
            "Made Up Show 100 S01 1080p BluRay",
            "Made.Up.Show.2019.S01.1080p.WEB",
            "[Group] Made Up Show S2 (BD 1080p)",
            "Made Up Show Season 2 1080p",
            "[Group] Made Up Show 00 S01 [1080p]",
            "[Group] Made Up Show S01-04 (BD 1080p)",
            "Made Up Show S01 04 (1080p BluRay x265)",
            "Made Up Show Season 01-07 BluRay 1080p",
        ] {
            assert!(read(name).2, "{name} must stay a whole season");
        }
    }

    #[test]
    fn a_series_name_with_a_season_marker_stands_for_that_season() {
        let names = ["Made Up Show", "Made Up Show II", "Made Up Show III", "Made Up Show IV"];
        assert_eq!(season_named("Made Up Show IV", &names), Some(4));
        assert_eq!(season_named("Made Up Show II", &names), Some(2));
        assert_eq!(season_named("Made Up Show 3", &names), Some(3));
        assert_eq!(season_named("Made Up Show 2nd Season", &names), Some(2));
        assert_eq!(season_named("Made Up Show Season 3", &names), Some(3));
        assert_eq!(season_named("Made Up Show", &names), None);
        // What comes before the marker must be a name of the series.
        assert_eq!(season_named("Other Show IV", &names), None);
        // A number that is part of the name is no season.
        assert_eq!(season_named("Made Up Show 100", &["Made Up Show 100"]), None);
    }
}

#[cfg(test)]
mod bracket_tests {
    use super::parse_movie;

    #[test]
    fn a_title_in_brackets_is_told_from_a_group_in_brackets() {
        let read = |name: &str| {
            let parsed = parse_movie(name).unwrap_or_else(|| panic!("{name}"));
            (parsed.title, parsed.year, parsed.quality, parsed.release_group)
        };
        let cases = [
            ("[REC] 2007 1080p BluRay x264-GRP", "REC", Some(2007), Some("GRP")),
            ("[Rec] 3 Genesis 2012 1080p BluRay x264", "Rec 3 Genesis", Some(2012), None),
            ("[Movie Name] [2019] [1080p] [BluRay]", "Movie Name", Some(2019), None),
            ("[BluRay 1080p] Made Up Movie 2019", "Made Up Movie", Some(2019), None),
            ("[Group] Made Up Movie 2019 1080p BluRay", "Made Up Movie", Some(2019), Some("Group")),
            ("(1995) Web of Lies 1080p BluRay", "Web of Lies", Some(1995), None),
        ];
        for (name, title, year, group) in cases {
            let found = read(name);
            assert_eq!((found.0.as_str(), found.1, found.3.as_deref()), (title, year, group), "{name}");
            assert_eq!(found.2, "Bluray-1080p", "{name}");
        }
        assert_eq!(read("1917.1080p.BluRay.x264-GRP").0, "1917");
    }

    #[test]
    fn complete_is_a_word_of_a_title_too() {
        assert_eq!(parse_movie("A Complete Unknown 1080p WEB-DL").unwrap().title, "A Complete Unknown");
        assert_eq!(parse_movie("The Complete Walk 720p HDTV").unwrap().title, "The Complete Walk");
        assert_eq!(parse_movie("Made Up Film Complete 1080p BluRay").unwrap().title, "Made Up Film");
        assert_eq!(parse_movie("Made Up Film Complete Collection 1080p BluRay").unwrap().title, "Made Up Film");
    }
}
