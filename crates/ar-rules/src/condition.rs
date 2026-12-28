//! What a rule looks at: one plain question about a file, with one choice as its value.

use ar_stream::facts::{MediaFacts, Stream};

/// A file as the rules see it.
pub struct File<'a> {
    pub facts: &'a MediaFacts,
    pub bytes: i64,
    /// How long the film or episode should be, when that is known.
    pub minutes: Option<i64>,
}

/// The conditions, with the choices each has. An empty list: it has none. `number`: a number between these.
pub enum Choices {
    One,
    Of(&'static [&'static str]),
    Number(u32, u32),
}

pub const CONDITIONS: [(&str, Choices); 9] = [
    ("dolby_vision_5", Choices::One),
    ("hdr", Choices::Of(&["any", "hdr10", "hlg", "dolby_vision"])),
    ("codec", Choices::Of(&["av1", "vp9", "h264_10", "mpeg4", "mpeg2", "vc1"])),
    ("larger_than", Choices::Of(&["720", "1080"])),
    ("smaller_than", Choices::Of(&["720", "1080", "2160"])),
    ("sound", Choices::Of(&["none", "to_convert"])),
    ("container", Choices::Of(&["avi", "ts", "wmv"])),
    ("bigger_than", Choices::Number(1, 500)),
    ("too_short", Choices::Number(10, 95)),
];

/// Whether the condition is there and has this choice.
pub fn is_valid(condition: &str, value: &str) -> bool {
    CONDITIONS.iter().find(|(name, _)| *name == condition).is_some_and(|(_, choices)| match choices {
        Choices::One => value.is_empty(),
        Choices::Of(list) => list.contains(&value),
        Choices::Number(least, most) => value.parse::<u32>().is_ok_and(|n| (*least..=*most).contains(&n)),
    })
}

/// A version in another form helps against it. It does not when picture or minutes are missing.
pub fn converting_helps(condition: &str) -> bool {
    !matches!(condition, "too_short" | "smaller_than")
}

/// The size a picture is called by: 2160, 1080, 720 or 480 lines. A wide film counts by its width.
pub fn size_of(video: &Stream) -> u32 {
    let lines = video.height.unwrap_or(0).max(video.width.unwrap_or(0) * 9 / 16);
    match lines {
        1500.. => 2160,
        900.. => 1080,
        640.. => 720,
        _ => 480,
    }
}

/// What a file is, in words, when the condition holds for it.
pub fn holds(condition: &str, value: &str, file: &File<'_>) -> Option<String> {
    let video = file.facts.video();
    let number = value.parse::<u32>().unwrap_or(0);
    match condition {
        "dolby_vision_5" => (video?.hdr_base() == Some("dovi"))
            .then(|| "It is Dolby Vision 5, which has no picture for other devices".into()),
        "hdr" => {
            let video = video?;
            let base = video.hdr_base().filter(|b| *b != "sdr");
            let vision = video.hdr.as_deref() == Some("dovi");
            let name = match base {
                _ if vision => "Dolby Vision",
                Some("hlg") => "HLG",
                Some(_) => "HDR10",
                None => return None,
            };
            let hit = match value {
                "any" => true,
                "dolby_vision" => vision,
                "hlg" => base == Some("hlg"),
                _ => base == Some("hdr10"),
            };
            hit.then(|| format!("Its picture is {name}"))
        }
        "codec" => {
            let video = video?;
            let (hit, name) = match value {
                "av1" => (video.codec == "av1", "AV1"),
                "vp9" => (video.codec == "vp9", "VP9"),
                "h264_10" => (video.codec == "h264" && video.bit_depth.unwrap_or(8) > 8, "H.264 with 10 bits"),
                "mpeg4" => (video.codec == "mpeg4" || video.codec.starts_with("msmpeg4"), "MPEG-4 (DivX, Xvid)"),
                "mpeg2" => (video.codec.starts_with("mpeg2"), "MPEG-2"),
                _ => (video.codec == "vc1" || video.codec.starts_with("wmv"), "VC-1"),
            };
            hit.then(|| format!("Its picture is {name}"))
        }
        "larger_than" | "smaller_than" => {
            let size = size_of(video?);
            let hit = if condition == "larger_than" { size > number } else { size < number };
            hit.then(|| format!("Its picture has {size} lines"))
        }
        "sound" => {
            let mut codecs: Vec<&str> = file.facts.audio().map(|a| a.codec.as_str()).collect();
            if value == "none" {
                return codecs.is_empty().then(|| "It has no sound".into());
            }
            let known = |c: &&str| matches!(*c, "aac" | "ac3" | "eac3" | "mp3");
            if codecs.is_empty() || codecs.iter().any(known) {
                return None;
            }
            codecs.dedup();
            Some(format!("It has only sound that must be converted ({})", codecs.join(", ")))
        }
        "container" => {
            let of = |name: &str| file.facts.container.split(',').any(|c| c == name);
            let (hit, name) = match value {
                "avi" => (of("avi"), "AVI"),
                "ts" => (of("mpegts"), "TS"),
                _ => (of("asf"), "WMV"),
            };
            hit.then(|| format!("It is an {name} file"))
        }
        "bigger_than" => {
            let size = file.bytes as f64 / 1e9;
            (size > f64::from(number)).then(|| format!("It has {size:.1} GB"))
        }
        "too_short" => {
            let (has, should) = (file.facts.duration / 60.0, file.minutes.filter(|m| *m > 0)? as f64);
            // A file that does not say how long it is says nothing here.
            (has > 0.0 && has < should * f64::from(number) / 100.0)
                .then(|| format!("It has {has:.0} of {should:.0} minutes"))
        }
        _ => None,
    }
}

/// Whether a release's name says that the condition holds for it, so that it is not even downloaded.
pub fn name_says(condition: &str, value: &str, name: &str) -> bool {
    let lower = name.to_lowercase();
    let words: Vec<&str> = lower.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let has = |list: &[&str]| words.iter().any(|w| list.contains(w));
    let vision = has(&["dv", "dovi", "dolbyvision"]) || words.windows(2).any(|w| w == ["dolby", "vision"]);
    let hdr = words.iter().any(|w| w.starts_with("hdr"));
    match condition {
        // Discs have an HDR10 picture below it, also where the name does not say so.
        "dolby_vision_5" => vision && !hdr && !has(&["bluray", "remux", "uhd", "bdremux"]),
        "hdr" => match value {
            "any" => vision || hdr || has(&["hlg"]),
            "dolby_vision" => vision,
            "hlg" => has(&["hlg"]),
            _ => hdr,
        },
        "codec" => match value {
            "av1" => has(&["av1"]),
            "vp9" => has(&["vp9"]),
            "h264_10" => has(&["hi10p", "hi10"]),
            "mpeg4" => has(&["xvid", "divx"]),
            "mpeg2" => has(&["mpeg2"]),
            _ => has(&["vc1"]) || words.windows(2).any(|w| w == ["vc", "1"]),
        },
        "larger_than" => {
            value == "720" && has(&["1080p", "1080i"]) || has(&["2160p", "4k"]) && value.parse::<u32>().is_ok()
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn film(codec: &str, size: (u32, u32), hdr: Option<&str>, profile: Option<u32>, compat: Option<u32>) -> MediaFacts {
        let video = Stream {
            kind: "video".into(),
            codec: codec.into(),
            width: Some(size.0),
            height: Some(size.1),
            hdr: hdr.map(String::from),
            dovi_profile: profile,
            dovi_compat: compat,
            ..Default::default()
        };
        let sound = Stream { index: 1, kind: "audio".into(), codec: "dts".into(), ..Default::default() };
        MediaFacts {
            container: "matroska,webm".into(),
            duration: 3000.0,
            streams: vec![video, sound],
            ..Default::default()
        }
    }

    #[test]
    fn each_condition_holds_for_its_own_files_only() {
        let vision_5 = film("hevc", (3840, 1600), Some("dovi"), Some(5), Some(0));
        let vision_8 = film("hevc", (3840, 2160), Some("dovi"), Some(8), Some(1));
        let hdr10 = film("av1", (1920, 800), Some("hdr10"), None, None);
        let plain = film("h264", (1280, 720), None, None, None);
        for (condition, value, wanted) in [
            ("dolby_vision_5", "", [true, false, false, false]),
            ("hdr", "any", [true, true, true, false]),
            ("hdr", "hdr10", [false, true, true, false]),
            ("hdr", "dolby_vision", [true, true, false, false]),
            ("hdr", "hlg", [false; 4]),
            ("codec", "av1", [false, false, true, false]),
            ("larger_than", "1080", [true, true, false, false]),
            ("smaller_than", "1080", [false, false, false, true]),
            ("sound", "to_convert", [true; 4]),
            ("sound", "none", [false; 4]),
            ("container", "avi", [false; 4]),
            ("bigger_than", "4", [true; 4]),
            ("bigger_than", "5", [false; 4]),
            ("too_short", "70", [true; 4]),
            ("too_short", "40", [false; 4]),
        ] {
            assert!(is_valid(condition, value), "{condition} {value}");
            let got = [&vision_5, &vision_8, &hdr10, &plain].map(|facts| {
                holds(condition, value, &File { facts, bytes: 5_000_000_000, minutes: Some(100) }).is_some()
            });
            assert_eq!(got, wanted, "{condition} {value}");
        }
        assert!(holds("too_short", "70", &File { facts: &plain, bytes: 1, minutes: None }).is_none());
        for (condition, value) in [("dolby_vision_5", "1"), ("hdr", ""), ("too_short", "100"), ("name", "x")] {
            assert!(!is_valid(condition, value), "{condition} {value}");
        }
    }

    #[test]
    fn a_name_that_says_it_is_enough_not_to_download_it() {
        for (condition, value, name, wanted) in [
            ("dolby_vision_5", "", "Made.Up.Film.2020.2160p.WEB-DL.DV.H.265-GRP", true),
            ("dolby_vision_5", "", "Made Up Film 2020 2160p WEB-DL Dolby Vision HEVC-GRP", true),
            ("dolby_vision_5", "", "Made.Up.Film.2020.2160p.WEB-DL.DV.HDR10Plus.H.265-GRP", false),
            ("dolby_vision_5", "", "Made.Up.Film.2020.2160p.UHD.BluRay.DV.H.265-GRP", false),
            ("dolby_vision_5", "", "Made.Up.Film.2020.2160p.WEB-DL.H.265-GRP", false),
            ("codec", "av1", "Made.Up.Film.2020.1080p.WEB-DL.AV1-GRP", true),
            ("larger_than", "1080", "Made.Up.Film.2020.2160p.WEB-DL-GRP", true),
            ("larger_than", "1080", "Made.Up.Film.2020.1080p.WEB-DL-GRP", false),
            ("larger_than", "720", "Made.Up.Film.2020.1080p.WEB-DL-GRP", true),
            ("too_short", "70", "Made.Up.Film.2020.1080p.WEB-DL-GRP", false),
        ] {
            assert_eq!(name_says(condition, value, name), wanted, "{condition} {value} {name}");
        }
    }
}
