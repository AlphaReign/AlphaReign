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
    ("castilian", "es"),
    ("latino", "es"),
    ("portuguese", "pt"),
    ("dublado", "pt"),
    // "Dual Áudio" is written in Brazil.
    ("áudio", "pt"),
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
    ("slovak", "sk"),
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

/// Short forms that are too short or too common to be a language anywhere else. They count only in a row of languages that
/// holds a word for the sound: `PL.DUAL`, `Dual Audio JA+EN`, `GER.DL`. `iT` is none: that is a shop (`iT.WEB-DL`).
const SHORT: &[(&str, &str)] = &[
    ("en", "en"),
    ("ja", "ja"),
    ("jp", "ja"),
    ("de", "de"),
    ("ger", "de"),
    ("deu", "de"),
    ("fr", "fr"),
    ("fre", "fr"),
    ("fra", "fr"),
    ("es", "es"),
    ("esp", "es"),
    ("spa", "es"),
    ("lat", "es"),
    ("cast", "es"),
    ("pt", "pt"),
    ("br", "pt"),
    ("ptbr", "pt"),
    ("por", "pt"),
    ("nl", "nl"),
    ("ru", "ru"),
    ("pl", "pl"),
    ("pol", "pl"),
    ("tr", "tr"),
    ("tur", "tr"),
    ("hu", "hu"),
    ("cz", "cs"),
    ("cze", "cs"),
    ("sk", "sk"),
    ("ro", "ro"),
    ("bg", "bg"),
    ("gre", "el"),
    ("heb", "he"),
    ("ara", "ar"),
    ("hin", "hi"),
    ("tam", "ta"),
    ("tel", "te"),
    ("kr", "ko"),
    ("kor", "ko"),
    ("cn", "zh"),
    ("chi", "zh"),
    ("chs", "zh"),
    ("tha", "th"),
    ("vie", "vi"),
    ("ua", "uk"),
    ("swe", "sv"),
    ("dan", "da"),
    ("nor", "no"),
    ("fin", "fi"),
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
    ("sk", "Slovak"),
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
    word.starts_with("sub") || word.starts_with("vost") || subtitles_themselves(word)
}

/// One word that says it all, such as `MSubs` or `EngSub`: it says nothing of the words beside it.
fn subtitles_themselves(word: &str) -> bool {
    !word.starts_with("sub") && (word.ends_with("sub") || word.ends_with("subs") || word.ends_with("subbed"))
}

/// Words that may stand between a language and the technical details and still belong to it.
fn beside_language(word: &str) -> bool {
    code_of(word).is_some()
        || SHORT.iter().any(|(w, _)| *w == word)
        || matches!(word, "multi" | "dual" | "dl" | "ml" | "audio" | "dub" | "dubbed" | "and" | "line" | "md" | "ld")
        || about_subtitles(word)
}

fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
}

/// Whether a word says that there is more than one sound track.
fn says_several(all: &[String], at: usize) -> bool {
    match all[at].as_str() {
        "multi" | "dual" => true,
        // Only German releases write these for two or more languages. In "WEB-DL" and "TV-DL" it is a download.
        "dl" | "ml" => {
            let german = |w: &String| matches!(w.as_str(), "german" | "ger" | "deu" | "de");
            let source = at > 0 && matches!(all[at - 1].as_str(), "web" | "tv" | "hdtv");
            !source && all.iter().any(german)
        }
        _ => false,
    }
}

/// The language of a short form that stands in a row of languages with a word for the sound.
fn short_code(all: &[String], at: usize) -> Option<&'static str> {
    let code = SHORT.iter().find(|(w, _)| *w == all[at]).map(|(_, code)| *code)?;
    let for_sound = |i: usize| says_several(all, i) || matches!(all[i].as_str(), "audio" | "áudio" | "dub" | "dubbed");
    let in_row = |i: &usize| beside_language(&all[*i]) && !about_subtitles(&all[*i]);
    let after = (at + 1..all.len()).take_while(in_row).any(for_sound);
    (after || (0..at).rev().take_while(in_row).any(for_sound)).then_some(code)
}

/// Whether what stands at a place is said of the subtitles: `ENG.SUBS`, `Multi-Subs`, `SUB.iTA.ENG`.
fn of_subtitles(all: &[String], at: usize) -> bool {
    let language = |i: usize| code_of(&all[i]).is_some() || SHORT.iter().any(|(w, _)| *w == all[i]);
    let about = |i: usize| about_subtitles(&all[i]) && !subtitles_themselves(&all[i]);
    if all.get(at + 1).is_some_and(|next| matches!(next.as_str(), "audio" | "áudio" | "dub" | "dubbed")) {
        return false;
    }
    // "ITA.ENG.SUB.ITA": the word for subtitles belongs to what follows it, where a language does.
    if at + 1 < all.len() && about(at + 1) {
        return all[at] == "multi" || !(at + 2 < all.len() && language(at + 2));
    }
    let before = (0..at).rev().find(|i| !language(*i));
    before.is_some_and(|i| matches!(all[i].as_str(), "sub" | "subs" | "subtitles"))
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
        let several = says_several(&all, i);
        let code = code_of(word).or_else(|| short_code(&all, i));
        if !several && code.is_none() {
            continue;
        }
        // "Dual Audio" says it wherever it stands.
        let in_place = (several && all.get(i + 1).is_some_and(|next| next == "audio"))
            || i > first_technical
            || all[i..first_technical].iter().all(|w| beside_language(w));
        // "MULTi.VOSTFR": the sound is in several languages, and who adds French subtitles adds the French sound.
        let french = several && all[start..].iter().any(|w| w == "vostfr" || w == "subfrench");
        if !in_place || (!french && of_subtitles(&all, i)) {
            continue;
        }
        if several {
            found.several = true;
            if french && !found.codes.contains(&"fr") {
                found.codes.push("fr");
            }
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

impl Spoken {
    /// Whether the sound in this language may be there. Beside `DL`, `Dual` or `Multi` the languages that are named are
    /// the added ones, and what is not named is the original: `German.DL` of a Japanese title is German and Japanese. Where
    /// none or only the original is named, the other one may be any.
    pub fn may_have(&self, code: &str, original: Option<&str>) -> bool {
        if self.codes.contains(&code) {
            return true;
        }
        if !self.several {
            return self.codes.is_empty();
        }
        original.is_none_or(|original| original == code || self.codes.iter().all(|c| *c == original))
    }
}

/// The languages that count as the dub of a title, and what a release name says of it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Dubs {
    /// None: any but the original.
    pub taken: Option<Vec<String>>,
    pub original: Option<String>,
}

impl Dubs {
    /// By the setting "Languages of releases" (empty: English) and the language the title was made in.
    pub fn of(setting: &str, original: Option<&str>) -> Self {
        let setting = if setting.trim().is_empty() { "en" } else { setting };
        let any = setting.split(',').any(|part| part.trim().eq_ignore_ascii_case("any"));
        Self {
            taken: (!any).then(|| setting.split(',').filter_map(track_language).collect()),
            original: original.and_then(track_language),
        }
    }

    pub fn counts(&self, code: &str) -> bool {
        self.original.as_deref() != Some(code)
            && self.taken.as_ref().is_none_or(|taken| taken.iter().any(|t| t == code))
    }

    /// A title made in the only language that is taken has no dub to wait for.
    pub fn any(&self) -> bool {
        self.taken.as_ref().is_none_or(|taken| taken.iter().any(|t| self.original.as_deref() != Some(t)))
    }

    /// Whether a release says that it has the original sound and the dub. One that only says it is dubbed does not: the
    /// original may be gone.
    pub fn says_both(&self, name: &str) -> bool {
        says_two_sounds(name) && !self.is_of_another(name)
    }

    /// Whether the dub a release says it has is one that nobody here waits for: it names languages, and the only ones beside
    /// the original are others. Also when it has two sounds and names both, and neither is the original.
    pub fn is_of_another(&self, name: &str) -> bool {
        if spoken(name, None).codes.is_empty() {
            return false;
        }
        let spoken = spoken(name, title_in(name).as_deref());
        let original = |code: &&str| self.original.as_deref() == Some(*code);
        if spoken.codes.iter().all(|code| original(code)) {
            return false;
        }
        if !spoken.codes.iter().any(|code| self.counts(code)) {
            return true;
        }
        let exactly_two = words(name).iter().any(|w| w == "dual" || w == "dl") && spoken.codes.len() == 2;
        spoken.several && exactly_two && self.original.is_some() && !spoken.codes.iter().any(|code| original(code))
    }
}

/// Whether a release says that it has more than one sound, in whatever languages.
pub fn says_two_sounds(name: &str) -> bool {
    spoken(name, None).several || spoken(name, title_in(name).as_deref()).several
}

/// The title as the name of a release writes it.
pub fn title_in(name: &str) -> Option<String> {
    crate::parse_episode(name)
        .map(|e| e.release.title)
        .or_else(|| crate::parse_anime(name).map(|a| a.title))
        .or_else(|| crate::parse_movie(name).map(|m| m.title))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A library that takes English, for a title made in Japanese, and how each shape of name is read for it
    /// (docs/nightly-search.md, *What a name says of the dub*).
    #[test]
    fn a_dub_counts_only_in_a_language_that_is_wanted() {
        let english = Dubs::of("en", Some("ja"));
        for name in [
            // No language named: the other sound is taken for the dub.
            "Made.Up.Show.S01E07.1080p.WEB-DL.DUAL.AAC2.0.H.264-GRP",
            "[Group] Made Up Show - 07 (Dual Audio) [1080p]",
            "[Group] Made Up Show S01E07 1080p WEB-DL [Dual-Audio][Multi-Subs]",
            "Made.Up.Show.S01E07.MULTi.1080p.WEB.H264-GRP",
            // The dub is named, or the original alone.
            "Made.Up.Show.S01E07.MULTi.ENGLISH.1080p.WEB.H264-GRP",
            "Made.Up.Show.S01E07.MULTi.FRENCH.ENGLISH.1080p.WEB.H264-GRP",
            "[Group] Made Up Show - 07 [BD 1080p][Dual Audio JA+EN]",
            "[Group] Made Up Show - 07 [BD 1080p][Dual Audio][JPN]",
            "Made.Up.Show.S01E07.1080p.CHANNEL.TV-DL.JPN.ENG.DUAL.AAC2.0.H.264.MSubs-GRP",
            "Made.Up.Show.S01E07.1080p.BluRay.DUAL.x264.ENG.SUBS-GRP",
            "Made.Up.Show.S01E07.Dual-Audio-GRP",
            "[Group] Made Up Show Dual Audio S01E07 1080p",
            // A shop, and no Italian.
            "Made.Up.Show.S01E07.1080p.iT.WEB-DL.DUAL.AAC2.0.H.264-GRP",
            // A language that is a word of the title.
            "[Group] The French Lantern - 07 (Dual Audio) [1080p]",
            "[Group] Made Up Greek (Dual Audio) [1080p]",
        ] {
            assert!(english.says_both(name), "{name}");
        }
        for name in [
            "Made.Up.Show.S01E07.German.DL.1080p.BluRay.x264-GRP",
            "Made.Up.Show.S01E07.GERMAN.DUBBED.DL.1080p.WEB.H264-GRP",
            "Made.Up.Show.S01E07.GER.DL.1080p.BluRay.x264-GRP",
            "Made.Up.Show.S01E07.German.ML.1080p.BluRay.x264-GRP",
            "Made.Up.Show.S01E07.iTALiAN.MULTi.1080p.WEB.H264-GRP",
            "Made.Up.Show.S01E07.MULTi.VFF.1080p.BluRay.x264-GRP",
            "Made.Up.Show.S01E07.MULTi.VOSTFR.1080p.WEB.H264-GRP",
            "Made.Up.Show.S01E07.VOSTFR.1080p.WEB.H264-GRP",
            "Made.Up.Show.S01E07.PL.DUAL.1080p.WEB-DL.H.264-GRP",
            "Made.Up.Show.S01E07.1080p.WEB-DL.DUAL.PL-GRP",
            "Made.Up.Show.S01E07.LATINO.DUAL.1080p.WEB.H264-GRP",
            "Made Up Show S01E07 1080p WEB-DL Dual LAT H264-GRP",
            "Made.Up.Show.S01E07.1080p.WEB-DL.DUAL.PT-BR.H264-GRP",
            "Made Up Show S01E07 1080p Dual Áudio WEB-DL-GRP",
            "Made.Up.Show.S01E07.1080p.WEB-DL.MULTi.CZ.SK.H264-GRP",
            "Made.Up.Show.S01E07.1080p.WEB-DL.Hindi.DUAL.H264-GRP",
            // Two sounds, both named, and none is the original.
            "Made.Up.Show.S01E07.1080p.WEB-DL.DUAL.Hindi.English.H264-GRP",
            // No second sound at all.
            "[Group] Made Up Show S01E03 1080p CHANNEL TV-DL AAC2.0 H.264 (Another Name, Multi-Subs)",
            "Made.Up.Show.S01E05.1080p.CHANNEL.TV-DL.JPN.AAC2.0.H.264.MSubs-GRP",
            "Made.Up.Show.S01E05.German.1080p.CHANNEL.TV-DL.AAC2.0.H.264-GRP",
            "Made.Up.Show.S01E05.1080p.CHANNEL.DL.AAC2.0.H.264-GRP",
            "Made.Up.Show.S01E05.1080p.WEB-DL.JPN.AAC2.0.H.264.Multi-Subs-GRP",
            "Made.Up.Show.S01E05.1080p.WEB-DL.AAC2.0.H.264-GRP",
        ] {
            assert!(!english.says_both(name), "{name}");
        }
    }

    #[test]
    fn a_dub_in_another_language_counts_where_that_is_taken() {
        let german = "Made.Up.Show.S01E07.German.DL.1080p.BluRay.x264-GRP";
        assert!(Dubs::of("de", Some("ja")).says_both(german));
        assert!(Dubs::of("en, de", Some("ja")).says_both(german));
        assert!(Dubs::of("any", Some("ja")).says_both(german));
        // German and English are there, and the title was made in English: nobody waits for German.
        assert!(!Dubs::of("en", Some("en")).says_both(german));
        // What the title was made in is not known yet: German is still none that this library takes.
        assert!(!Dubs::of("en", None).says_both(german));
        assert!(Dubs::of("pl", Some("ja")).says_both("Made.Up.Show.S01E07.PL.DUAL.1080p.WEB-DL.H.264-GRP"));
    }

    #[test]
    fn what_is_not_named_beside_a_second_sound_is_the_original() {
        let of = |name: &str| spoken(name, Some("Made Up Show"));
        let german = of("Made.Up.Show.S01E07.German.DL.1080p.BluRay.x264-GRP");
        assert!(german.may_have("de", Some("ja")) && german.may_have("ja", Some("ja")));
        assert!(!german.may_have("en", Some("ja")));
        let dual = of("Made.Up.Show.S01E07.DUAL.1080p.WEB.H264-GRP");
        assert!(dual.may_have("en", Some("ja")) && dual.may_have("ja", Some("ja")));
        let french = of("Made.Up.Show.S01E07.FRENCH.1080p.WEB.H264-GRP");
        assert!(!french.may_have("ja", Some("ja")));
        assert!(of("Made.Up.Show.S01E07.1080p.WEB.H264-GRP").may_have("en", Some("ja")));
    }

    #[test]
    fn short_forms_count_only_beside_a_word_for_the_sound() {
        let of = |name: &str| codes(name, "Made Up Show");
        assert_eq!(of("Made.Up.Show.S01E07.PL.DUAL.1080p.WEB-GRP"), ["pl"]);
        assert_eq!(of("[Group] Made Up Show - 07 [1080p][Dual Audio][JP.EN]"), ["ja", "en"]);
        assert!(of("Made.Up.Show.S01E07.1080p.ES.WEB-GRP").is_empty());
        assert!(of("Made.Up.Show.S01E07.1080p.DUAL.iT.WEB-DL-GRP").is_empty());
        assert_eq!(of("Made.Up.Show.S01E07.1080p.WEB.ITA.ENG.SUB.ITA.ENG-GRP"), ["it", "en"]);
        assert_eq!(of("Made.Up.Show.S01E07.1080p.WEB.JPN.SUB.ITA.ENG-GRP"), ["ja"]);
        assert_eq!(of("Made.Up.Show.S01E07.1080p.WEB.JPN.ENG.SUBS-GRP"), ["ja"]);
    }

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
