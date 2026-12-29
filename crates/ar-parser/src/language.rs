//! The language a release says it is spoken in.
//!
//! Most releases say nothing, and are then in the language the title was made in. A dubbed
//! release names its language near the technical details: `Title.1968.FRENCH.720p.BluRay`,
//! `Title.2019.German.DL.1080p`, `Title.2019.1080p.BluRay.iTA.ENG`.

/// What a release name says about its sound.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Spoken {
    /// The languages named, as codes such as `fr`, without repeats. Empty when none is named.
    pub codes: Vec<&'static str>,
    /// The release says it has more than one sound track (`MULTi`, `DUAL`, `German.DL`). One of
    /// them is then almost always the language the title was made in.
    pub several: bool,
}

/// Words a release uses for a language, and the code of that language.
const WORDS: &[(&str, &str)] = &[
    ("english", "en"),
    ("eng", "en"),
    ("french", "fr"),
    ("truefrench", "fr"),
    ("vf", "fr"),
    ("vff", "fr"),
    ("vfq", "fr"),
    ("vfi", "fr"),
    ("vf2", "fr"),
    ("german", "de"),
    ("italian", "it"),
    ("ita", "it"),
    ("spanish", "es"),
    ("espanol", "es"),
    ("español", "es"),
    ("castellano", "es"),
    ("latino", "es"),
    ("portuguese", "pt"),
    ("dublado", "pt"),
    ("dutch", "nl"),
    ("flemish", "nl"),
    ("russian", "ru"),
    ("rus", "ru"),
    ("polish", "pl"),
    ("pldub", "pl"),
    ("lektor", "pl"),
    ("swedish", "sv"),
    ("danish", "da"),
    ("norwegian", "no"),
    ("finnish", "fi"),
    ("turkish", "tr"),
    ("hungarian", "hu"),
    ("hun", "hu"),
    ("czech", "cs"),
    ("greek", "el"),
    ("hebrew", "he"),
    ("arabic", "ar"),
    ("hindi", "hi"),
    ("tamil", "ta"),
    ("telugu", "te"),
    ("korean", "ko"),
    ("chinese", "zh"),
    ("mandarin", "zh"),
    ("cantonese", "zh"),
    ("japanese", "ja"),
    ("jap", "ja"),
    ("jpn", "ja"),
    ("thai", "th"),
    ("vietnamese", "vi"),
    ("ukrainian", "uk"),
    ("ukr", "uk"),
    ("romanian", "ro"),
    ("bulgarian", "bg"),
];

/// Codes and the names shown for them.
const NAMES: &[(&str, &str)] = &[
    ("en", "English"),
    ("fr", "French"),
    ("de", "German"),
    ("it", "Italian"),
    ("es", "Spanish"),
    ("pt", "Portuguese"),
    ("nl", "Dutch"),
    ("ru", "Russian"),
    ("pl", "Polish"),
    ("sv", "Swedish"),
    ("da", "Danish"),
    ("no", "Norwegian"),
    ("fi", "Finnish"),
    ("tr", "Turkish"),
    ("hu", "Hungarian"),
    ("cs", "Czech"),
    ("el", "Greek"),
    ("he", "Hebrew"),
    ("ar", "Arabic"),
    ("hi", "Hindi"),
    ("ta", "Tamil"),
    ("te", "Telugu"),
    ("ko", "Korean"),
    ("zh", "Chinese"),
    ("ja", "Japanese"),
    ("th", "Thai"),
    ("vi", "Vietnamese"),
    ("uk", "Ukrainian"),
    ("ro", "Romanian"),
    ("bg", "Bulgarian"),
];

/// The name of a language, such as `French` for `fr`. A code that is not known is given back.
pub fn language_name(code: &str) -> &str {
    NAMES.iter().find(|(c, _)| *c == code).map_or(code, |(_, name)| name)
}

/// A language code reduced to what is compared: lower case, no region, and one code where
/// sources use two (`cn` and `zh`, `nb` and `no`).
pub fn language_code(code: &str) -> String {
    let code = code.trim().to_lowercase();
    let code = code.split(['-', '_']).next().unwrap_or_default();
    match code {
        "cn" => "zh".into(),
        "nb" | "nn" => "no".into(),
        other => other.into(),
    }
}

/// The three-letter codes video files carry, and the code used here.
const FILE_CODES: &[(&str, &str)] = &[
    ("eng", "en"),
    ("fre", "fr"),
    ("fra", "fr"),
    ("ger", "de"),
    ("deu", "de"),
    ("ita", "it"),
    ("spa", "es"),
    ("por", "pt"),
    ("dut", "nl"),
    ("nld", "nl"),
    ("rus", "ru"),
    ("pol", "pl"),
    ("swe", "sv"),
    ("dan", "da"),
    ("nor", "no"),
    ("nob", "no"),
    ("nno", "no"),
    ("fin", "fi"),
    ("tur", "tr"),
    ("hun", "hu"),
    ("cze", "cs"),
    ("ces", "cs"),
    ("gre", "el"),
    ("ell", "el"),
    ("heb", "he"),
    ("ara", "ar"),
    ("hin", "hi"),
    ("tam", "ta"),
    ("tel", "te"),
    ("kor", "ko"),
    ("chi", "zh"),
    ("zho", "zh"),
    ("cmn", "zh"),
    ("yue", "zh"),
    ("jpn", "ja"),
    ("tha", "th"),
    ("vie", "vi"),
    ("ukr", "uk"),
    ("rum", "ro"),
    ("ron", "ro"),
    ("bul", "bg"),
];

/// The language a track of a file is marked with, as [`language_code`] writes it. None when the mark says
/// nothing (`und`).
pub fn track_language(mark: &str) -> Option<String> {
    let code = language_code(mark);
    if matches!(code.as_str(), "" | "und" | "mul" | "mis" | "zxx" | "qaa") {
        return None;
    }
    Some(FILE_CODES.iter().find(|(long, _)| *long == code).map_or(code, |(_, short)| short.to_string()))
}

fn code_of(word: &str) -> Option<&'static str> {
    WORDS.iter().find(|(w, _)| *w == word).map(|(_, code)| *code)
}

/// Words that say what a file is made of. Languages are named beside or after them.
fn technical(word: &str) -> bool {
    const SET: &[&str] = &[
        "4k", "uhd", "bluray", "blu", "bdrip", "brrip", "bdremux", "remux", "webrip", "webdl", "web", "hdtv", "pdtv",
        "dvdrip", "dvd", "dvdr", "hdrip", "x264", "x265", "h264", "h265", "hevc", "avc", "xvid", "divx", "ac3", "eac3",
        "dts", "aac", "truehd", "atmos", "flac", "hdr", "hdr10", "10bit", "proper", "repack", "internal", "hdcam",
        "telesync", "amzn", "nf",
    ];
    let resolution = word.len() >= 4
        && word.len() <= 5
        && (word.ends_with('p') || word.ends_with('i'))
        && word[..word.len() - 1].chars().all(|c| c.is_ascii_digit());
    resolution || SET.contains(&word) || word.starts_with("ddp") || (word.starts_with("dd") && word.len() == 3)
}

fn about_subtitles(word: &str) -> bool {
    word.starts_with("sub") || word == "vost"
}

/// Words that may stand between a language and the technical details and still belong to it.
fn beside_language(word: &str) -> bool {
    code_of(word).is_some()
        || matches!(word, "multi" | "dual" | "dl" | "ml" | "audio" | "dub" | "dubbed" | "and" | "line" | "md" | "ld")
        || about_subtitles(word)
}

fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
}

/// What the release name says about its sound. `title` is the title as the name writes it;
/// what is part of it is not read, so that "The French Dispatch" is not taken for French.
///
/// A language counts where releases write it: directly before the technical details, or among
/// them. A word of an episode's name, as in `S01E05.The.French.Connection.1080p`, does not.
/// A language of the subtitles (`German.Subbed`, `Multi-Subs`, `VOSTFR`) does not either.
pub fn spoken(release_name: &str, title: Option<&str>) -> Spoken {
    let all = words(release_name);
    let title = title.map(words).unwrap_or_default();
    let start = if title.is_empty() {
        0
    } else {
        all.windows(title.len()).position(|w| w == title.as_slice()).map_or(0, |at| at + title.len())
    };
    let first_technical = (start..all.len()).find(|i| technical(&all[*i])).unwrap_or(all.len());
    let mut found = Spoken::default();
    for i in start..all.len() {
        let word = all[i].as_str();
        let several = match word {
            "multi" | "dual" | "ml" => true,
            // "German.DL" is two languages; "WEB-DL" is a source.
            "dl" => i > 0 && all[i - 1] != "web",
            _ => false,
        };
        let code = code_of(word);
        if !several && code.is_none() {
            continue;
        }
        let in_place = i > first_technical || all[i..first_technical].iter().all(|w| beside_language(w));
        let subtitles = all.get(i + 1).is_some_and(|next| about_subtitles(next))
            || (i > 0 && (all[i - 1] == "sub" || all[i - 1] == "subs" || all[i - 1] == "subtitles"));
        if !in_place || subtitles {
            continue;
        }
        if several {
            found.several = true;
        } else if let Some(code) = code
            && !found.codes.contains(&code)
        {
            found.codes.push(code);
        }
    }
    found
}

/// The language that keeps a release from being taken: the first it names, when it names
/// languages and none of them is in `taken`. A release with several sound tracks is let
/// through, and so is one that names nothing.
pub fn unwanted_language(spoken: &Spoken, taken: &[String]) -> Option<&'static str> {
    if spoken.several || spoken.codes.iter().any(|code| taken.iter().any(|t| t == code)) {
        return None;
    }
    spoken.codes.first().copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes(name: &str, title: &str) -> Vec<&'static str> {
        spoken(name, Some(title)).codes
    }

    #[test]
    fn a_dub_names_its_language_beside_the_details() {
        let night = "Night Of The Living Dead";
        assert_eq!(codes("Night.Of.The.Living.Dead.1968.FRENCH.720p.BluRay.x264-AiRLiNE", night), ["fr"]);
        assert_eq!(codes("Night.Of.The.Living.Dead.1968.TRUEFRENCH.DVDRip.XviD-GRP", night), ["fr"]);
        assert_eq!(codes("Night.Of.The.Living.Dead.1968.1080p.BluRay.iTA.ENG.x264-GRP", night), ["it", "en"]);
        assert_eq!(codes("Night.Of.The.Living.Dead.1968.German.AC3.1080p.BluRay.x264-GRP", night), ["de"]);
        assert_eq!(codes("Show.S01E05.GERMAN.1080p.WEB.h264-GRP", "Show"), ["de"]);
        assert_eq!(codes("[Group] Show - 01 (English Dub) [1080p]", "Show"), ["en"]);
        assert_eq!(codes("Night.Of.The.Living.Dead.1968.720p.BluRay.x264-GRP", night), Vec::<&str>::new());
    }

    #[test]
    fn the_marks_of_tracks_are_one_code_a_language() {
        for (mark, code) in [("jpn", "ja"), ("ja", "ja"), ("ger", "de"), ("deu", "de"), ("en-US", "en"), ("fil", "fil")]
        {
            assert_eq!(track_language(mark).as_deref(), Some(code), "{mark}");
        }
        assert_eq!((track_language("und"), track_language(" ")), (None, None));
    }

    #[test]
    fn several_sound_tracks_are_told() {
        let dl = spoken("Movie.2019.German.DL.1080p.BluRay.x264-GRP", Some("Movie"));
        assert!(dl.several);
        assert_eq!(dl.codes, ["de"]);
        assert!(spoken("Movie.2019.MULTi.1080p.BluRay.x264-GRP", Some("Movie")).several);
        assert!(spoken("[Group] Show - 01 [1080p][Dual-Audio]", Some("Show")).several);
        // A source, not a second language.
        assert!(!spoken("Movie.2019.1080p.WEB-DL.DD5.1.H.264-GRP", Some("Movie")).several);
    }

    #[test]
    fn the_title_and_the_name_of_an_episode_are_not_read() {
        assert!(codes("The.French.Dispatch.2021.1080p.BluRay.x264-GRP", "The French Dispatch").is_empty());
        assert_eq!(codes("The.French.Dispatch.2021.FRENCH.1080p.BluRay.x264-GRP", "The French Dispatch"), ["fr"]);
        assert!(codes("Show.S01E05.The.French.Connection.1080p.WEB.h264-GRP", "Show").is_empty());
        assert!(codes("German.Angst.2015.1080p.BluRay.x264-GRP", "German Angst").is_empty());
    }

    #[test]
    fn the_language_of_subtitles_is_not_the_sound() {
        assert!(codes("Movie.2019.German.Subbed.1080p.BluRay.x264-GRP", "Movie").is_empty());
        assert!(codes("Movie.2019.1080p.BluRay.x264.ENG.SUBS-GRP", "Movie").is_empty());
        assert!(codes("Movie.2019.VOSTFR.1080p.WEB.x264-GRP", "Movie").is_empty());
        let subs = spoken("Show.S01E01.1080p.WEB.Multi-Subs.x264-GRP", Some("Show"));
        assert!(!subs.several && subs.codes.is_empty());
    }

    #[test]
    fn a_release_in_a_language_that_is_not_taken_is_told() {
        let taken = |codes: &[&str]| codes.iter().map(|c| c.to_string()).collect::<Vec<_>>();
        let french = spoken("Movie.1968.FRENCH.720p.BluRay.x264-GRP", Some("Movie"));
        assert_eq!(unwanted_language(&french, &taken(&["en"])), Some("fr"));
        assert_eq!(unwanted_language(&french, &taken(&["en", "fr"])), None);
        let both = spoken("Movie.1968.720p.BluRay.iTA.ENG.x264-GRP", Some("Movie"));
        assert_eq!(unwanted_language(&both, &taken(&["en"])), None);
        let dual = spoken("Movie.2019.German.DL.1080p.BluRay.x264-GRP", Some("Movie"));
        assert_eq!(unwanted_language(&dual, &taken(&["en"])), None);
        let plain = spoken("Movie.1968.720p.BluRay.x264-GRP", Some("Movie"));
        assert_eq!(unwanted_language(&plain, &taken(&["en"])), None);
    }

    #[test]
    fn codes_are_compared_without_region() {
        assert_eq!(language_code("pt-BR"), "pt");
        assert_eq!(language_code(" EN "), "en");
        assert_eq!(language_code("cn"), "zh");
        assert_eq!(language_name("fr"), "French");
        assert_eq!(language_name("xx"), "xx");
    }
}
