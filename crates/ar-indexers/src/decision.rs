//! Decides whether a release may be grabbed for a movie, and how good it is.

use ar_parser::{ParsedRelease, normalize_title, parse_anime, parse_anime_posted, parse_episode, parse_movie};

/// Smaller than this is a sample, a fake or a broken post.
const MIN_MOVIE_BYTES: i64 = 50 * 1024 * 1024;

pub struct Wanted<'a> {
    /// Names the movie goes by: its title and its original title.
    pub names: &'a [&'a str],
    pub year: Option<i64>,
    /// Allowed qualities, best first.
    pub qualities: &'a [String],
    /// How long the movie runs, when known. Used to tell an oversized release.
    pub runtime_minutes: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    pub parsed: Option<ParsedRelease>,
    /// Higher is better. Only meaningful when `rejected` is `None`.
    pub score: i64,
    /// Why the release may not be grabbed, in words an admin can read.
    pub rejected: Option<String>,
}

/// What an oversized release loses. Less than a proper gains, so quality and custom formats
/// still decide first; among otherwise equal releases the one of a normal size wins.
const OVERSIZE_PENALTY: i64 = 50;

/// Megabytes for each minute of running time above which a release is far larger than its
/// quality needs. A remux is a full copy of the disc and is judged against a higher limit.
fn generous_mb_per_minute(quality: &str) -> i64 {
    let remux = quality.to_ascii_lowercase().contains("remux");
    let base = if quality.contains("2160") {
        300
    } else if quality.contains("1080") {
        90
    } else if quality.contains("720") {
        50
    } else {
        30
    };
    if remux { base * 3 } else { base }
}

/// Kilobytes for each minute of running time below which a release cannot hold an episode of
/// its quality: far under what even small encodes use. A "season pack" that small per episode
/// is one episode with a season in its name.
fn meagre_kb_per_minute(quality: &str) -> i64 {
    if quality.contains("2160") {
        6_000
    } else if quality.contains("1080") {
        2_500
    } else if quality.contains("720") {
        1_500
    } else {
        800
    }
}

/// True when the release is much larger than its quality and running time call for.
pub fn is_oversized(quality: &str, size_bytes: i64, runtime_minutes: Option<i64>) -> bool {
    match runtime_minutes {
        Some(minutes) if minutes > 0 && size_bytes > 0 => {
            size_bytes / 1_048_576 > generous_mb_per_minute(quality) * minutes
        }
        _ => false,
    }
}

pub fn evaluate(release_title: &str, size_bytes: i64, wanted: &Wanted) -> Verdict {
    let Some(parsed) = parse_movie(release_title) else {
        return Verdict { parsed: None, score: 0, rejected: Some("The release name could not be read".into()) };
    };
    let reject =
        |reason: String, parsed: ParsedRelease| Verdict { parsed: Some(parsed), score: 0, rejected: Some(reason) };

    let got = normalize_title(&parsed.title);
    if !wanted.names.iter().any(|name| normalize_title(name) == got) {
        return reject(format!("The name “{}” is a different title", parsed.title), parsed);
    }
    // Release years differ by one between countries and sources often enough to allow it.
    if let (Some(want), Some(got)) = (wanted.year, parsed.year)
        && (want - i64::from(got)).abs() > 1
    {
        return reject(format!("The year {got} does not match {want}"), parsed);
    }
    if parsed.hardcoded_subs {
        return reject("It has burned-in subtitles".into(), parsed);
    }
    if parsed.three_d {
        return reject("It is a 3D release".into(), parsed);
    }
    let Some(rank) = wanted.qualities.iter().position(|q| q == parsed.quality) else {
        return reject(format!("{} is not in the quality profile", parsed.quality), parsed);
    };
    if size_bytes > 0 && size_bytes < MIN_MOVIE_BYTES {
        return reject(format!("At {} MB it is too small to be the movie", size_bytes / 1_048_576), parsed);
    }

    // Quality decides first; a proper or repack wins among equals.
    let mut score = (wanted.qualities.len() - rank) as i64 * 1000;
    if parsed.proper || parsed.repack {
        score += 100;
    }
    if is_oversized(parsed.quality, size_bytes, wanted.runtime_minutes) {
        score -= OVERSIZE_PENALTY;
    }
    Verdict { parsed: Some(parsed), score, rejected: None }
}

/// Puts every season pack and multi-episode release below every single episode.
pub const PACK_PENALTY: i64 = 100_000;

/// Smaller than this is a sample or a fake, not an episode.
const MIN_EPISODE_BYTES: i64 = 15 * 1024 * 1024;

pub struct WantedEpisode<'a> {
    /// Names the series goes by.
    pub names: &'a [&'a str],
    /// The year the series started. Releases often write it after the name.
    pub year: Option<i64>,
    pub qualities: &'a [String],
    pub season: i64,
    pub episode: i64,
    /// How long the episode runs, when known.
    pub runtime_minutes: Option<i64>,
    /// The episode's number counted from the first episode of the series. Given for a title in
    /// an anime library, where releases are named `[Group] Title - 12` with no season.
    pub absolute: Option<i64>,
    /// The season and number the episode has in another common ordering of the series. A
    /// release of one episode that is numbered that way is the episode too.
    pub alt: Option<(i64, i64)>,
    /// The day the episode aired, as `2026-11-27`. A daily show's releases are named by the day.
    pub air_date: Option<&'a str>,
}

/// Whether a reason for not taking a release says it is not this episode at all: another
/// episode or season, another day, another series, or no episode named. Such a release was found
/// by a wider search and is shown apart from the releases of the episode.
pub fn is_another_episode(reason: &str) -> bool {
    const OTHER: &[&str] = &[
        "It is season ",
        "It is episode ",
        "It is all of season ",
        "It is the episode of ",
        "It is named by its day",
        "The name “",
        "The release name names no",
    ];
    OTHER.iter().any(|start| reason.starts_with(start))
}

impl WantedEpisode<'_> {
    /// The season and episode as the title page shows them: in the other ordering of the series
    /// when it has one, else in TMDB's.
    pub fn shown(&self) -> (i64, i64) {
        self.alt.unwrap_or((self.season, self.episode))
    }
}

/// Whether a release's name, reduced to what must match, is one of the names of the series.
/// "Doctor Who 2005" is "Doctor Who" when 2005 is its year, and a release that writes two
/// names of the series one after the other, as in "Tempal: Item no Chikara (Overgeared)",
/// is the series too.
fn same_series(title: &str, names: &[&str], year: Option<i64>) -> bool {
    let plain: Vec<String> = names
        .iter()
        .flat_map(|name| [normalize_title(name), plain_name(name)])
        .filter(|name| !name.is_empty())
        .collect();
    // A year in the name may be the first one of the series or that of a later season.
    let this_year = time_year();
    let a_year_of_it = |got_year: i64| year.is_some_and(|first| (first..=this_year + 1).contains(&got_year));
    let matches = |got: &str| {
        plain.iter().any(|name| {
            got == name
                || got.strip_prefix(name.as_str()).is_some_and(|rest| rest.parse::<i64>().is_ok_and(a_year_of_it))
        }) || plain
            .iter()
            .any(|first| got.strip_prefix(first.as_str()).is_some_and(|rest| plain.iter().any(|second| rest == second)))
    };
    name_parts(title).iter().any(|part| matches(&normalize_title(part)) || matches(&plain_name(part)))
}

/// The part of a release name before the first bar: what follows are other names of it.
fn before_bar(name: &str) -> &str {
    name.split(['|', '｜']).next().unwrap_or(name).trim()
}

/// The ways a release writes the series' name: as it is, each name of "A / B / C", the name
/// outside brackets and the one inside: "Kusuriya (The Diaries)".
fn name_parts(title: &str) -> Vec<String> {
    let mut parts = vec![title.to_string()];
    parts.extend(title.split(" / ").flat_map(|piece| piece.split('／')).map(str::to_string));
    if let (Some(open), Some(close)) = (title.find('('), title.rfind(')'))
        && open < close
    {
        parts.push(title[..open].to_string());
        parts.push(title[open + 1..close].to_string());
    }
    parts.retain(|part| !part.trim().is_empty());
    parts
}

/// A name without what releases add to it: a release group in front ("SubsPlease Name"), "The"
/// at the start of each name, a season word at the end ("2nd", "3rd Season", "S2", "Season 2")
/// and an episode number left at the end ("Name 04 S01" reads as "Name 04").
fn plain_name(name: &str) -> String {
    let mut text = name.trim().to_string();
    for group in ar_parser::LEADING_GROUPS {
        let plain = group.replace('-', " ");
        for form in [*group, plain.as_str()] {
            if text.len() > form.len() + 1
                && text.is_char_boundary(form.len())
                && text[..form.len()].eq_ignore_ascii_case(form)
                && text[form.len()..].starts_with(' ')
            {
                text = text[form.len()..].trim().to_string();
            }
        }
    }
    let words: Vec<String> = normalize_words(&text);
    let mut end = words.len();
    loop {
        let before = end;
        if end > 1 && words[end - 1] == "season" && end > 2 && is_season_number(&words[end - 2]) {
            end -= 2;
        } else if end > 1 && (is_season_number(&words[end - 1]) || is_season_marker(&words[end - 1])) {
            end -= 1;
        } else if end > 2 && words[end - 2] == "season" && words[end - 1].chars().all(|c| c.is_ascii_digit()) {
            end -= 2;
        }
        if end == before {
            break;
        }
    }
    words[..end].iter().filter(|w| !matches!(w.as_str(), "the" | "a" | "an")).cloned().collect::<Vec<_>>().concat()
}

/// The words of a name, in lower case.
fn normalize_words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .replace('&', " and ")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// "2nd", "3rd", "4th", or a bare number left at the end of a name ("04").
fn is_season_number(word: &str) -> bool {
    let digits = word.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let suffix = &word[digits.len()..];
    !digits.is_empty()
        && digits.len() <= 4
        && digits.chars().all(|c| c.is_ascii_digit())
        && matches!(suffix, "" | "st" | "nd" | "rd" | "th")
        && !digits.parse::<u32>().is_ok_and(|n| (1900..=2100).contains(&n))
}

/// "s2", "s01".
fn is_season_marker(word: &str) -> bool {
    word.len() >= 2 && word.len() <= 3 && word.starts_with('s') && word[1..].chars().all(|c| c.is_ascii_digit())
}

/// This year, for "a year of the series".
fn time_year() -> i64 {
    let days = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() / 86_400);
    1970 + (days as f64 / 365.2425) as i64
}

pub fn evaluate_episode(release_title: &str, size_bytes: i64, wanted: &WantedEpisode) -> Verdict {
    // "Name - 56 (WEB 1080p) | Other Name S3 | Third Name S3": what follows a bar are other
    // names of the same release, and their season words misled the reader. The first part says it.
    let release_title = before_bar(release_title);
    let Some(parsed) = parse_episode(release_title) else {
        if wanted.absolute.is_some() {
            return evaluate_anime_episode(release_title, size_bytes, wanted);
        }
        return Verdict {
            parsed: None,
            score: 0,
            rejected: Some("The release name names no season or episode".into()),
        };
    };
    // "Title S2 - 07" reads as all of season 2 to the series reader. In an anime library the
    // anime reader knows it as episode 7 of season 2.
    if wanted.absolute.is_some() && parsed.full_season && parse_anime(release_title).is_some_and(|p| p.season.is_some())
    {
        return evaluate_anime_episode(release_title, size_bytes, wanted);
    }
    let release = parsed.release.clone();
    let reject = |reason: String| Verdict { parsed: Some(release.clone()), score: 0, rejected: Some(reason) };

    // "Doctor Who 2005" and "Doctor Who" are the same series when 2005 is its year.
    let matches_name = same_series(&release.title, wanted.names, wanted.year);
    if !matches_name {
        return reject(format!("The name “{}” is a different series", release.title));
    }
    // "Made Up Show II S01E05": a name of the series that stands for a later season counts as
    // that season, and its "S01" is the first of that name.
    let release_season: u32 = match ar_parser::season_named(&release.title, wanted.names) {
        Some(named) if parsed.season <= 1 => named,
        _ => parsed.season,
    };
    // A release named by its day is the episode that aired on that day.
    let by_day = match (&parsed.air_date, wanted.air_date) {
        (Some(day), Some(aired)) if day == aired => true,
        (Some(day), Some(aired)) => return reject(format!("It is the episode of {day}, not of {aired}")),
        (Some(day), None) => return reject(format!("It is named by its day ({day}) and the episode has no day")),
        (None, _) => false,
    };
    // "Made Up Show 05 S01 (29)": in an anime library the number from the first episode, written
    // in brackets, tells the episode, whatever season the group counts it in.
    let bracketed = wanted.absolute.zip(ar_parser::absolute_in_brackets(release_title));
    if let Some((absolute, named)) = bracketed
        && !by_day
        && !parsed.full_season
        && i64::from(named) != absolute
    {
        return reject(format!("It is episode {named}, not episode {absolute}"));
    }
    if !by_day && bracketed.is_none() {
        // The episode is judged in the numbering the title page shows: the other ordering of the
        // series when it has one (TMDB's one long season split as releases count it), else TMDB's.
        let (season, episode) = wanted.shown();
        let names = |number: i64| parsed.episodes.iter().any(|e| i64::from(*e) == number);
        // A whole season holds the episode, unless TMDB counts the seasons another way than
        // releases do: such a pack cannot be placed by TMDB's numbering. A release of several
        // episodes that names it holds it too.
        let in_shown =
            i64::from(release_season) == season && (names(episode) || (parsed.full_season && wanted.alt.is_none()));
        // A release numbered as TMDB numbers it is the episode too. A whole season of TMDB's is
        // not, when releases count the seasons another way: their season 1 is not TMDB's.
        let in_own = wanted.alt.is_some()
            && i64::from(release_season) == wanted.season
            && !parsed.full_season
            && names(wanted.episode);
        if !in_shown && !in_own {
            let numbers = parsed.episodes.iter().map(u32::to_string).collect::<Vec<_>>().join(" and ");
            return reject(if i64::from(release_season) == season && !parsed.full_season {
                format!("It is episode {numbers}, not episode {episode} of season {season}")
            } else if parsed.full_season && i64::from(release_season) == season {
                format!(
                    "It is all of season {season}; a whole season is not taken for a series that TMDB counts in other seasons"
                )
            } else if parsed.full_season {
                format!("It is all of season {}, not season {season} episode {episode}", release_season)
            } else {
                format!("It is season {} episode {numbers}, not season {season} episode {episode}", release_season)
            });
        }
    }
    // A pack of several seasons, or of the whole series, is judged only as a season pack, where
    // it is taken when more than one season is wanted. Judged as one episode it never is.
    match pack_seasons(release_title) {
        Some((PackSeasons::Span(first, last), _)) => {
            return reject(format!(
                "It is all of seasons {first} to {last}; such a pack is taken only for several seasons"
            ));
        }
        Some((PackSeasons::All, _)) => {
            return reject("It is the whole series; such a pack is taken only for several seasons".into());
        }
        _ => {}
    }
    let pack = parsed.full_season || parsed.episodes.len() > 1;
    if release.hardcoded_subs {
        return reject("It has burned-in subtitles".into());
    }
    let Some(rank) = wanted.qualities.iter().position(|q| q == release.quality) else {
        return reject(format!("{} is not in the quality profile", release.quality));
    };
    if size_bytes > 0 && size_bytes < MIN_EPISODE_BYTES {
        return reject(format!("At {} MB it is too small to be the episode", size_bytes / 1_048_576));
    }
    let mut score = (wanted.qualities.len() - rank) as i64 * 1000;
    if release.proper || release.repack {
        score += 100;
    }
    if pack {
        // A pack brings episodes nobody asked for yet. It is taken only when no release of the
        // single episode is allowed, whatever the qualities are.
        score -= PACK_PENALTY;
    } else if is_oversized(release.quality, size_bytes, wanted.runtime_minutes) {
        score -= OVERSIZE_PENALTY;
    }
    Verdict { parsed: Some(release), score, rejected: None }
}

pub use ar_parser::{PackSeasons, pack_seasons};

/// A whole season that is searched for as one pack: in the numbering releases use (the other
/// ordering of the series when it has one, else TMDB's).
pub struct WantedSeason<'a> {
    pub names: &'a [&'a str],
    pub year: Option<i64>,
    pub qualities: &'a [String],
    pub season: i64,
    /// How many episodes the season has.
    pub episodes: i64,
    /// How many episodes the series has, specials left out. A whole-series pack is judged by it.
    pub series_episodes: i64,
    /// How many seasons have episodes that are waited for. A pack of several seasons, or of the
    /// whole series, is taken only when more than one is.
    pub seasons_wanted: usize,
    pub runtime_minutes: Option<i64>,
    /// The largest an episode may be, 0 for no limit. A pack is judged by its size per episode.
    pub max_episode_bytes: i64,
}

/// Judge a release as a pack of a whole season: one that holds the season, judged per episode.
/// Quality comes first; a pack is taken before a single episode of the same quality.
pub fn evaluate_season(release_title: &str, size_bytes: i64, wanted: &WantedSeason) -> Verdict {
    let release_title = before_bar(release_title);
    let reject = |parsed: Option<ParsedRelease>, reason: String| Verdict { parsed, score: 0, rejected: Some(reason) };
    let Some((seasons, at)) = pack_seasons(release_title) else {
        return reject(None, "It is not a pack of a whole season".into());
    };
    let Some(release) = parse_episode(release_title).map(|p| p.release).or_else(|| parse_movie(release_title)) else {
        return reject(None, "The release name could not be read".into());
    };
    // "Made Up Show II S01": a name of the series that stands for a later season is that season.
    let seasons = match (seasons, ar_parser::season_named(&release.title, wanted.names)) {
        (PackSeasons::One(own), Some(named)) if own <= 1 => PackSeasons::One(i64::from(named)),
        (seasons, _) => seasons,
    };
    // For a pack of several seasons or the whole series, the name is what comes before that.
    let name = release_title[..at].trim_matches(|c: char| !c.is_alphanumeric());
    if !same_series(name, wanted.names, wanted.year) && !same_series(&release.title, wanted.names, wanted.year) {
        return reject(Some(release.clone()), format!("The name “{}” is a different series", release.title));
    }
    let season = wanted.season;
    if !seasons.holds(season) {
        return reject(
            Some(release.clone()),
            match seasons {
                PackSeasons::One(other) => format!("It is all of season {other}, not season {season}"),
                PackSeasons::Span(first, last) => {
                    format!("It is all of seasons {first} to {last}, not season {season}")
                }
                PackSeasons::All => format!("It is all of season 0, not season {season}"),
            },
        );
    }
    // One wanted season would pull every other one with it.
    let held = match seasons {
        PackSeasons::One(_) => wanted.episodes,
        PackSeasons::Span(first, last) => {
            if wanted.seasons_wanted < 2 {
                return reject(
                    Some(release.clone()),
                    format!("It holds seasons {first} to {last}, and only one season is wanted"),
                );
            }
            wanted.episodes * (last - first + 1)
        }
        PackSeasons::All => {
            if wanted.seasons_wanted < 2 {
                return reject(
                    Some(release.clone()),
                    "It holds the whole series, and only one season is wanted".into(),
                );
            }
            wanted.series_episodes.max(wanted.episodes)
        }
    }
    .max(1);
    if release.hardcoded_subs {
        return reject(Some(release.clone()), "It has burned-in subtitles".into());
    }
    let Some(rank) = wanted.qualities.iter().position(|q| q == release.quality) else {
        return reject(Some(release.clone()), format!("{} is not in the quality profile", release.quality));
    };
    let per_episode = size_bytes / held;
    if size_bytes > 0 && per_episode < MIN_EPISODE_BYTES {
        return reject(
            Some(release.clone()),
            format!("At {} MB an episode it is too small to be the season", per_episode / 1_048_576),
        );
    }
    // A real pack is as large as its episodes together. One episode named with a season is not.
    let minutes = wanted.runtime_minutes.unwrap_or(20).max(1);
    if size_bytes > 0 && per_episode < meagre_kb_per_minute(release.quality) * 1024 * minutes {
        return reject(
            Some(release.clone()),
            format!("At {} MB it is too small to hold the {held} episodes of a whole season", size_bytes / 1_048_576),
        );
    }
    if wanted.max_episode_bytes > 0 && per_episode > wanted.max_episode_bytes {
        return reject(
            Some(release.clone()),
            format!(
                "It is {} GB an episode and the limit is {} GB",
                per_episode / 1_073_741_824,
                wanted.max_episode_bytes / 1_073_741_824
            ),
        );
    }
    let mut score = (wanted.qualities.len() - rank) as i64 * 1000;
    if release.proper || release.repack {
        score += 100;
    }
    if is_oversized(release.quality, per_episode, wanted.runtime_minutes) {
        score -= OVERSIZE_PENALTY;
    }
    Verdict { parsed: Some(release), score, rejected: None }
}

/// Judge a release that is named the anime way: by its episode number counted from the first
/// episode, or by a season word and the number in that season.
fn evaluate_anime_episode(release_title: &str, size_bytes: i64, wanted: &WantedEpisode) -> Verdict {
    let reject = |reason: String| Verdict { parsed: None, score: 0, rejected: Some(reason) };
    // A Usenet indexer posts the name with dots and without its brackets.
    let Some(parsed) = parse_anime_posted(release_title) else {
        return reject("The release name names no episode".into());
    };
    let matches_name = same_series(&parsed.title, wanted.names, wanted.year);
    if !matches_name {
        return reject(format!("The name “{}” is a different series", parsed.title));
    }
    let (shown_season, shown_episode) = wanted.shown();
    let numbers = parsed.episodes.iter().map(u32::to_string).collect::<Vec<_>>().join(" and ");
    // "Made Up Show IV - 12": a name of the series that stands for a later season counts as that
    // season, with the episode counted inside it.
    let season = match ar_parser::season_named(&parsed.title, wanted.names) {
        Some(named) if parsed.season.is_none_or(|own| own <= 1) => Some(named),
        _ => parsed.season,
    };
    let number = match season {
        // "Title S2 - 05": the number counts inside that season, in the numbering releases use
        // (the other ordering of the series when it has one), or in TMDB's own.
        Some(season) => match wanted.alt {
            Some((alt_season, alt_episode)) if i64::from(season) == alt_season => alt_episode,
            _ if i64::from(season) == wanted.season => wanted.episode,
            _ => {
                return reject(format!(
                    "It is season {season} episode {numbers}, not season {shown_season} episode {shown_episode}"
                ));
            }
        },
        // "Title - 30": the number counts from the first episode of the series.
        None => wanted.absolute.unwrap_or(wanted.episode),
    };
    if !parsed.episodes.iter().any(|e| i64::from(*e) == number) {
        // Said in the numbering the title page shows, with the count when that is what was read.
        return reject(match season {
            Some(season) => {
                format!("It is season {season} episode {numbers}, not season {shown_season} episode {shown_episode}")
            }
            None if wanted.alt.is_some() => {
                format!("It is episode {numbers}, not episode {number} (season {shown_season} episode {shown_episode})")
            }
            None => format!("It is episode {numbers}, not episode {number}"),
        });
    }
    let Some(rank) = wanted.qualities.iter().position(|q| q == parsed.quality) else {
        return reject(format!("{} is not in the quality profile", parsed.quality));
    };
    if size_bytes > 0 && size_bytes < MIN_EPISODE_BYTES {
        return reject(format!("At {} MB it is too small to be the episode", size_bytes / 1_048_576));
    }
    let mut score = (wanted.qualities.len() - rank) as i64 * 1000;
    // A v2 mends a fault of the first release, as a proper does.
    if parsed.version > 1 {
        score += 100;
    }
    if parsed.episodes.len() > 1 {
        score -= PACK_PENALTY;
    } else if is_oversized(parsed.quality, size_bytes, wanted.runtime_minutes) {
        score -= OVERSIZE_PENALTY;
    }
    let lower_release = release_title.to_ascii_lowercase();
    let source = match parsed.quality.split('-').next().unwrap_or("") {
        "Remux" => ar_parser::Source::Remux,
        "Bluray" | "BR" => ar_parser::Source::Bluray,
        "WEB" => ar_parser::Source::Web,
        "HDTV" | "SDTV" | "Raw" => ar_parser::Source::Hdtv,
        "DVD" => ar_parser::Source::Dvd,
        "CAM" => ar_parser::Source::Cam,
        _ => ar_parser::Source::Unknown,
    };
    let resolution =
        ["2160", "1080", "720", "480"].iter().find(|r| parsed.quality.contains(**r)).and_then(|r| r.parse().ok());
    let video_codec = if ["x265", "h265", "h.265", "hevc"].iter().any(|c| lower_release.contains(c)) {
        Some("h265")
    } else if ["x264", "h264", "h.264", "avc"].iter().any(|c| lower_release.contains(c)) {
        Some("h264")
    } else if lower_release.contains("av1") {
        Some("av1")
    } else {
        None
    };
    let release = ParsedRelease {
        title: parsed.title,
        year: None,
        source,
        resolution,
        quality: parsed.quality,
        video_codec,
        release_group: parsed.group,
        proper: parsed.version > 1,
        repack: false,
        hdr: ar_parser::says_hdr(release_title),
        hardcoded_subs: ["korsub", "hardsub", "hardcoded"].iter().any(|w| lower_release.contains(w)),
        three_d: false,
    };
    Verdict { parsed: Some(release), score, rejected: None }
}

/// Smaller than this is a single song or a fake, not an album.
const MIN_ALBUM_BYTES: i64 = 5 * 1024 * 1024;

pub struct WantedAlbum<'a> {
    pub artist: &'a str,
    pub album: &'a str,
    /// The year the album came out. A release that names another year is another edition or album.
    pub year: Option<i64>,
}

/// The sound quality a release name tells of.
pub fn music_quality(release_title: &str) -> &'static str {
    let name = release_title.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| name.contains(w));
    if has(&["flac", "alac", "lossless", "24bit", "24-bit", "wav"]) {
        "FLAC"
    } else if has(&["320", "v0"]) {
        "MP3-320"
    } else if has(&["mp3", "aac", "m4a", "ogg", "opus"]) {
        "MP3"
    } else {
        "Unknown"
    }
}

/// Judge a release for an album: it must name the artist and the album. Lossless is best.
pub fn evaluate_album(release_title: &str, size_bytes: i64, wanted: &WantedAlbum) -> Verdict {
    let reject = |reason: String| Verdict { parsed: None, score: 0, rejected: Some(reason) };
    let name = normalize_title(release_title);
    let (artist, album) = (normalize_title(wanted.artist), normalize_title(wanted.album));
    if artist.is_empty() || album.is_empty() {
        return reject("The artist or the album has no name to look for".into());
    }
    if !name.contains(&artist) {
        return reject(format!("It does not name the artist {}", wanted.artist));
    }
    // The album's name is looked for after the artist's, so "Queen - Queen II" is not taken for "Queen".
    let after_artist = name.find(&artist).map(|at| &name[at + artist.len()..]).unwrap_or(&name);
    if !after_artist.contains(&album) {
        return reject(format!("It does not name the album {}", wanted.album));
    }
    // What follows the album's name must not carry it on to another album: "II", "2", "Live".
    let rest = after_artist.find(&album).map(|at| &after_artist[at + album.len()..]).unwrap_or("");
    // "(2CD)" and "2xLP" count what the album came on.
    let media = rest.strip_prefix('2').map(|more| more.strip_prefix('x').unwrap_or(more));
    let two_discs = media.is_some_and(|m| ["cd", "lp", "disc", "vinyl", "dvd"].iter().any(|w| m.starts_with(w)));
    let bare_two = rest.starts_with('2') && !two_discs && !rest.as_bytes().get(1).is_some_and(u8::is_ascii_digit);
    if bare_two
        || rest.starts_with("ii")
        || rest.starts_with("live")
        || rest.starts_with("vol")
        || rest.starts_with("part")
    {
        return reject("It looks like another album whose name starts the same".into());
    }
    let lower = release_title.to_lowercase();
    // A pressing of another year often says nothing but the year: it goes after one of the right
    // year. An album named after its artist is refused, as bands have several of those.
    let mut other_year = false;
    if let Some(wanted_year) = wanted.year {
        let is_reissue = ["remaster", "deluxe", "anniversary", "reissue", "edition"].iter().any(|w| lower.contains(w));
        let release_years: Vec<i64> = lower
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|tok| tok.len() == 4)
            .filter_map(|tok| tok.parse::<i64>().ok())
            .filter(|y| (1950..=2099).contains(y))
            .filter(|y| {
                let s = y.to_string();
                !wanted.artist.contains(&s) && !wanted.album.contains(&s)
            })
            .collect();
        if !is_reissue && !release_years.is_empty() && !release_years.iter().any(|y| (*y - wanted_year).abs() <= 2) {
            if artist == album {
                return reject(format!("It names another year than {wanted_year}"));
            }
            other_year = true;
        }
    }
    if ["discography", "collection", "anthology", "greatest hits", "best of"].iter().any(|w| lower.contains(w))
        && !normalize_title(wanted.album).contains("greatesthits")
        && !normalize_title(wanted.album).contains("bestof")
    {
        return reject("It is a collection, not this album".into());
    }
    if size_bytes > 0 && size_bytes < MIN_ALBUM_BYTES {
        return reject(format!("At {} MB it is too small to be the album", size_bytes / 1_048_576));
    }
    let score = match music_quality(release_title) {
        "FLAC" => 3000,
        "MP3-320" => 2000,
        "MP3" => 1000,
        _ => 500,
    } - if other_year { 400 } else { 0 };
    Verdict { parsed: None, score, rejected: None }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wanted(qualities: &[String]) -> Wanted<'_> {
        Wanted { names: &["The Matrix", "Matrix"], year: Some(1999), qualities, runtime_minutes: Some(136) }
    }

    fn profile() -> Vec<String> {
        ["Bluray-1080p", "WEB-1080p", "Bluray-720p"].map(String::from).to_vec()
    }

    const GB: i64 = 1024 * 1024 * 1024;

    #[test]
    fn an_album_on_two_discs_or_of_another_pressing_is_the_album() {
        let wall = WantedAlbum { artist: "Pink Floyd", album: "The Wall", year: Some(1979) };
        let judge = |name: &str, wanted: &WantedAlbum| evaluate_album(name, 400 * 1024 * 1024, wanted);
        let right = judge("Pink Floyd - The Wall (1979) FLAC", &wall);
        for name in ["Pink Floyd - The Wall (2CD) FLAC", "Pink Floyd - The Wall 2xLP FLAC"] {
            assert!(judge(name, &wall).rejected.is_none(), "{name}");
        }
        let pressing = judge("Pink_Floyd-The_Wall-CD-FLAC-1994-GRP", &wall);
        assert!(pressing.rejected.is_none() && pressing.score < right.score);
        assert!(judge("Pink Floyd - The Wall 2 FLAC", &wall).rejected.is_some());
        let weezer = WantedAlbum { artist: "Weezer", album: "Weezer", year: Some(1994) };
        assert!(judge("Weezer - Weezer (2008) FLAC", &weezer).rejected.is_some());
    }

    #[test]
    fn better_quality_scores_higher_and_propers_win_ties() {
        let q = profile();
        let bluray = evaluate("The.Matrix.1999.1080p.BluRay.x264-A", 10 * GB, &wanted(&q));
        let web = evaluate("The.Matrix.1999.1080p.WEB-DL.x264-B", 6 * GB, &wanted(&q));
        let proper = evaluate("The.Matrix.1999.PROPER.1080p.WEB-DL.x264-C", 6 * GB, &wanted(&q));
        assert!(bluray.rejected.is_none() && web.rejected.is_none());
        assert!(bluray.score > proper.score && proper.score > web.score);
    }

    #[test]
    fn an_oversized_release_loses_to_one_of_a_normal_size() {
        let q = profile();
        let score = |size: i64| evaluate("The.Matrix.1999.1080p.BluRay.x264-GRP", size, &wanted(&q)).score;
        // 136 minutes at 90 MB a minute is about 12 GB.
        assert!(score(9 * GB) > score(19 * GB));
        assert_eq!(score(9 * GB), score(11 * GB));
        // A lower quality never wins by being small.
        let lower = evaluate("The.Matrix.1999.720p.BluRay.x264-GRP", 4 * GB, &wanted(&q)).score;
        assert!(score(19 * GB) > lower);
        // With no running time known, size is not judged.
        let unknown = Wanted { runtime_minutes: None, ..wanted(&q) };
        let big = evaluate("The.Matrix.1999.1080p.BluRay.x264-GRP", 40 * GB, &unknown).score;
        assert_eq!(big, score(9 * GB));
        assert!(!is_oversized("Remux-1080p", 30 * GB, Some(136)));
    }

    #[test]
    fn an_album_release_must_name_the_artist_and_the_album() {
        let wanted = WantedAlbum { artist: "Daft Punk", album: "Discovery", year: Some(2001) };
        let ok = |name: &str| evaluate_album(name, 300 * 1024 * 1024, &wanted);
        assert_eq!(ok("Daft.Punk-Discovery-CD-FLAC-2001-GRP").rejected, None);
        assert!(ok("Daft.Punk-Discovery-CD-FLAC-2001-GRP").score > ok("Daft Punk - Discovery (2001) [MP3 320]").score);
        assert!(ok("Daft Punk - Discovery (2001) [MP3 320]").score > ok("Daft_Punk-Discovery-MP3-2001").score);
        assert!(ok("Daft.Punk-Homework-FLAC-1997").rejected.unwrap().contains("album"));
        assert!(ok("Justice-Discovery-FLAC").rejected.unwrap().contains("artist"));
        assert!(ok("Daft Punk - Discography 1997-2013 FLAC").rejected.is_some());
        assert!(evaluate_album("Daft.Punk-Discovery-FLAC", 1024, &wanted).rejected.unwrap().contains("too small"));
        let queen = WantedAlbum { artist: "Queen", album: "Queen", year: Some(1973) };
        assert_eq!(evaluate_album("Queen - Queen (1973) FLAC", 300 * 1024 * 1024, &queen).rejected, None);
        assert!(evaluate_album("Queen - Queen II (1974) FLAC", 300 * 1024 * 1024, &queen).rejected.is_some());
    }

    #[test]
    fn an_anime_release_is_matched_by_its_number_from_the_first_episode() {
        // A name with only "1080p" in it is read as a TV recording of that size.
        let q: Vec<String> = ["Bluray-1080p", "WEB-1080p", "HDTV-1080p"].map(String::from).to_vec();
        // Season 2 episode 5 is the 30th episode of the series.
        let wanted = WantedEpisode {
            names: &["Mushoku Tensei"],
            year: Some(2021),
            qualities: &q,
            season: 2,
            episode: 5,
            runtime_minutes: Some(24),
            absolute: Some(30),
            alt: None,
            air_date: None,
        };
        let verdict = |name: &str| evaluate_episode(name, GB, &wanted);
        assert_eq!(verdict("[SubsPlease] Mushoku Tensei - 30 (1080p) [ABCD1234].mkv").rejected, None);
        assert_eq!(verdict("[Group] Mushoku Tensei S2 - 05 [1080p]").rejected, None);
        assert!(verdict("[Group] Mushoku Tensei - 05 [1080p]").rejected.unwrap().contains("not episode 30"));
        assert!(verdict("[Group] Mushoku Tensei S1 - 05 [1080p]").rejected.unwrap().contains("season 1"));
        assert!(verdict("[Group] Other Show - 30 [1080p]").rejected.unwrap().contains("different series"));
        // A corrected release wins; a batch that holds the episode is allowed but comes last.
        assert!(verdict("[G] Mushoku Tensei - 30v2 [1080p]").score > verdict("[G] Mushoku Tensei - 30 [1080p]").score);
        let batch = verdict("[G] Mushoku Tensei - 25-36 [1080p]");
        assert!(batch.rejected.is_none() && batch.score < 0);
        // The usual way of naming still works in an anime library.
        assert_eq!(verdict("Mushoku.Tensei.S02E05.1080p.WEB.H264-G").rejected, None);
        // Outside an anime library such a name is not read at all.
        let plain = WantedEpisode { absolute: None, ..wanted };
        assert!(evaluate_episode("[G] Mushoku Tensei - 30 [1080p]", GB, &plain).rejected.is_some());
    }

    #[test]
    fn rejections_say_why() {
        let q = profile();
        let why = |name: &str, size: i64| evaluate(name, size, &wanted(&q)).rejected.unwrap_or_default();
        assert!(why("The.Matrix.Reloaded.2003.1080p.BluRay.x264-A", 10 * GB).contains("different title"));
        assert!(why("The.Matrix.2021.1080p.BluRay.x264-A", 10 * GB).contains("year"));
        assert!(why("The.Matrix.1999.2160p.BluRay.x265-A", 40 * GB).contains("not in the quality profile"));
        assert!(why("The.Matrix.1999.HDCAM.x264-A", GB).contains("CAM"));
        assert!(why("The.Matrix.1999.1080p.BluRay.x264-A", 20 * 1024 * 1024).contains("too small"));
        assert!(why("The.Matrix.1999.1080p.HC.WEBRip.x264-A", 4 * GB).contains("burned-in"));
        assert!(why("garbage", GB).contains("could not be read"));
    }

    #[test]
    fn a_year_one_off_and_an_unknown_size_are_accepted() {
        let q = profile();
        assert!(evaluate("The.Matrix.2000.1080p.BluRay.x264-A", 0, &wanted(&q)).rejected.is_none());
        assert!(evaluate("Matrix.1999.720p.BluRay.x264-A", 4 * GB, &wanted(&q)).rejected.is_none());
    }

    #[test]
    fn episodes_must_be_the_right_one_and_a_single_one() {
        let q = profile();
        let wanted = WantedEpisode {
            names: &["Doctor Who"],
            year: Some(2005),
            qualities: &q,
            season: 13,
            episode: 2,
            runtime_minutes: Some(50),
            absolute: None,
            alt: None,
            air_date: None,
        };
        let ok = |name: &str| evaluate_episode(name, GB, &wanted).rejected;
        assert_eq!(ok("Doctor.Who.S13E02.1080p.WEB.H264-G"), None);
        assert_eq!(ok("Doctor.Who.2005.S13E02.1080p.BluRay.x264-G"), None);
        assert!(ok("Doctor.Who.1963.S13E02.1080p.WEB.H264-G").unwrap().contains("different series"));
        assert!(ok("Doctor.Who.Confidential.S13E02.1080p.WEB.H264-G").unwrap().contains("different series"));
        assert!(ok("Doctor.Who.S12E02.1080p.WEB.H264-G").unwrap().contains("season 12"));
        assert!(ok("Doctor.Who.S13E03.1080p.WEB.H264-G").unwrap().contains("not episode 2"));
        // Packs are allowed, but any single episode beats them, even of a lower quality.
        let score = |name: &str| evaluate_episode(name, GB, &wanted).score;
        assert_eq!(ok("Doctor.Who.S13E02E03.1080p.WEB.H264-G"), None);
        assert_eq!(ok("Doctor.Who.S13.1080p.WEB.H264-G"), None);
        assert!(ok("Doctor.Who.S13E03E04.1080p.WEB.H264-G").unwrap().contains("not episode 2"));
        let lowest_single = score(&format!("Doctor.Who.S13E02.{}", "720p.BluRay.x264-G"));
        assert!(lowest_single > score("Doctor.Who.S13.1080p.BluRay.x264-G"));
        assert!(lowest_single > score("Doctor.Who.S13E02E03.1080p.BluRay.x264-G"));
        assert!(ok("Doctor.Who.S13E02.2160p.WEB.H265-G").unwrap().contains("quality profile"));
        assert!(ok("Doctor.Who.2021.1080p.WEB.H264-G").unwrap().contains("no season"));
        assert!(
            evaluate_episode("Doctor.Who.S13E02.1080p.WEB.H264-G", 5 * 1024 * 1024, &wanted)
                .rejected
                .unwrap()
                .contains("too small")
        );
    }

    #[test]
    fn a_release_that_writes_two_names_of_the_series_is_the_series() {
        let qualities = vec!["HDTV-1080p".to_string(), "WEB-1080p".to_string()];
        let names = ["Overgeared", "Tempal: Item no Chikara", "TEMPAL ~Item no Chikara~"];
        let wanted = WantedEpisode {
            names: &names,
            year: Some(2026),
            qualities: &qualities,
            season: 1,
            episode: 1,
            runtime_minutes: None,
            absolute: Some(1),
            alt: None,
            air_date: None,
        };
        let judge = |name: &str| evaluate_episode(name, 470 * 1024 * 1024, &wanted).rejected;
        assert_eq!(
            judge(
                "[Judas] Tempal: Item no Chikara (Overgeared) - S01E01 [1080p][HEVC x265 10bit][Dual-Audio][Multi-Subs] (Weekly)"
            ),
            None
        );
        assert_eq!(judge("[ToonsHub] Overgeared S01E01 1080p CR WEB-DL DUAL AAC2.0 H.264"), None);
        // Another show that only starts with the same name is not it.
        assert!(judge("[Group] Overgeared Kingdom - S01E01 [1080p]").unwrap().contains("different series"));
    }

    #[test]
    fn a_daily_show_release_is_judged_by_its_day() {
        let qualities = vec!["WEB-1080p".to_string()];
        let names = ["The Daily Show"];
        let wanted = WantedEpisode {
            names: &names,
            year: Some(1996),
            qualities: &qualities,
            season: 31,
            episode: 140,
            runtime_minutes: None,
            absolute: None,
            alt: None,
            air_date: Some("2026-11-27"),
        };
        let judge = |name: &str| evaluate_episode(name, 900 * 1024 * 1024, &wanted).rejected;
        assert_eq!(judge("The.Daily.Show.2026.11.27.Some.Guest.1080p.WEB.h264-GRP"), None);
        assert_eq!(judge("The.Daily.Show.S31E140.1080p.WEB.h264-GRP"), None);
        assert!(judge("The.Daily.Show.2026.11.26.Other.Guest.1080p.WEB.h264-GRP").unwrap().contains("2026-11-26"));
        assert!(judge("The.Nightly.Show.2026.11.27.1080p.WEB.h264-GRP").unwrap().contains("different series"));
    }

    #[test]
    fn a_release_numbered_in_the_other_ordering_is_the_episode() {
        let qualities = vec!["WEB-1080p".to_string(), "HDTV-1080p".to_string()];
        let names = ["The Apothecary Diaries", "Kusuriya no Hitorigoto"];
        // Episode 31 of one long season is episode 7 of season 2 in the other ordering.
        let wanted = WantedEpisode {
            names: &names,
            year: None,
            qualities: &qualities,
            season: 1,
            episode: 31,
            runtime_minutes: None,
            absolute: Some(31),
            alt: Some((2, 7)),
            air_date: None,
        };
        let ok = |name: &str| evaluate_episode(name, 500 * 1024 * 1024, &wanted).rejected;
        assert_eq!(ok("The.Apothecary.Diaries.S02E07.1080p.WEB-DL.x264-GRP"), None);
        assert_eq!(ok("[Group] Kusuriya no Hitorigoto S2 - 07 [1080p WEB]"), None);
        assert_eq!(ok("[Group] Kusuriya no Hitorigoto - 31 [1080p WEB]"), None);
        // As a Usenet indexer rewrites it: dots, no brackets, the group in front or at the end.
        assert_eq!(ok("SubsPlease.Kusuriya.no.Hitorigoto.31.1080p.D6933964"), None);
        assert_eq!(ok("Kusuriya.no.Hitorigoto.31.1080p.WEB.HEVC-ASW"), None);
        assert!(ok("SubsPlease.Chiikawa.31.1080p.230F37D2").unwrap().contains("different series"));
        assert!(ok("Kusuriya.no.Hitorigoto.32.1080p.WEB.HEVC-ASW").unwrap().contains("not episode 31"));
        assert_eq!(ok("The.Apothecary.Diaries.S01E31.1080p.WEB-DL.x264-GRP"), None);
        // A release that writes the other name and its season word after the details.
        assert_eq!(
            ok(
                "[Group] The Apothecary Diaries S02E07 1080p CR WEBRip Dual-Audio DDP 2.0 x265 | Kusuriya no Hitorigoto 2nd Season"
            ),
            None
        );
        // Another episode of that season, and a pack of it, are not taken this way.
        assert!(ok("The.Apothecary.Diaries.S02E08.1080p.WEB-DL.x264-GRP").is_some());
        assert!(ok("The.Apothecary.Diaries.S02.1080p.WEB-DL.x264-GRP").is_some());
    }

    #[test]
    fn the_number_from_the_first_episode_in_brackets_tells_the_episode() {
        // TMDB has one season of 36; releases count three of 12. Episode 29 is shown as season 3
        // episode 5, and a group writes it as its own season 1 episode 5, with 29 in brackets.
        let qualities = vec!["WEB-720p".to_string(), "WEB-1080p".to_string()];
        let names = ["Made Up Show"];
        let wanted = WantedEpisode {
            names: &names,
            year: None,
            qualities: &qualities,
            season: 1,
            episode: 29,
            runtime_minutes: None,
            absolute: Some(29),
            alt: Some((3, 5)),
            air_date: None,
        };
        let why = |name: &str| evaluate_episode(name, 500 * 1024 * 1024, &wanted).rejected;
        assert_eq!(why("[Group] Made Up Show 05 S01 (29) (WEB-DL 1280x720 x264 AAC)"), None);
        assert_eq!(why("[Group] Made Up Show 05 S01 (29) (WEB-DL 1080p)"), None);
        assert_eq!(
            why("[Group] Made Up Show 06 S01 (30) (WEB-DL 1080p)").as_deref(),
            Some("It is episode 30, not episode 29")
        );
        // Without the number in brackets it stays season 1 episode 5.
        assert_eq!(
            why("[Group] Made Up Show 05 S01 (WEB-DL 1080p)").as_deref(),
            Some("It is season 1 episode 5, not season 3 episode 5")
        );
        // Outside an anime library the brackets change nothing.
        let plain = WantedEpisode { absolute: None, alt: None, episode: 5, ..wanted };
        assert!(
            evaluate_episode("[Group] Made Up Show 05 S01 (29) (WEB-DL 1080p)", 500 * 1024 * 1024, &plain)
                .rejected
                .is_none()
        );
        assert_eq!(ar_parser::absolute_in_brackets("[Group] Made Up Show 05 S01 (WEB-DL 1080p)"), None);
    }

    #[test]
    fn an_episode_of_a_split_season_is_judged_and_explained_in_the_numbering_shown() {
        // TMDB has one long season; releases count three. Episode 56 of TMDB's season 1 is shown
        // as season 3 episode 8.
        let qualities = vec!["WEB-1080p".to_string(), "HDTV-1080p".to_string()];
        let names = ["Made Up Show", "Tsukurareta Bangumi"];
        let wanted = WantedEpisode {
            names: &names,
            year: None,
            qualities: &qualities,
            season: 1,
            episode: 56,
            runtime_minutes: None,
            absolute: Some(56),
            alt: Some((3, 8)),
            air_date: None,
        };
        let why = |name: &str| evaluate_episode(name, 500 * 1024 * 1024, &wanted).rejected;
        // Taken: the episode in every way it is written.
        assert_eq!(why("Made.Up.Show.S03E08.1080p.WEB-DL.x264-GRP"), None);
        assert_eq!(why("[Group] Made Up Show - S03E08 [WEB-DL 1080p] [ABCD1234] (Tsukurareta Bangumi S3 | S3)"), None);
        assert_eq!(why("[Group] Made Up Show - 56 [1080p WEB]"), None);
        assert_eq!(why("[Group] Tsukurareta Bangumi S3 - 08 [1080p WEB]"), None);
        assert_eq!(why("SubsPlease.Tsukurareta.Bangumi.56.1080p.ABCD1234"), None);
        assert_eq!(why("Made.Up.Show.S01E56.1080p.WEB-DL.x264-GRP"), None);
        // Refused, and said in the numbering the page shows.
        assert_eq!(
            why("[Group] Made Up Show - S02E08 [WEB-DL 1080p] [ABCD1234] (Tsukurareta Bangumi S2 | S2)").as_deref(),
            Some("It is season 2 episode 8, not season 3 episode 8")
        );
        assert_eq!(
            why("[Group] Made Up Show - S02E05 [WEB-DL 1080p] [ABCD1234] (Tsukurareta Bangumi S2 | S2)").as_deref(),
            Some("It is season 2 episode 5, not season 3 episode 8")
        );
        assert_eq!(
            why("Made.Up.Show.S01E08.1080p.WEB-DL.x264-GRP").as_deref(),
            Some("It is season 1 episode 8, not season 3 episode 8")
        );
        assert_eq!(
            why("Made.Up.Show.S03E09.1080p.WEB-DL.x264-GRP").as_deref(),
            Some("It is episode 9, not episode 8 of season 3")
        );
        assert_eq!(
            why("[Group] Made Up Show - 55 [1080p WEB]").as_deref(),
            Some("It is episode 55, not episode 56 (season 3 episode 8)")
        );
        assert_eq!(
            why("[Group] Tsukurareta Bangumi S2 - 08 [1080p WEB]").as_deref(),
            Some("It is season 2 episode 8, not season 3 episode 8")
        );
        // TMDB's season 1 as a whole is releases' season 1: it does not hold this episode.
        assert_eq!(
            why("Made.Up.Show.S01.1080p.WEB-DL.x264-GRP").as_deref(),
            Some("It is all of season 1, not season 3 episode 8")
        );
    }

    #[test]
    fn a_release_of_another_episode_is_told_apart_from_one_that_is_not_allowed() {
        let qualities = vec!["WEB-1080p".to_string()];
        let names = ["Made Up Show"];
        let wanted = WantedEpisode {
            names: &names,
            year: None,
            qualities: &qualities,
            season: 1,
            episode: 56,
            runtime_minutes: None,
            absolute: Some(56),
            alt: Some((3, 8)),
            air_date: None,
        };
        let why = |name: &str| evaluate_episode(name, 500 * 1024 * 1024, &wanted).rejected.unwrap();
        for other in [
            "Made.Up.Show.S02E08.1080p.WEB-DL.x264-GRP",
            "Made.Up.Show.S03E09.1080p.WEB-DL.x264-GRP",
            "Made.Up.Show.S01.1080p.WEB-DL.x264-GRP",
            "[Group] Made Up Show - 55 [1080p WEB]",
            "Another.Show.S03E08.1080p.WEB-DL.x264-GRP",
        ] {
            assert!(is_another_episode(&why(other)), "{other}: {}", why(other));
        }
        // The episode, but not allowed: it stays with the releases of the episode.
        assert!(!is_another_episode(&why("Made.Up.Show.S03E08.720p.WEB-DL.x264-GRP")));
    }

    #[test]
    fn a_release_that_writes_the_series_name_the_way_anime_groups_do_is_the_series() {
        let qualities = vec!["WEB-1080p".to_string(), "HDTV-1080p".to_string(), "HDTV-720p".to_string()];
        let names = ["The Herbal Notes", "Yakusou no Techou", "Yakusou no Techou 2nd Season"];
        let wanted = WantedEpisode {
            names: &names,
            year: Some(2023),
            qualities: &qualities,
            season: 1,
            episode: 56,
            runtime_minutes: None,
            absolute: Some(56),
            alt: Some((3, 8)),
            air_date: None,
        };
        let why = |name: &str| evaluate_episode(name, 500 * 1024 * 1024, &wanted).rejected.unwrap_or_default();
        for same in [
            "[GroupA] Yakusou no Techou (The Herbal Notes) - S03E08 [1080p]",
            "[GroupB] Yakusou no Techou  - 56 (WEB 1080p) (Sub. Español) | The Herbal Notes S3 | Las notas herbales S3",
            "[Half-Baked] The Herbal Notes S3  - 02 [WEB 1080p HEVC AAC] | Yakusou no Techou - 50 | The Herbal Notes - S03E02",
            "[Erai-raws] Yakusou no Techou 3rd Season S3  - 01v2 [1080p CR WEB-DL AVC AAC][MultiSub][D44A75C4]",
            "[Erai-raws] Yakusou no Techou 2nd S01 [1080p CR WEB-DL AVC AAC][MultiSub][6BCD2C5A]",
            "SubsPlease Yakusou no Techou - 55 1080p D6933964",
            "[GroupC&GroupD] 药草的手帐 / 药草手帐 / Yakusou no Techou  - 01 [WebRip 1080p HEVC-10bit AAC]",
            "[Ohys-Raws] Yakusou no Techou  - 08 (NTV 1280x720 x264 AAC).mp4",
            "[NanakoRaws] Yakusou no Techou 04 S01 (AT-X 1920x1080 x265 AAC).mkv",
            "The Herbal Notes (2025) (S2) - 08 [1080p WEB]",
        ] {
            assert!(!why(same).contains("different series"), "{same}: {}", why(same));
        }
        // These are other series, and stay so.
        for other in [
            "[ASW] Cursed Arts - 55 [1080p HEVC]",
            "Golden.Frontier.S05E06.1080p.WEB-DL.x264-GRP",
            "[Erai-raws] Boxing Life - 55 [1080p]",
        ] {
            assert!(why(other).contains("different series"), "{other}: {}", why(other));
        }
        // The episode itself, named with the other names behind a bar, is taken.
        assert_eq!(
            why("[GroupB] Yakusou no Techou - 56 (WEB 1080p) | The Herbal Notes S3 | Las notas herbales S3"),
            ""
        );
        assert_eq!(why("[GroupA] Yakusou no Techou (The Herbal Notes) - S03E08 [1080p]"), "");
    }

    fn season<'a>(qualities: &'a [String], season: i64, seasons_wanted: usize) -> WantedSeason<'a> {
        WantedSeason {
            names: &["Made Up Show"],
            year: Some(2015),
            qualities,
            season,
            episodes: 10,
            series_episodes: 40,
            seasons_wanted,
            runtime_minutes: Some(45),
            max_episode_bytes: 5 * GB,
        }
    }

    #[test]
    fn a_pack_of_the_season_is_taken_and_one_of_another_season_is_not() {
        let q = profile();
        let why = |name: &str, size: i64, seasons_wanted: usize| {
            evaluate_season(name, size, &season(&q, 2, seasons_wanted)).rejected.unwrap_or_default()
        };
        assert_eq!(why("Made.Up.Show.S02.1080p.BluRay.x264-GRP", 30 * GB, 1), "");
        assert_eq!(why("Made Up Show Season 2 1080p WEB-DL", 20 * GB, 1), "");
        assert!(why("Made.Up.Show.S03.1080p.BluRay.x264-GRP", 30 * GB, 1).starts_with("It is all of season 3"));
        assert!(why("Other.Show.S02.1080p.BluRay.x264-GRP", 30 * GB, 1).contains("different series"));
        // A single episode is no pack.
        assert_eq!(why("Made.Up.Show.S02E04.1080p.BluRay.x264-GRP", 3 * GB, 1), "It is not a pack of a whole season");
    }

    #[test]
    fn a_pack_of_the_whole_series_is_taken_only_when_more_than_one_season_is_wanted() {
        let q = profile();
        let why = |name: &str, seasons_wanted: usize| {
            evaluate_season(name, 100 * GB, &season(&q, 2, seasons_wanted)).rejected.unwrap_or_default()
        };
        assert_eq!(why("Made Up Show Complete Series 1080p BluRay x264-GRP", 2), "");
        assert_eq!(why("Made.Up.Show.S01-S03.1080p.BluRay.x264-GRP", 2), "");
        assert!(why("Made Up Show Complete Series 1080p BluRay x264-GRP", 1).contains("only one season is wanted"));
        assert!(why("Made.Up.Show.S01-S03.1080p.BluRay.x264-GRP", 1).contains("only one season is wanted"));
        assert!(why("Made.Up.Show.S03-S04.1080p.BluRay.x264-GRP", 2).starts_with("It is all of seasons 3 to 4"));
        // Every way of naming several seasons, with one season wanted.
        for name in [
            "[Group] Made Up Show (S1-3 + Movies + OVA + Specials) [1080p BluRay]",
            "Made.Up.Show.S1-3.1080p.BluRay.x264-GRP",
            "Made.Up.Show.S01-S03.1080p.BluRay.x264-GRP",
            "Made Up Show Seasons 1-3 1080p BluRay",
            "Made Up Show Complete Series 1080p BluRay x264-GRP",
        ] {
            assert!(why(name, 1).contains("only one season is wanted"), "{name}: {}", why(name, 1));
            assert_eq!(why(name, 2), "", "{name}");
        }
    }

    #[test]
    fn a_pack_is_held_to_the_size_limit_per_episode() {
        let q = profile();
        let w = season(&q, 2, 1);
        assert!(evaluate_season("Made.Up.Show.S02.1080p.BluRay.x264-GRP", 40 * GB, &w).rejected.is_none());
        let big = evaluate_season("Made.Up.Show.S02.1080p.BluRay.x264-GRP", 90 * GB, &w);
        assert_eq!(big.rejected.as_deref(), Some("It is 9 GB an episode and the limit is 5 GB"));
        let tiny = evaluate_season("Made.Up.Show.S02.1080p.BluRay.x264-GRP", 50 * 1024 * 1024, &w);
        assert!(tiny.rejected.unwrap_or_default().contains("too small"));
        // One episode's size for a whole season of 45-minute episodes is no pack.
        let one = evaluate_season("Made.Up.Show.S02.1080p.BluRay.x264-GRP", 900 * 1024 * 1024, &w);
        assert_eq!(
            one.rejected.as_deref(),
            Some("At 900 MB it is too small to hold the 10 episodes of a whole season")
        );
    }

    #[test]
    fn the_seasons_a_pack_holds_are_read_from_its_name() {
        assert_eq!(pack_seasons("Made.Up.Show.S02.1080p").map(|p| p.0), Some(PackSeasons::One(2)));
        assert_eq!(pack_seasons("Made.Up.Show.S01-S05.1080p").map(|p| p.0), Some(PackSeasons::Span(1, 5)));
        assert_eq!(pack_seasons("Made Up Show Seasons 1-3 720p").map(|p| p.0), Some(PackSeasons::Span(1, 3)));
        assert_eq!(pack_seasons("Made Up Show The Complete Series 1080p").map(|p| p.0), Some(PackSeasons::All));
        assert_eq!(pack_seasons("Made.Up.Show.S02E05.1080p"), None);
    }

    #[test]
    fn a_pack_of_several_seasons_is_never_taken_as_one_episode() {
        let q = profile();
        let names = ["Made Up Show"];
        let episode = WantedEpisode {
            names: &names,
            year: Some(2015),
            qualities: &q,
            season: 1,
            episode: 12,
            runtime_minutes: Some(24),
            absolute: None,
            alt: None,
            air_date: None,
        };
        for name in [
            "[Group] Made Up Show (S1-3 + Movies + OVA + Specials) [1080p BluRay]",
            "Made.Up.Show.S01-S03.1080p.BluRay.x264-GRP",
        ] {
            let why = evaluate_episode(name, 11 * GB, &episode).rejected.unwrap_or_default();
            assert!(why.contains("taken only for several seasons"), "{name}: {why}");
        }
    }

    #[test]
    fn a_name_of_the_series_with_a_later_season_in_it_is_that_season() {
        let q = profile();
        let names = ["Made Up Show", "Made Up Show II", "Made Up Show III", "Made Up Show IV"];
        let episode = |season: i64, episode: i64, absolute: i64| WantedEpisode {
            names: &names,
            year: Some(2015),
            qualities: &q,
            season,
            episode,
            runtime_minutes: Some(24),
            absolute: Some(absolute),
            alt: None,
            air_date: None,
        };
        let why = |name: &str, wanted: &WantedEpisode| evaluate_episode(name, GB, wanted).rejected.unwrap_or_default();
        let later = "[Group] Made Up Show IV - 12 [WEB 1080p]";
        assert!(why(later, &episode(1, 12, 12)).contains("season 4"), "{}", why(later, &episode(1, 12, 12)));
        assert_eq!(why(later, &episode(4, 12, 51)), "");
        assert_eq!(why("[Group] Made Up Show - 12 [WEB 1080p]", &episode(1, 12, 12)), "");
        assert_eq!(why("[Group] Made Up Show 3 - 05 [WEB 1080p]", &episode(3, 5, 31)), "");
        assert!(why("[Group] Made Up Show 3 - 05 [WEB 1080p]", &episode(1, 5, 5)).contains("season 3"));
        // "S01" after a later season's name is the first of that name.
        assert!(why("Made.Up.Show.II.S01E03.1080p.WEB-DL.x264-GRP", &episode(1, 3, 3)).contains("season 2"));
        assert_eq!(why("Made.Up.Show.II.S01E03.1080p.WEB-DL.x264-GRP", &episode(2, 3, 16)), "");

        // As a season pack.
        let pack = "[Group] Made Up Show II S01 (BD 1080p)";
        let as_season = |season: i64| {
            let wanted = WantedSeason {
                names: &names,
                year: Some(2015),
                qualities: &q,
                season,
                episodes: 13,
                series_episodes: 52,
                seasons_wanted: 1,
                runtime_minutes: Some(24),
                max_episode_bytes: 0,
            };
            evaluate_season(pack, 20 * GB, &wanted).rejected.unwrap_or_default()
        };
        assert!(as_season(1).starts_with("It is all of season 2"), "{}", as_season(1));
        assert_eq!(as_season(2), "");
    }

    #[test]
    fn anime_verdicts_populate_parsed_quality_and_group() {
        let q = profile();
        let wanted = WantedEpisode {
            names: &["Frieren"],
            year: Some(2023),
            qualities: &q,
            season: 1,
            episode: 5,
            runtime_minutes: Some(24),
            absolute: Some(5),
            alt: None,
            air_date: None,
        };
        let verdict = evaluate_episode("[SubsPlease] Frieren - 05 (WEB 1080p) [ABCD1234]", GB, &wanted);
        assert!(verdict.rejected.is_none(), "{:?}", verdict.rejected);
        let parsed = verdict.parsed.expect("anime verdict must retain parsed quality");
        assert_eq!(parsed.quality, "WEB-1080p");
        assert_eq!(parsed.release_group.as_deref(), Some("SubsPlease"));
    }
}
