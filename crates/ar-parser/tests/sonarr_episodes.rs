//! AlphaReign's episode name reading against the names Sonarr tests its own parser with.
//!
//! AlphaReign does not read every form Sonarr does (daily shows by date, anime absolute
//! numbers, some non-English forms). The test holds the line at the share that
//! reads the same today, so a change that makes parsing worse fails here.

use ar_parser::{normalize_title, parse_episode};

/// The share of Sonarr's names that must read the same in AlphaReign, in percent.
const MUST_MATCH_PERCENT: usize = 70;

#[test]
fn sonarr_episode_names() {
    let data = include_str!("data/sonarr_episodes.tsv");
    let (mut total, mut same) = (0, 0);
    let mut wrong = Vec::new();
    for line in data.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
        let f: Vec<&str> = line.split('\t').collect();
        let (kind, name, title, season) = (f[0], f[1], f[2], f[3].parse::<u32>().unwrap_or(u32::MAX));
        total += 1;
        let parsed = parse_episode(name);
        let ok = parsed.as_ref().is_some_and(|p| {
            let title_ok = normalize_title(&p.release.title) == normalize_title(title);
            let numbers_ok = match kind {
                "season" => p.full_season && p.season == season,
                "single" => p.season == season && p.episodes == [f[4].parse::<u32>().unwrap_or(u32::MAX)],
                _ => {
                    let want: Vec<u32> = f[4].split(',').filter_map(|e| e.parse().ok()).collect();
                    p.season == season && p.episodes == want
                }
            };
            title_ok && numbers_ok
        });
        if ok {
            same += 1;
        } else {
            wrong.push(format!(
                "{kind:<6} want {title:?} S{season} {:?}, got {:?}  <- {name}",
                f.get(4).unwrap_or(&""),
                parsed.map(|p| (p.release.title, p.season, p.episodes, p.full_season))
            ));
        }
    }
    let percent = same * 100 / total.max(1);
    println!("{same} of {total} names read the same ({percent} %)");
    // Run with --nocapture to see which names still differ.
    for line in &wrong {
        println!("{line}");
    }
    assert!(
        percent >= MUST_MATCH_PERCENT,
        "only {percent} % of Sonarr's names read the same; {MUST_MATCH_PERCENT} % must"
    );
}

#[test]
fn a_daily_show_is_read_by_its_day() {
    let parsed = ar_parser::parse_episode("The.Daily.Show.2026.11.27.Some.Guest.1080p.WEB.h264-GRP").unwrap();
    assert_eq!(parsed.air_date.as_deref(), Some("2026-11-27"));
    assert_eq!((parsed.release.title.as_str(), parsed.release.year), ("The Daily Show", None));
    assert!(parsed.episodes.is_empty() && !parsed.full_season);
    let parsed = ar_parser::parse_episode("Late Night 2026-01-05 720p HDTV x264-GRP").unwrap();
    assert_eq!((parsed.release.title.as_str(), parsed.air_date.as_deref()), ("Late Night", Some("2026-01-05")));
    // A season and episode win over a day in the same name, and a year alone is not a day.
    let numbered = ar_parser::parse_episode("Show.S02E05.2026.11.27.1080p.WEB-GRP").unwrap();
    assert_eq!((numbered.season, numbered.episodes, numbered.air_date), (2, vec![5], None));
    assert!(ar_parser::parse_episode("Show.2026.1080p.WEB-GRP").is_none());
    assert!(ar_parser::parse_episode("Show.2026.13.40.1080p.WEB-GRP").is_none());
}
