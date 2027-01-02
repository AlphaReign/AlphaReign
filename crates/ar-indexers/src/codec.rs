//! The codec of a picture, and how large a release is beside the file that is there (docs/nightly-search.md). Everything else
//! of 720 lines or more goes before AV1, which most Apple TVs cannot play, so that the server has to convert it each time. And a release
//! that is much smaller than the file there is most likely a worse picture, whatever quality its name says.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    H264,
    H265,
    Av1,
    /// An older one, such as MPEG-2 or Xvid.
    Older,
}

impl Codec {
    /// What a release says by its name.
    pub fn said(name: &str) -> Option<Codec> {
        let says = |words: &str| preferences::matches(words, name);
        if says("AV1 | SVT AV1 | SVTAV1") {
            Some(Codec::Av1)
        } else if says("H.265 | H265 | x265 | HEVC") {
            Some(Codec::H265)
        } else if says("H.264 | H264 | x264 | AVC") {
            Some(Codec::H264)
        } else if says("Xvid | DivX | MPEG2 | MPEG 2") {
            Some(Codec::Older)
        } else {
            None
        }
    }

    /// By ffmpeg's name.
    pub fn of_file(name: &str) -> Option<Codec> {
        match name {
            "av1" => Some(Codec::Av1),
            "hevc" => Some(Codec::H265),
            "h264" => Some(Codec::H264),
            "mpeg2video" | "mpeg4" | "vc1" | "msmpeg4v3" => Some(Codec::Older),
            _ => None,
        }
    }

    /// The room the same picture takes, where H.264 takes 100.
    fn room(codec: Option<Codec>) -> i64 {
        match codec {
            Some(Codec::H264) => 100,
            // One that does not say it gets the benefit of the doubt.
            Some(Codec::H265) | None => 60,
            Some(Codec::Av1) => 50,
            Some(Codec::Older) => 200,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Codec::H264 => "H.264",
            Codec::H265 => "H.265",
            Codec::Av1 => "AV1",
            Codec::Older => "an older codec",
        }
    }
}

/// A picture with fewer lines than this is no reason to leave AV1.
const LOW: u32 = 720;

/// A release is much smaller than the file there when it has less than so many hundredths of the room that the same picture
/// would take in its codec.
const MUCH_SMALLER: i64 = 50;

/// The file that is there.
#[derive(Debug, Clone)]
pub(super) struct Present {
    /// Of this one item, also where the file holds several.
    pub bytes: i64,
    lines: u32,
    codec: Option<Codec>,
}

impl Present {
    pub fn is_av1(&self) -> bool {
        self.codec == Some(Codec::Av1)
    }
}

/// Whether a release of `bytes` is much smaller than the file there.
fn is_much_smaller(name: &str, quality: Option<&str>, bytes: i64, there: &Present) -> bool {
    let lines = quality.map_or(there.lines, lines_of);
    // A smaller picture needs less room. A larger one may not take less for that.
    let (own, its) = (i128::from(lines.min(there.lines)).pow(2), i128::from(there.lines).pow(2));
    let fits = i128::from(there.bytes) * i128::from(Codec::room(Codec::said(name))) * own;
    let has = i128::from(bytes) * i128::from(Codec::room(there.codec)) * its;
    bytes > 0 && has * 100 < fits * i128::from(MUCH_SMALLER)
}

/// What puts a release behind others that fit as well.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Behind {
    pub av1: bool,
    /// Fewer than 720 lines.
    pub low: bool,
    pub small: bool,
}

impl Behind {
    /// How many places it stands behind, whatever its quality is: what has 720 lines or more, then the same in AV1, then what
    /// has fewer lines, and AV1 with fewer lines last.
    pub fn places(self) -> i64 {
        i64::from(self.av1) + 2 * i64::from(self.low)
    }
}

/// What the releases for an item are held against.
#[derive(Debug, Clone, Default)]
pub(super) struct Beside {
    pub there: Option<Present>,
    /// The title or its library asks for AV1 by name: then it is as good as any.
    pub av1_is_asked_for: bool,
    /// The quality profile, the best first.
    qualities: Vec<String>,
}

impl Beside {
    /// Whether a quality has fewer than 720 lines, or does not say how many. Not one that a person put before a
    /// quality of 720 lines or more in the profile: that order is theirs.
    pub fn is_low(&self, quality: Option<&str>) -> bool {
        let Some(quality) = quality else { return true };
        let place = self.qualities.iter().position(|known| known == quality).unwrap_or(self.qualities.len());
        lines_of(quality) < LOW && !self.qualities.iter().skip(place).any(|after| lines_of(after) >= LOW)
    }

    /// Whether a release may come for a better quality alone: AV1 not in the place of another codec, unless it is asked for
    /// by name, or the file there has fewer than 720 lines and the release more.
    pub fn may_better_quality(&self, name: &str, quality: Option<&str>) -> bool {
        Codec::said(name) != Some(Codec::Av1)
            || self.av1_is_asked_for
            || self.there.as_ref().is_some_and(|there| {
                there.is_av1() || (there.lines < LOW && quality.is_some_and(|quality| lines_of(quality) >= LOW))
            })
    }

    /// `bytes`: what it has for this one item. None for a release of some episodes, of which that is not known.
    pub fn behind(&self, name: &str, quality: Option<&str>, bytes: Option<i64>) -> Behind {
        Behind {
            av1: !self.av1_is_asked_for && Codec::said(name) == Some(Codec::Av1),
            low: self.is_low(quality),
            small: match (&self.there, bytes) {
                (Some(there), Some(bytes)) => is_much_smaller(name, quality, bytes, there),
                _ => false,
            },
        }
    }

    /// Why a release that may be taken stands behind others, for the page.
    pub fn sentence(&self, behind: Behind, bytes: Option<i64>) -> Option<String> {
        let size = |bytes: i64| match bytes / 1_048_576 {
            mb if mb < 1024 => format!("{mb} MB"),
            mb => format!("{:.1} GB", mb as f64 / 1024.0),
        };
        let small = self.there.as_ref().zip(bytes).filter(|_| behind.small).map(|(there, bytes)| {
            format!("it has {} and the file here {}, so its picture is likely worse", size(bytes), size(there.bytes))
        });
        let others = if behind.low { AFTER_ALL } else { AFTER_LARGE };
        match (behind.av1, small) {
            (true, None) => Some(format!("{others}: it is AV1, which most Apple TVs cannot play.")),
            (true, Some(small)) => Some(format!("{others}: it is AV1, which most Apple TVs cannot play, and {small}.")),
            (false, Some(small)) => Some(format!("{AFTER_ITS_QUALITY}: {small}.")),
            (false, None) => None,
        }
    }
}

const AFTER_LARGE: &str = "Comes after every other release of 720 lines or more";
const AFTER_ALL: &str = "Comes after every other release";
const AFTER_ITS_QUALITY: &str = "Comes after the others of its quality";

/// Why a release that will likely fail stands behind the others of its quality, for the page.
pub(super) fn likely_to_fail(why: &str) -> String {
    format!("{AFTER_ITS_QUALITY}: {why}.")
}

/// The sentence of a release that stands behind others and was taken all the same.
pub(super) fn taken_although(behind: &str) -> String {
    let taken = [
        (AFTER_LARGE, "No other of 720 lines or more fits as well"),
        (AFTER_ITS_QUALITY, "There was no other of its quality"),
        (AFTER_ALL, "No other fits as well"),
    ];
    let said = taken.iter().find_map(|(after, none)| Some(format!("{none}{}", behind.strip_prefix(after)?)));
    said.unwrap_or_else(|| behind.to_string())
}

/// How much a release is preferred. For one in AV1 only the entries count that ask for the dub: a release group or another
/// word of the list does not bring AV1 before H.265 or H.264, but the only release with the dub comes first.
pub(super) fn liking(
    entries: &[String],
    season_group: Option<&str>,
    name: &str,
    group: Option<&str>,
    av1_is_asked_for: bool,
    dubs: &Dubs,
) -> i64 {
    if av1_is_asked_for || Codec::said(name) != Some(Codec::Av1) {
        return preferences::score(entries, season_group, name, group, dubs).0;
    }
    let only_dub: Vec<String> =
        entries.iter().map(|e| if ar_catalog::asks_for_dub(e) { e.clone() } else { String::new() }).collect();
    preferences::score(&only_dub, None, name, None, dubs).0
}

/// Whether one of the entries names AV1.
pub(super) fn asks_for_av1<'a>(mut entries: impl Iterator<Item = &'a String>) -> bool {
    entries.any(|entry| preferences::matches("AV1", entry))
}

impl Indexers {
    /// The file of a movie or an episode, to hold releases against.
    pub(super) fn present(&self, item_id: i64) -> IndexerResult<Option<Present>> {
        type Row = (i64, Option<String>, Option<String>, Option<String>);
        let row: Option<Row> = self
            .db
            .read()?
            .query_row(
                "SELECT f.size_bytes / max(1, (SELECT count(*) FROM media_file o WHERE o.library_id = f.library_id
                                                  AND o.path = f.path AND o.deleted_at IS NULL)),
                        f.quality, f.release_name,
                        (SELECT x.facts FROM media_facts x WHERE x.media_file_id = f.id AND x.size_bytes = f.size_bytes)
                   FROM media_file f JOIN item i ON i.id = f.item_id
                  WHERE f.item_id = ?1 AND f.deleted_at IS NULL AND i.kind IN ('movie', 'episode')
                  ORDER BY f.id DESC LIMIT 1",
                [item_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((bytes, Some(quality), name, facts)) = row else { return Ok(None) };
        let of_tracks =
            facts.and_then(|facts| serde_json::from_str::<serde_json::Value>(&facts).ok()).and_then(|facts| {
                let streams = facts["streams"].as_array()?.iter();
                streams.filter(|s| s["kind"] == "video").find_map(|s| Codec::of_file(s["codec"].as_str()?))
            });
        Ok(Some(Present {
            bytes,
            lines: lines_of(&quality),
            codec: of_tracks.or_else(|| name.as_deref().and_then(Codec::said)),
        }))
    }

    /// What the releases for an item are held against.
    pub(super) fn beside(&self, item_id: i64) -> IndexerResult<Beside> {
        let sql = "SELECT title_id FROM item WHERE id = ?1";
        let title_id: Option<i64> = self.db.read()?.query_row(sql, [item_id], |r| r.get(0)).optional()?;
        let Some(title_id) = title_id else { return Ok(Beside::default()) };
        let (preferred, required) = self.words_of(title_id)?;
        Ok(Beside {
            there: self.present(item_id)?,
            av1_is_asked_for: asks_for_av1(preferred.iter().chain(&required)),
            qualities: self.catalog.effective_quality_profile(title_id).map(|p| p.qualities).unwrap_or_default(),
        })
    }

    /// Whether a title or its library asks for AV1 by name.
    pub fn wants_av1(&self, title_id: i64) -> IndexerResult<bool> {
        let (preferred, required) = self.words_of(title_id)?;
        Ok(asks_for_av1(preferred.iter().chain(&required)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: i64 = 1 << 30;
    const MB: i64 = 1 << 20;

    #[test]
    fn a_release_says_its_codec() {
        for (name, codec) in [
            ("Made.Up.Show.S01E02.1080p.WEB-DL.DUAL.H.265-ONE", Some(Codec::H265)),
            ("[Group] Made Up Show - 02 [1080p][HEVC 10bit][Dual-Audio]", Some(Codec::H265)),
            ("Made.Up.Show.S01E02.1080p.BluRay.x264-ONE", Some(Codec::H264)),
            ("[Group] Made Up Show - 02 [WEB 1080p AV1 Dual Audio]", Some(Codec::Av1)),
            ("Made.Up.Show.S01.1080p.BluRay.SVT-AV1.Opus-ONE", Some(Codec::Av1)),
            ("Made.Up.Show.S01E02.DVDRip.XviD-ONE", Some(Codec::Older)),
            ("Made.Up.Show.S01E02.1080p.WEB-ONE", None),
        ] {
            assert_eq!(Codec::said(name), codec, "{name}");
        }
    }

    #[test]
    fn how_much_smaller_is_much_depends_on_the_codec_and_the_picture() {
        let there = |bytes, codec| Present { bytes, lines: 1080, codec: Some(codec) };
        let of_h264 = there(1600 * MB, Codec::H264);
        let small = |codec: &str, quality: &str, mb: i64, there: &Present| {
            is_much_smaller(&format!("Made.Up.Show.S01E02.{codec}-ONE"), Some(quality), mb * MB, there)
        };
        // Beside 1.6 GB of H.264: less than 800 MB of the same, 480 MB of H.265, 400 MB of AV1.
        for (codec, least) in [("x264", 800), ("x265", 480), ("AV1", 400), ("WEB", 480)] {
            assert!(!small(codec, "WEB-1080p", least, &of_h264), "{codec}");
            assert!(small(codec, "WEB-1080p", least - 1, &of_h264), "{codec}");
        }
        // 720 lines are four ninths of the picture; 2160 are no reason to take less.
        assert!(!small("x264", "WEB-720p", 356, &of_h264) && small("x264", "WEB-720p", 355, &of_h264));
        assert!(small("x264", "WEB-2160p", 799, &of_h264) && !small("x264", "WEB-2160p", 800, &of_h264));
        // H.264 in place of H.265 needs more.
        assert!(small("x264", "WEB-1080p", 830, &there(GB, Codec::H265)));
        assert!(!small("x265", "WEB-1080p", 300, &there(250 * MB, Codec::Av1)));
        // A size nobody knows says nothing.
        assert!(!small("x264", "WEB-1080p", 0, &of_h264));
    }

    fn beside(qualities: &[&str], there: Option<(&str, Codec)>) -> Beside {
        Beside {
            there: there.map(|(quality, codec)| Present { bytes: GB, lines: lines_of(quality), codec: Some(codec) }),
            av1_is_asked_for: false,
            qualities: qualities.iter().map(|q| q.to_string()).collect(),
        }
    }

    #[test]
    fn av1_stands_behind_720_lines_and_before_fewer() {
        let any = beside(&["WEB-1080p", "WEB-720p", "WEB-2160p", "WEB-480p", "DVD"], None);
        let places = |beside: &Beside, codec: &str, quality: &str| beside.behind(codec, Some(quality), None).places();
        let in_order = [
            places(&any, "x264", "WEB-720p"),
            places(&any, "AV1", "WEB-1080p"),
            places(&any, "x264", "DVD"),
            places(&any, "AV1", "WEB-480p"),
        ];
        assert_eq!(in_order, [0, 1, 2, 3]);
        assert_eq!(places(&any, "AV1", "WEB-2160p"), places(&any, "AV1", "WEB-720p"));
        // Who puts a low quality before a high one wants it so.
        let odd = beside(&["DVD", "WEB-1080p", "WEB-480p"], None);
        assert_eq!([places(&odd, "x264", "DVD"), places(&odd, "x264", "WEB-480p")], [0, 2]);
        // What the page says, and what the history says when it was taken.
        for (quality, after, taken) in [
            (
                "WEB-1080p",
                "Comes after every other release of 720 lines or more: ",
                "No other of 720 lines or more fits as well: ",
            ),
            ("DVD", "Comes after every other release: ", "No other fits as well: "),
        ] {
            let said = any.sentence(any.behind("AV1", Some(quality), None), None).unwrap();
            assert!(said.starts_with(after) && taken_although(&said).starts_with(taken), "{said}");
        }
    }

    #[test]
    fn for_a_better_quality_av1_only_takes_the_place_of_av1_or_of_a_low_picture() {
        let may = |there, name: &str, quality: &str| beside(&[], Some(there)).may_better_quality(name, Some(quality));
        assert!(!may(("WEB-1080p", Codec::H264), "AV1", "WEB-2160p"));
        assert!(!may(("WEB-720p", Codec::H265), "AV1", "WEB-1080p"));
        assert!(may(("WEB-1080p", Codec::H264), "x265", "WEB-2160p"));
        assert!(may(("WEB-1080p", Codec::Av1), "AV1", "WEB-2160p"));
        assert!(may(("DVD", Codec::Older), "AV1", "WEB-720p") && !may(("SDTV", Codec::H264), "AV1", "WEB-480p"));
        let asked = Beside { av1_is_asked_for: true, ..beside(&[], Some(("WEB-1080p", Codec::H264))) };
        assert!(asked.may_better_quality("AV1", Some("WEB-2160p")));
    }

    #[test]
    fn only_the_dub_brings_av1_forward() {
        let list: Vec<String> = ["ONE", "Dual Audio"].map(String::from).into();
        let of = |name: &str, asked| liking(&list, Some("ONE"), name, Some("ONE"), asked, &Dubs::default());
        let (av1, other) = ("Show.S01E01.Dual-Audio.AV1-ONE", "Show.S01E01.Dual-Audio.x265-TWO");
        assert_eq!(of(av1, false), liking(&list, None, other, Some("TWO"), false, &Dubs::default()));
        assert!(of(av1, true) > of(av1, false));
        assert!(of(av1, false) > liking(&list, None, "Show.S01E01.x265-TWO", Some("TWO"), false, &Dubs::default()));
        assert!(asks_for_av1(["x265 | AV1".to_string()].iter()) && !asks_for_av1(list.iter()));
    }
}
