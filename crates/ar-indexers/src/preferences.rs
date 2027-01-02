//! What a library prefers in a release: an ordered list of release groups, words and
//! languages, and the release group a season started with.
//!
//! Preferences decide among releases of the same quality. They are ranked strictly: a release
//! that matches an earlier entry beats every release that does not, whatever else it matches.

use ar_parser::language::Dubs;

/// The most entries a library may have. Each entry outweighs all later ones together,
/// which takes one bit of the score for each.
pub const MAX_ENTRIES: usize = 20;

/// The name shown for a release that is of the group the season started with.
pub const SAME_GROUP: &str = "Same group as earlier episodes";

/// Letters and digits in lower case, every run of other characters as one space.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push(' ');
    for c in text.chars() {
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if !out.ends_with(' ') {
            out.push(' ');
        }
    }
    if !out.ends_with(' ') {
        out.push(' ');
    }
    out
}

/// True when the release name holds the entry as whole words: `Dual Audio` is found in
/// `Dual-Audio` and `[Dual.Audio]`, and `ToonsHub` in `[ToonsHub]` and `-ToonsHub`.
/// An entry can name several, divided by `|`; one of them is enough.
pub fn matches(entry: &str, release_title: &str) -> bool {
    let title = plain(release_title);
    entry.split('|').map(plain).any(|part| part.trim() != "" && title.contains(&part))
}

/// The same for an entry of what is preferred or required. A word that asks for the dub (`Dual Audio`) is not met by the dub of
/// a language that nobody here waits for (`PL.DUAL`); any other word of the entry counts as it is written.
pub fn is_met(entry: &str, release_title: &str, dubs: &Dubs) -> bool {
    matches(entry, release_title)
        && (!ar_catalog::asks_for_dub(entry)
            || entry.split('|').any(|part| matches(part, release_title) && !ar_catalog::asks_for_dub(part))
            || !dubs.is_of_another(release_title))
}

/// The first thing a release must have and does not.
pub fn missing<'a>(required: &'a [String], release_title: &str, dubs: &Dubs) -> Option<&'a str> {
    required.iter().map(String::as_str).find(|entry| !is_met(entry, release_title, dubs))
}

/// The group that made a release: the one the parser found, else the first `[tag]` of the
/// name, which is where anime groups write theirs, else what the name ends with.
pub fn group_of(release_title: &str, parsed_group: Option<&str>) -> Option<String> {
    if let Some(group) = parsed_group.filter(|g| !g.trim().is_empty()) {
        return Some(group.trim().to_string());
    }
    if let Some(rest) = release_title.trim_start().strip_prefix('[')
        && let Some((tag, _)) = rest.split_once(']')
        && !tag.trim().is_empty()
        && tag.len() <= 40
    {
        return Some(tag.trim().to_string());
    }
    // A name stored without its group, such as a file's release name, is read again.
    ar_parser::parse_movie(release_title).and_then(|parsed| parsed.release_group)
}

pub fn same_group(a: &str, b: &str) -> bool {
    plain(a) == plain(b)
}

/// How much the library prefers a release, and the names of what it matched.
///
/// `season_group` is the group the season started with, given only when the library keeps to it.
/// It ranks above the list: one group for a whole season is the point of keeping to it.
pub fn score(
    entries: &[String],
    season_group: Option<&str>,
    release_title: &str,
    release_group: Option<&str>,
    dubs: &Dubs,
) -> (i64, Vec<String>) {
    let mut total = 0i64;
    let mut matched = Vec::new();
    if let (Some(wanted), Some(got)) = (season_group, release_group)
        && same_group(wanted, got)
    {
        total += 1 << MAX_ENTRIES;
        matched.push(SAME_GROUP.to_string());
    }
    for (index, entry) in entries.iter().take(MAX_ENTRIES).enumerate() {
        if is_met(entry, release_title, dubs) {
            total += 1 << (MAX_ENTRIES - 1 - index);
            matched.push(entry.trim().to_string());
        }
    }
    (total, matched)
}

/// The name shown for a pack of a whole season of a season that has aired.
pub const WHOLE_SEASON: &str = "Whole season";

/// One step of preference in the final score. Larger than every step of quality together:
/// what the library or the title prefers is taken before a better quality.
pub const PREFERENCE_STEP: i64 = 16_000_000_000;
/// One step of quality in the final score. Larger than a whole-season pack's place and every
/// indexer rank together.
pub const QUALITY_STEP: i64 = 160_000_000;
/// What a pack of a whole season that has aired gains: less than a step of quality, more than
/// every indexer rank and small difference together. Quality comes first; at the same quality
/// the pack is taken before a single episode, whatever indexer either came from.
pub const PACK_FIRST: i64 = 40_000_000;
/// What a release loses that is much smaller than the file there: less than a step of quality, more than everything below it
/// together, also more than a whole-season pack gains.
pub const MUCH_SMALLER: i64 = 80_000_000;
/// What a torrent loses that one seeder has or none, and a release of a group whose posts of the season are incomplete: less than
/// a step of quality, more than a whole-season pack gains and every indexer rank together. So it comes after Usenet and after
/// every other torrent of its quality, whatever indexer they came from.
pub const LIKELY_TO_FAIL: i64 = 62_000_000;
/// What a release loses for each place it stands behind (see `codec::Behind::places`): more than all qualities of a profile
/// together. Three of them are less than a step of preference.
pub const PLACE_BEHIND: i64 = 4_000_000_000;
/// What a pack that is not asked for loses: more than every preference together, so that it
/// stays below every release of the one episode.
const PACK_STEP: i64 = 100_000_000_000_000_000;
/// One step of indexer rank in the final score. Larger than everything below it together:
/// proper, size, and the custom format score.
pub const INDEXER_STEP: i64 = 2_500_000;
/// What a Usenet release adds to its indexer rank: more than the first indexer of the list, so
/// that a library's list orders the indexers of one kind and never puts a torrent before Usenet.
pub const USENET_RANK: i64 = RANKED_INDEXERS as i64 + 1;
/// The first so many indexers of a library's list are told apart; the rest count as not listed.
pub const RANKED_INDEXERS: usize = 7;

/// How much a library prefers the indexer a release came from: the first in its list the most,
/// one not in the list nothing.
pub fn indexer_rank(preferred: &[i64], indexer_id: i64) -> i64 {
    preferred
        .iter()
        .take(RANKED_INDEXERS)
        .position(|id| *id == indexer_id)
        .map_or(0, |position| (RANKED_INDEXERS - position) as i64)
}

/// The score releases are ordered by. What is preferred decides first, then the quality, then
/// the indexer the library prefers (Usenet before a torrent), then the small differences
/// (proper, size, seeders) and the custom formats. The quality profile still says which
/// qualities are allowed at all.
///
/// `verdict_score` counts 1000 for each quality step, with small differences added. A pack
/// that was not asked for comes with 100 steps taken off, and stays below everything else.
pub fn final_score(verdict_score: i64, preference: i64, indexer_rank: i64, format_score: i64) -> i64 {
    let mut quality = (verdict_score + 500).div_euclid(1000);
    let small = verdict_score - quality * 1000;
    let mut score = 0;
    if quality <= -50 {
        quality += 100;
        score -= PACK_STEP;
    }
    score
        + preference * PREFERENCE_STEP
        + quality * QUALITY_STEP
        + indexer_rank * INDEXER_STEP
        + small * 1000
        + format_score
}

#[cfg(test)]
mod tests {
    use super::{missing as missing_for, score as score_for, *};

    /// English is taken, for a title made in Japanese.
    fn english() -> Dubs {
        Dubs::of("en", Some("ja"))
    }

    fn missing<'a>(required: &'a [String], name: &str) -> Option<&'a str> {
        missing_for(required, name, &english())
    }

    fn score(entries: &[String], season_group: Option<&str>, name: &str, group: Option<&str>) -> (i64, Vec<String>) {
        score_for(entries, season_group, name, group, &english())
    }

    #[test]
    fn a_dub_in_a_language_nobody_waits_for_meets_no_wish_for_the_dub() {
        let wish = list(&[ar_catalog::DUAL_AUDIO]);
        for name in [
            "Made.Up.Show.S01E07.PL.DUAL.1080p.WEB-DL.H.264-GRP",
            "Made.Up.Show.S01E07.LATINO.DUAL.1080p.WEB.H264-GRP",
            "Made.Up.Show.S01E07.GERMAN.DUBBED.DL.1080p.WEB.H264-GRP",
        ] {
            assert_eq!(missing(&wish, name), Some(ar_catalog::DUAL_AUDIO), "{name}");
            assert_eq!(score(&wish, None, name, None).0, 0, "{name}");
            assert_eq!(missing_for(&wish, name, &Dubs::of("any", Some("ja"))), None, "{name}");
            // Another word of the same entry, and a word that is not about the dub, count as they are written.
            assert_eq!(missing(&list(&["Dual Audio | GRP"]), name), None, "{name}");
            assert_eq!(missing(&list(&["1080p"]), name), None, "{name}");
        }
        assert_eq!(missing(&wish, "Made.Up.Show.S01E07.DUAL.1080p.WEB.H264-GRP"), None);
    }

    fn list(entries: &[&str]) -> Vec<String> {
        entries.iter().map(|e| e.to_string()).collect()
    }

    #[test]
    fn case_and_the_signs_between_words_do_not_matter() {
        for name in [
            "Show.S01E01.Multi-Audio.1080p",
            "show s01e01 multi.audio 1080p",
            "Show S01E01 multi audio",
            "Show (MULTI_AUDIO, Multi-Subs)",
        ] {
            assert!(matches("Multi Audio", name), "{name}");
            assert!(matches("multi-audio", name), "{name}");
            assert!(matches("Dub | Dubbed | Dual Audio | Multi Audio", name), "{name}");
        }
        // Other words that start the same are not it.
        assert!(!matches("Multi Audio", "Show.S01E01.Multi-Subs.1080p"));
        assert!(!matches("Multi Audio", "Show.S01E01.MultiAudio.1080p"));
    }

    #[test]
    fn an_entry_is_found_as_whole_words() {
        assert!(matches("ToonsHub", "[ToonsHub] Some Show - 03 [1080p]"));
        assert!(matches("toonshub", "Some.Show.S01E03.1080p.WEB-DL-ToonsHub"));
        assert!(matches("Dual Audio", "[Group] Show - 01 [Dual-Audio][1080p]"));
        assert!(matches("Dual Audio", "Show.S01E01.DUAL.AUDIO.1080p"));
        assert!(matches("[SubsPlease]", "[SubsPlease] Show - 01 (1080p)"));
        assert!(!matches("Sub", "[SubsPlease] Show - 01 (1080p)"));
        assert!(!matches("Audio", "Show.S01E01.Audiobook.1080p"));
        assert!(!matches("  ", "anything"));
    }

    #[test]
    fn one_of_several_is_enough_and_every_requirement_must_hold() {
        let dub = "Dub | Dubbed | Dual Audio";
        assert!(matches(dub, "[Group] Show - 01 [Dual-Audio]"));
        assert!(matches(dub, "Show.S01E01.DUBBED.1080p"));
        assert!(!matches(dub, "[SubsPlease] Show - 01 (1080p)"));
        let required = list(&[dub, "1080p"]);
        assert_eq!(missing(&required, "Show.S01E01.DUBBED.1080p"), None);
        assert_eq!(missing(&required, "Show.S01E01.DUBBED.720p"), Some("1080p"));
        assert_eq!(missing(&required, "Show.S01E01.1080p"), Some(dub));
    }

    #[test]
    fn dual_audio_is_found_in_the_ways_releases_write_it() {
        let dub = ar_catalog::DUAL_AUDIO;
        for name in [
            "[Group] Show - 01 [Dual-Audio][1080p]",
            "Show.S01E01.1080p.CR.WEB-DL.DUAL.AAC2.0.H.264-ToonsHub",
            "Show S01E01 1080p Multi Audio",
            "Show.S01E01.DUBBED.1080p",
            "[Group] Show - 01 (English Dub)",
        ] {
            assert!(matches(dub, name), "{name}");
        }
        // Subtitles in several languages, or a group with "sub" in its name, are not a dub.
        for name in ["[SubsPlease] Show - 01 (1080p)", "Show.S01E01.Multi-Subs.1080p", "Show.S01E01.MULTi.1080p"] {
            assert!(!matches(dub, name), "{name}");
        }
    }

    #[test]
    fn the_group_comes_from_the_parser_or_the_first_tag() {
        assert_eq!(group_of("Show.S01E01.1080p-GRP", Some("GRP")).as_deref(), Some("GRP"));
        assert_eq!(group_of("[Erai-raws] Show - 01 [1080p]", None).as_deref(), Some("Erai-raws"));
        assert_eq!(group_of("Show - 01 [1080p]", None), None);
        assert_eq!(group_of("[unclosed Show - 01", None), None);
    }

    #[test]
    fn an_earlier_entry_beats_all_later_ones_together() {
        let entries = list(&["ToonsHub", "SubsPlease", "Erai-raws", "Dual Audio"]);
        let of = |title: &str| score(&entries, None, title, group_of(title, None).as_deref()).0;
        let toons = of("[ToonsHub] Show - 01 [1080p]");
        let subs_dual = of("[SubsPlease] Show - 01 [Dual Audio][1080p]");
        let erai = of("[Erai-raws] Show - 01 [1080p]");
        let dual_only = of("[Other] Show - 01 [Dual Audio]");
        assert!(toons > subs_dual && subs_dual > erai && erai > dual_only && dual_only > 0);
        assert!(of("[ToonsHub] Show - 01 [Dual Audio]") > toons);
        assert_eq!(of("[Nobody] Show - 01"), 0);
    }

    #[test]
    fn the_group_the_season_started_with_ranks_above_the_list() {
        let entries = list(&["ToonsHub", "SubsPlease"]);
        let title = "[SubsPlease] Show - 02 [1080p]";
        let (kept, names) = score(&entries, Some("subsplease"), title, Some("SubsPlease"));
        let (listed, _) = score(&entries, Some("SubsPlease"), "[ToonsHub] Show - 02", Some("ToonsHub"));
        assert!(kept > listed);
        assert_eq!(names, [SAME_GROUP, "SubsPlease"]);
    }

    #[test]
    fn preference_then_quality_then_indexer_then_the_rest() {
        let all = (1 << (MAX_ENTRIES + 2)) - 1;
        let top = RANKED_INDEXERS as i64;
        // The last preference outweighs the best quality, indexer, formats and all the rest.
        assert!(final_score(1000 - 250, 1, 0, -900_000) > final_score(40_000 + 100, 0, USENET_RANK + top, 900_000));
        // An earlier preference outweighs every later one together.
        assert!(final_score(1000, 2, 0, 0) > final_score(40_000, 1, top, 900_000));
        // With the same preference, one quality step outweighs every indexer rank and the rest.
        assert!(final_score(2000 - 250, 3, 0, -900_000) > final_score(1000 + 100, 3, USENET_RANK + top, 900_000));
        // The last indexer rank outweighs torrent, size and formats together.
        assert!(final_score(1000 - 250, 0, 1, -900_000) > final_score(1000 + 100, 0, 0, 900_000));
        // Usenet outweighs the best indexer of the list.
        assert!(final_score(1000, 0, USENET_RANK, -900_000) > final_score(1000 + 100, 0, top, 900_000));
        // With nothing else to tell them apart, a proper wins and a torrent loses.
        assert!(final_score(1100, 0, 0, 0) > final_score(1000, 0, 0, 0));
        assert!(final_score(1000, 0, 0, 0) > final_score(800, 0, 0, 0));
        // A pack that was not asked for stays below every single episode, whatever it matches.
        assert!(final_score(1000, 0, 0, 0) > final_score(40_000 - 100_000, all, USENET_RANK + top, 900_000));
        // Nothing runs over the edge of the number.
        assert!(final_score(60_000, all, USENET_RANK + top, 900_000) > 0);
        assert!(final_score(-100_000, 0, 0, -900_000) < 0);
        // A much smaller file loses to every other of its quality, also as a whole season, and to none of a lower one.
        let most = USENET_RANK + top;
        assert!(
            final_score(2000 - 250, 0, 0, -900_000) > final_score(2100, 0, most, 900_000) + PACK_FIRST - MUCH_SMALLER
        );
        assert!(
            final_score(2000 - 250, 0, 0, -900_000) - MUCH_SMALLER > final_score(1100, 0, most, 900_000) + PACK_FIRST
        );
        // One place behind loses to every quality there is, and only what is preferred brings it forward.
        let all_qualities = ar_parser::QUALITIES.len() as i64 * 1000;
        let (worst, best) =
            (final_score(1000 - 250, 1, 0, -900_000), final_score(all_qualities + 100, 1, most, 900_000));
        assert!(worst - MUCH_SMALLER > best + PACK_FIRST - PLACE_BEHIND);
        let without = final_score(all_qualities + 100, 0, most, 900_000) + PACK_FIRST;
        assert!(worst - MUCH_SMALLER - 3 * PLACE_BEHIND > without);
    }

    #[test]
    fn the_first_indexers_of_the_list_are_ranked() {
        assert!(indexer_rank(&[5, 9], 5) > indexer_rank(&[5, 9], 9));
        assert!(indexer_rank(&[5, 9], 9) > indexer_rank(&[5, 9], 2));
        assert_eq!(indexer_rank(&[], 5), 0);
        assert_eq!(indexer_rank(&[1, 2, 3, 4, 5, 6, 7, 8], 8), 0);
    }
}
