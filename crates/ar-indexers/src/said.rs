//! What a release says by its name about its picture and sound, as fields for an app (docs/streaming/admin.md, chapter 4).

use ar_parser::language::Dubs;

use super::*;

/// What one name says. All empty for what is not a video.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Said {
    /// `h264`, `h265`, `av1` or `older`. None when it does not say it.
    pub codec: Option<&'static str>,
    /// The languages of the sound it names, as codes such as `it`. Empty when it names none.
    pub languages: Vec<&'static str>,
    /// `both`: the original sound and the dub that counts here. `only`: it is dubbed, and the original may be gone. None when it
    /// says neither.
    pub dub: Option<&'static str>,
}

impl Said {
    pub fn by(name: &str, dubs: &Dubs) -> Self {
        let title = ar_parser::language::title_in(name);
        let codec = codec::Codec::said(name).map(|codec| match codec {
            codec::Codec::H264 => "h264",
            codec::Codec::H265 => "h265",
            codec::Codec::Av1 => "av1",
            codec::Codec::Older => "older",
        });
        let dub = match (dubs.says_both(name), night::only_dubbed(name)) {
            (true, _) => Some("both"),
            (false, true) => Some("only"),
            (false, false) => None,
        };
        Self { codec, languages: ar_parser::language::spoken(name, title.as_deref()).codes, dub }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_says_its_codec_its_languages_and_its_dub() {
        let said = |name: &str| {
            let s = Said::by(name, &Dubs::of("en", Some("ja")));
            (s.codec, s.languages.join(" "), s.dub)
        };
        let none = String::new();
        assert_eq!(
            said("Lantern.Bay.2031.ITALIAN.ENGLISH.1080p.BluRay.x265-GRP"),
            (Some("h265"), "it en".into(), None)
        );
        assert_eq!(
            said("Lantern.Bay.S01E02.MULTi.FRENCH.ENGLISH.1080p.WEB.H264-GRP"),
            (Some("h264"), "fr en".into(), Some("both"))
        );
        // The dub of another language is named, and is not the one that counts.
        assert_eq!(said("Lantern.Bay.S01E02.German.DL.1080p.BluRay.x264-GRP"), (Some("h264"), "de".into(), None));
        assert_eq!(said("[Group] Lantern Bay - 07 (1080p AV1 Dual Audio)"), (Some("av1"), none.clone(), Some("both")));
        assert_eq!(
            said("Lantern.Bay.S01E02.DUBBED.1080p.WEB-DL.H.265-GRP"),
            (Some("h265"), none.clone(), Some("only"))
        );
        assert_eq!(said("Lantern.Bay.2031.DVDRip.XviD-GRP"), (Some("older"), none.clone(), None));
        assert_eq!(said("Lantern.Bay.2031.1080p.WEB-GRP"), (None, none.clone(), None));
        // A word of the title is no language.
        assert_eq!(said("The.French.Lantern.2031.1080p.WEB.x264-GRP"), (Some("h264"), none, None));
    }
}
