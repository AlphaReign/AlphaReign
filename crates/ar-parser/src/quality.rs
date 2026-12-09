//! Reads the quality of a release from its name.
//!
//! This is a port of Radarr's `QualityParser` (GPL-3.0): the same patterns in the
//! same order, so a name reads the same in AlphaReign as it does there. AlphaReign has fewer
//! quality names than Radarr, so some of Radarr's map to one of AlphaReign's:
//! WEBDL and WEBRip are `WEB`, DVD-R is `DVD`, Bluray-576p is `Bluray-480p`, and
//! screeners, telesyncs, telecines, workprints and regional releases are `CAM`.

use std::sync::LazyLock;

use fancy_regex::Regex;

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("pattern is valid")
}

// Radarr: SourceRegex. The last match in the name decides the source.
static SOURCE: LazyLock<Regex> = LazyLock::new(|| {
    re(concat!(
        r"(?i)\b(?:",
        r"(?P<bluray>M?Blu[-_. ]?Ray|HD[-_. ]?DVD|BD(?!$)|UHD2?BD|BDISO|BDMux|BD25|BD50|BR[-_. ]?DISK)|",
        r"(?P<webdl>WEB[-_. ]?DL(?:mux)?|AmazonHD|AmazonSD|iTunesHD|MaxdomeHD|NetflixU?HD|WebHD|HBOMaxHD|DisneyHD|",
        r"[. ]WEB[. ](?:[xh][ .]?26[45]|AVC|HEVC|DDP?5[. ]1)|[. ](?-i:WEB)$|(?:\d{3,4}0p)[-. ](?:Hybrid[-_. ]?)?WEB[-. ]|",
        r"[-. ]WEB[-. ]\d{3,4}0p|\b\s/\sWEB\s/\s\b|(?:AMZN|NF|DP)[. -]WEB[. -](?!Rip))|",
        r"(?P<webrip>WebRip|Web-Rip|WEBMux)|",
        r"(?P<hdtv>HDTV)|",
        r"(?P<bdrip>BDRip|BDLight|HD[-_. ]?DVDRip|UHDBDRip)|",
        r"(?P<brrip>BRRip)|",
        r"(?P<dvdr>\d?x?M?DVD-?[R59])|",
        r"(?P<dvd>DVD(?!-R)|DVDRip|xvidvd)|",
        r"(?P<dsr>WS[-_. ]DSR|DSR)|",
        r"(?P<regional>R[0-9]{1}|REGIONAL)|",
        r"(?P<scr>SCR|SCREENER|DVDSCR|DVDSCREENER)|",
        r"(?P<ts>TS[-_. ]|TELESYNCH?|HD-TS|HDTS|PDVD|TSRip|HDTSRip)|",
        r"(?P<tc>TC|TELECINE|HD-TC|HDTC)|",
        r"(?P<cam>CAMRIP|(?:NEW)?CAM|HD-?CAM(?:Rip)?|HQCAM)|",
        r"(?P<wp>WORKPRINT|WP)|",
        r"(?P<pdtv>PDTV)|",
        r"(?P<sdtv>SDTV)|",
        r"(?P<tvrip>TVRip)",
        r")(?:\b|$|[ .])"
    ))
});
static RAW_HD: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\b(?:RawHD|Raw[-_. ]HD)\b"));
static MPEG2: LazyLock<Regex> = LazyLock::new(|| re(r"\bMPEG[-_. ]?2\b"));
// Radarr: BRDISKRegex. A full Blu-ray disc, as opposed to a file encoded from one.
static BR_DISK: LazyLock<Regex> = LazyLock::new(|| {
    re(concat!(
        r"(?i)^(?!.*\b((?<!HD[._ -]|HD)DVD|BDRip|720p|MKV|XviD|WMV|d3g|(BD)?REMUX|^(?=.*1080p)(?=.*HEVC)|[xh][-_. ]?26[45]|",
        r"German.*[DM]L|((?<=\d{4}).*German.*([DM]L)?)(?=.*\b(AVC|HEVC|VC[-_. ]?1|MVC|MPEG[-_. ]?2)\b))\b)",
        r"(((?=.*\b(Blu[-_. ]?ray|BD|HD[-_. ]?DVD)\b)(?=.*\b(AVC|HEVC|VC[-_. ]?1|MVC|MPEG[-_. ]?2|BDMV|ISO)\b))|",
        r"^((?=.*\b(((?=.*\b((.*_)?COMPLETE.*|Dis[ck])\b)(?=.*(Blu[-_. ]?ray|HD[-_. ]?DVD)))|3D[-_. ]?BD|BR[-_. ]?DISK|",
        r"Full[-_. ]?Blu[-_. ]?ray|^((?=.*((BD|UHD)[-_. ]?(25|50|66|100|ISO)))))))).*"
    ))
});
static RESOLUTION: LazyLock<Regex> = LazyLock::new(|| {
    re(concat!(
        r"(?i)\b(?:(?P<R360p>360p)|(?P<R480p>480p|480i|640x480|848x480)|(?P<R540p>540p)|(?P<R576p>576p)|",
        r"(?P<R720p>720p|1280x720|960p)|(?P<R1080p>1080p|1920x1080|1440p|FHD|1080i|4kto1080p)|",
        r"(?P<R2160p>2160p|3840x2160|4k[-_. ](?:UHD|HEVC|BD|H\.?265)|(?:UHD|HEVC|BD|H\.?265)[-_. ]4k))\b"
    ))
});
// A name with no resolution in it: "UHD" or "[4K]" still means 2160p.
static ALTERNATIVE_RESOLUTION: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\bUHD\b|\[4K\]"));
static CODEC: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)\b(?:(?P<x264>x264)|(?P<h264>h264)|(?P<xvidhd>XvidHD)|(?P<xvid>X-?vid)|(?P<divx>divx))\b")
});
static OTHER_SOURCE: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)(?P<hdtv>HD[-_. ]TV)|(?P<sdtv>SD[-_. ]TV)"));
static ANIME_BLURAY: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)bd(?:720|1080|2160)|(?<=[-_. (\[])bd(?=[-_. )\]])"));
static ANIME_WEB: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\[WEB\]|[\[\(]WEB[ .]"));
static HIGH_DEF_PDTV: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)hr[-_. ]ws"));
static REMUX: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)(?:[_. \[]|\d{4}p-|\bHybrid-)(?:(?:BD|UHD)[-_. ]?)?Remux\b|(?:(?:BD|UHD)[-_. ]?)?Remux[_. ]\d{4}p")
});
static GERMAN_REMUX: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)((?<=\d{4}).*German.*([DM]L)?)(?=.*\b(AVC|HEVC|VC[_. -]?1|MVC|MPEG[_. -]?2))(?=.*Blu-?ray)")
});

#[derive(Clone, Copy, PartialEq, Eq)]
enum Res {
    Unknown,
    R360,
    R480,
    R540,
    R576,
    R720,
    R1080,
    R2160,
}

fn is_match(regex: &Regex, text: &str) -> bool {
    regex.is_match(text).unwrap_or(false)
}

fn resolution(name: &str) -> Res {
    let found = RESOLUTION.captures(name).ok().flatten();
    if let Some(c) = &found {
        for (group, res) in [
            ("R360p", Res::R360),
            ("R480p", Res::R480),
            ("R540p", Res::R540),
            ("R576p", Res::R576),
            ("R720p", Res::R720),
            ("R1080p", Res::R1080),
            ("R2160p", Res::R2160),
        ] {
            if c.name(group).is_some() {
                return res;
            }
        }
    }
    if is_match(&ALTERNATIVE_RESOLUTION, name) { Res::R2160 } else { Res::Unknown }
}

/// The quality a file extension implies when the name says nothing else.
fn quality_for_extension(name: &str) -> &'static str {
    let extension = name.rsplit_once('.').map(|(_, e)| e.trim().to_lowercase()).unwrap_or_default();
    match extension.as_str() {
        "mkv" | "mk3d" => "WEB-720p",
        "m2ts" => "Bluray-720p",
        "img" | "iso" | "vob" => "DVD",
        "m4v" | "3gp" | "nsv" | "ty" | "strm" | "rm" | "rmvb" | "m3u" | "ifo" | "mov" | "qt" | "divx" | "xvid"
        | "bivx" | "nrg" | "pva" | "wmv" | "asf" | "asx" | "ogm" | "ogv" | "m2v" | "avi" | "bin" | "dat" | "mpg"
        | "mpeg" | "mp4" | "avc" | "vp3" | "svq3" | "nuv" | "viv" | "dv" | "fli" | "flv" | "wpl" | "ts" | "wtv" => {
            "SDTV"
        }
        _ => "Unknown",
    }
}

/// One of the names in [`crate::QUALITIES`].
pub fn parse(name: &str) -> &'static str {
    let name = name.trim();
    if name.is_empty() {
        return "Unknown";
    }
    let quality = parse_name(name);
    if quality == "Unknown" { quality_for_extension(name) } else { quality }
}

fn parse_name(name: &str) -> &'static str {
    let normalized = name.replace('_', " ");
    let normalized = normalized.trim();
    let lower = normalized.to_lowercase();
    let has = |needle: &str| lower.contains(needle);

    let source = SOURCE.captures_iter(normalized).filter_map(Result::ok).last();
    let source_is = |group: &str| source.as_ref().is_some_and(|c| c.name(group).is_some());
    let res = resolution(normalized);
    let codec = CODEC.captures(normalized).ok().flatten();
    let codec_is = |group: &str| codec.as_ref().is_some_and(|c| c.name(group).is_some());
    let remux = is_match(&REMUX, normalized) || is_match(&GERMAN_REMUX, normalized);
    let br_disk = is_match(&BR_DISK, normalized);

    if is_match(&RAW_HD, normalized) && !br_disk {
        return "Raw-HD";
    }

    if source.is_some() {
        if source_is("bluray") {
            if br_disk {
                return "BR-DISK";
            }
            if codec_is("xvid") || codec_is("divx") {
                return "Bluray-480p";
            }
            return match res {
                Res::R2160 if remux => "Remux-2160p",
                Res::R2160 => "Bluray-2160p",
                Res::R1080 if remux => "Remux-1080p",
                Res::R1080 => "Bluray-1080p",
                Res::R720 => "Bluray-720p",
                Res::R576 | Res::R360 | Res::R480 | Res::R540 => "Bluray-480p",
                // A remux with no resolution is 1080p; a plain Blu-ray rip with none is 720p.
                Res::Unknown if remux => "Remux-1080p",
                Res::Unknown => "Bluray-720p",
            };
        }
        if source_is("webdl") {
            return match res {
                Res::R2160 => "WEB-2160p",
                Res::R1080 => "WEB-1080p",
                Res::R720 => "WEB-720p",
                _ if name.contains("[WEBDL]") => "WEB-720p",
                _ => "WEB-480p",
            };
        }
        if source_is("webrip") {
            return match res {
                Res::R2160 => "WEB-2160p",
                Res::R1080 => "WEB-1080p",
                Res::R720 => "WEB-720p",
                _ => "WEB-480p",
            };
        }
        if ["scr", "cam", "ts", "tc", "wp", "regional"].iter().any(|group| source_is(group)) {
            return "CAM";
        }
        if source_is("hdtv") {
            if is_match(&MPEG2, normalized) {
                return "Raw-HD";
            }
            return match res {
                Res::R2160 => "HDTV-2160p",
                Res::R1080 => "HDTV-1080p",
                Res::R720 => "HDTV-720p",
                _ if name.contains("[HDTV]") => "HDTV-720p",
                _ => "SDTV",
            };
        }
        if source_is("bdrip") || source_is("brrip") {
            return match res {
                Res::R720 => "Bluray-720p",
                Res::R1080 => "Bluray-1080p",
                Res::R2160 => "Bluray-2160p",
                _ => "Bluray-480p",
            };
        }
        if source_is("dvdr") || source_is("dvd") {
            return "DVD";
        }
        if source_is("pdtv") || source_is("sdtv") || source_is("dsr") || source_is("tvrip") {
            if res == Res::R1080 || has("1080p") {
                return "HDTV-1080p";
            }
            if res == Res::R720 || has("720p") || is_match(&HIGH_DEF_PDTV, normalized) {
                return "HDTV-720p";
            }
            return "SDTV";
        }
    }

    if source.is_none() && remux {
        match res {
            Res::R480 => return "Bluray-480p",
            Res::R720 => return "Bluray-720p",
            Res::R2160 => return "Remux-2160p",
            Res::R1080 => return "Remux-1080p",
            _ => {}
        }
    }

    let low = matches!(res, Res::R360 | Res::R480 | Res::R540 | Res::R576) || has("480p");
    if is_match(&ANIME_BLURAY, normalized) {
        if low {
            return "DVD";
        }
        if res == Res::R1080 || has("1080p") {
            return if remux { "Remux-1080p" } else { "Bluray-1080p" };
        }
        if res == Res::R2160 || has("2160p") {
            return if remux { "Remux-2160p" } else { "Bluray-2160p" };
        }
        return if remux && res != Res::R720 { "Remux-1080p" } else { "Bluray-720p" };
    }
    if is_match(&ANIME_WEB, normalized) {
        if low {
            return "WEB-480p";
        }
        if res == Res::R1080 || has("1080p") {
            return "WEB-1080p";
        }
        if res == Res::R2160 || has("2160p") {
            return "WEB-2160p";
        }
        return "WEB-720p";
    }

    if res != Res::Unknown {
        // No source in the name: a remux is a Blu-ray, otherwise the file extension hints at one.
        let source = if remux {
            "remux"
        } else {
            match quality_for_extension(name) {
                "WEB-720p" => "web",
                "Bluray-720p" => "bluray",
                "DVD" => "dvd",
                "SDTV" => "tv",
                _ => "unknown",
            }
        };
        let lines = match res {
            Res::R2160 => 2160,
            Res::R1080 => 1080,
            Res::R720 => 720,
            _ => 480,
        };
        return match (source, lines) {
            ("remux", 2160) => "Remux-2160p",
            ("remux", 1080) => "Remux-1080p",
            ("remux", 720) | ("bluray", 720) => "Bluray-720p",
            ("remux", _) | ("bluray", 480) => "Bluray-480p",
            ("bluray", 2160) => "Bluray-2160p",
            ("bluray", _) => "Bluray-1080p",
            ("web", 2160) => "WEB-2160p",
            ("web", 1080) => "WEB-1080p",
            ("web", 720) => "WEB-720p",
            ("web", _) => "WEB-480p",
            ("dvd", _) => "DVD",
            (_, 2160) => "HDTV-2160p",
            (_, 1080) => "HDTV-1080p",
            (_, 720) => "HDTV-720p",
            _ => "SDTV",
        };
    }

    if codec_is("x264") {
        return "SDTV";
    }
    if has("848x480") {
        return if normalized.contains("dvd") {
            "DVD"
        } else if has("bluray") {
            "Bluray-480p"
        } else {
            "SDTV"
        };
    }
    if has("1280x720") {
        return if has("bluray") { "Bluray-720p" } else { "HDTV-720p" };
    }
    if has("1920x1080") {
        return if has("bluray") { "Bluray-1080p" } else { "HDTV-1080p" };
    }
    for (needle, quality) in
        [("bluray720p", "Bluray-720p"), ("bluray1080p", "Bluray-1080p"), ("bluray2160p", "Bluray-2160p")]
    {
        if has(needle) {
            return quality;
        }
    }
    match OTHER_SOURCE.captures(normalized).ok().flatten() {
        Some(c) if c.name("hdtv").is_some() => "HDTV-720p",
        Some(c) if c.name("sdtv").is_some() => "SDTV",
        _ => "Unknown",
    }
}
