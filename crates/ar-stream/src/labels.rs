//! What tracks and chapters are called: language tags, names that differ, and the parts of an
//! episode a player can skip.

use serde::Serialize;

use crate::facts::{Chapter, Stream};

/// The languages films are likely to have: ISO 639-2 (both forms), ISO 639-1 and the English name.
const LANGUAGES: &[(&str, &str, &str)] = &[
    ("ara", "ar", "Arabic"),
    ("baq eus", "eu", "Basque"),
    ("ben", "bn", "Bengali"),
    ("bul", "bg", "Bulgarian"),
    ("cat", "ca", "Catalan"),
    ("chi zho", "zh", "Chinese"),
    ("hrv", "hr", "Croatian"),
    ("cze ces", "cs", "Czech"),
    ("dan", "da", "Danish"),
    ("dut nld", "nl", "Dutch"),
    ("eng", "en", "English"),
    ("est", "et", "Estonian"),
    ("fil", "fil", "Filipino"),
    ("fin", "fi", "Finnish"),
    ("fre fra", "fr", "French"),
    ("glg", "gl", "Galician"),
    ("geo kat", "ka", "Georgian"),
    ("ger deu", "de", "German"),
    ("gre ell", "el", "Greek"),
    ("heb", "he", "Hebrew"),
    ("hin", "hi", "Hindi"),
    ("hun", "hu", "Hungarian"),
    ("ice isl", "is", "Icelandic"),
    ("ind", "id", "Indonesian"),
    ("gle", "ga", "Irish"),
    ("ita", "it", "Italian"),
    ("jpn", "ja", "Japanese"),
    ("kan", "kn", "Kannada"),
    ("kor", "ko", "Korean"),
    ("lav", "lv", "Latvian"),
    ("lit", "lt", "Lithuanian"),
    ("mac mkd", "mk", "Macedonian"),
    ("may msa", "ms", "Malay"),
    ("mal", "ml", "Malayalam"),
    ("mar", "mr", "Marathi"),
    ("nob", "nb", "Norwegian Bokmål"),
    ("nno", "nn", "Norwegian Nynorsk"),
    ("nor", "no", "Norwegian"),
    ("per fas", "fa", "Persian"),
    ("pol", "pl", "Polish"),
    ("por", "pt", "Portuguese"),
    ("rum ron", "ro", "Romanian"),
    ("rus", "ru", "Russian"),
    ("srp", "sr", "Serbian"),
    ("slo slk", "sk", "Slovak"),
    ("slv", "sl", "Slovenian"),
    ("spa", "es", "Spanish"),
    ("swe", "sv", "Swedish"),
    ("tam", "ta", "Tamil"),
    ("tel", "te", "Telugu"),
    ("tha", "th", "Thai"),
    ("tur", "tr", "Turkish"),
    ("ukr", "uk", "Ukrainian"),
    ("urd", "ur", "Urdu"),
    ("vie", "vi", "Vietnamese"),
    ("wel cym", "cy", "Welsh"),
];

fn language(code: &str) -> Option<&'static (&'static str, &'static str, &'static str)> {
    let main = code.split(['-', '_']).next().unwrap_or(code).to_ascii_lowercase();
    LANGUAGES.iter().find(|(long, short, _)| *short == main || long.split(' ').any(|l| l == main))
}

/// A file's language code as BCP 47 wants it: `en` for `eng`, `pt-BR` for `por-BR`. None when it is
/// not a language tag at all, which a playlist must not carry.
pub fn bcp47(code: &str) -> Option<String> {
    let code = code.trim().replace('_', "-");
    let mut parts = code.split('-');
    let main = parts.next()?;
    if !(2..=8).contains(&main.len()) || !main.chars().all(|c| c.is_ascii_alphabetic()) || main == "und" {
        return None;
    }
    let mut out = language(main).map_or_else(|| main.to_ascii_lowercase(), |l| l.1.to_string());
    for p in parts {
        if p.is_empty() || p.len() > 8 || !p.chars().all(|c| c.is_ascii_alphanumeric()) {
            break;
        }
        out.push('-');
        out.push_str(p);
    }
    Some(out)
}

/// What a track is called: its title, else its language in English, else `fallback`.
pub fn name(track: &Stream, fallback: &str) -> String {
    let title = track.title.as_deref().map(str::trim).filter(|t| !t.is_empty()).map(str::to_string);
    title
        .or_else(|| track.language.as_deref().map(|l| language(l).map_or_else(|| l.to_string(), |l| l.2.to_string())))
        .unwrap_or_else(|| format!("{fallback} {}", track.index))
}

/// Make names in one group differ, as HLS asks: a player may join two tracks of one name. First
/// with what sets the track apart, then with a number.
pub fn make_unique(names: &mut [String], details: &[String]) {
    let clean = |s: &str| s.replace('"', "'").replace(['\n', '\r'], " ");
    for n in names.iter_mut() {
        *n = clean(n);
    }
    let first = names.to_vec();
    for (i, n) in names.iter_mut().enumerate() {
        let shared = first.iter().filter(|o| *o == n).count() > 1;
        if let (true, Some(d)) = (shared, details.get(i).filter(|d| !d.is_empty())) {
            *n = format!("{n} ({})", clean(d));
        }
    }
    for i in 0..names.len() {
        let base = names[i].clone();
        let mut number = 2;
        while names[..i].contains(&names[i]) {
            names[i] = format!("{base} {number}");
            number += 1;
        }
    }
}

/// "5.1" for six channels.
pub fn channels(count: u32) -> String {
    match count {
        1 => "mono".into(),
        2 => "stereo".into(),
        n @ 3..=8 if n != 5 => format!("{}.1", n - 1),
        n => format!("{n} channels"),
    }
}

/// A part of the item a player can offer to skip.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Mark {
    /// intro, recap, credits or preview.
    pub kind: &'static str,
    pub start: f64,
    pub end: f64,
}

/// The longest an intro, a recap or a preview is believed to be: a film's first chapter is often
/// called "Opening" too.
const LONGEST_INTRO: f64 = 180.0;
const LONGEST_RECAP: f64 = 300.0;

/// Marks from the names people give chapters. Only names that say it plainly count.
pub fn marks(chapters: &[Chapter], duration: f64) -> Vec<Mark> {
    chapters
        .iter()
        .filter_map(|c| {
            let title = c.title.as_deref()?.to_lowercase();
            let words: Vec<&str> = title.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
            // "Intro 1" and "OP2" are the same as without the number.
            let words = match words.split_last() {
                Some((last, rest)) if !rest.is_empty() && last.chars().all(|c| c.is_ascii_digit()) => rest,
                _ => &words[..],
            };
            let name = words.join(" ");
            let name = name.trim_end_matches(|c: char| c.is_ascii_digit());
            let long = c.end - c.start;
            let kind = match name {
                "intro" | "introduction" | "opening" | "op" | "ncop" | "opening credits" | "opening titles"
                | "opening theme" | "opening song" | "main title" | "main titles" | "title sequence" | "theme song" => {
                    (long <= LONGEST_INTRO).then_some("intro")
                }
                "recap" | "previously" | "previously on" | "last time" | "last time on" => {
                    (long <= LONGEST_RECAP).then_some("recap")
                }
                // "Credits" at the start are the opening ones.
                "credits" | "end credits" | "closing credits" | "ending" | "ed" | "nced" | "ending credits"
                | "ending theme" | "ending song" | "end titles" | "outro" => {
                    (c.start > duration * 0.5).then_some("credits")
                }
                "preview" | "next episode" | "next time" | "next time on" | "next episode preview" | "next on" => {
                    (c.start > duration * 0.5 && long <= LONGEST_INTRO).then_some("preview")
                }
                _ => None,
            }?;
            (long > 1.0).then_some(Mark { kind, start: c.start, end: c.end })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_codes_become_tags() {
        for (from, to) in
            [("eng", "en"), ("ger", "de"), ("deu", "de"), ("por-BR", "pt-BR"), ("en", "en"), ("yue", "yue")]
        {
            assert_eq!(bcp47(from).as_deref(), Some(to), "{from}");
        }
        assert_eq!(bcp47("English 5.1"), None);
        assert_eq!(bcp47("und"), None);
        assert_eq!(bcp47(""), None);
    }

    #[test]
    fn names_in_a_group_differ() {
        let mut names: Vec<String> =
            ["English", "English", "French", "English", "Say \"hi\""].map(String::from).to_vec();
        let details: Vec<String> =
            ["5.1, ac3", "stereo, aac", "5.1, ac3", "stereo, aac", ""].map(String::from).to_vec();
        make_unique(&mut names, &details);
        assert_eq!(
            names,
            ["English (5.1, ac3)", "English (stereo, aac)", "French", "English (stereo, aac) 2", "Say 'hi'"]
        );
    }

    #[test]
    fn chapter_names_say_what_can_be_skipped() {
        let c = |start: f64, end: f64, title: &str| Chapter { start, end, title: Some(title.into()) };
        let list = [
            c(0.0, 60.0, "Previously on..."),
            c(60.0, 150.0, "OP"),
            c(150.0, 1200.0, "Part A"),
            c(1200.0, 1290.0, "Ending 2"),
            c(1290.0, 1320.0, "Preview"),
        ];
        let kinds: Vec<_> = marks(&list, 1320.0).into_iter().map(|m| (m.kind, m.start)).collect();
        assert_eq!(kinds, [("recap", 0.0), ("intro", 60.0), ("credits", 1200.0), ("preview", 1290.0)]);
        // A film: a long "Opening", an "Ending" in the middle and numbered chapters say nothing.
        let film = [c(0.0, 500.0, "Opening"), c(500.0, 900.0, "Ending"), c(900.0, 6000.0, "Chapter 03")];
        assert!(marks(&film, 6000.0).is_empty());
    }
}
