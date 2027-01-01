//! The codec of a picture, and how large a release is beside the file that is there (docs/nightly-search.md). H.265 and
//! H.264 go before AV1, which most Apple TVs cannot play, so that the server has to convert it each time. And a release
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
    pub small: bool,
}

/// What the releases for an item are held against.
#[derive(Debug, Clone, Default)]
pub(super) struct Beside {
    pub there: Option<Present>,
    /// The title or its library asks for AV1 by name: then it is as good as any.
    pub av1_is_asked_for: bool,
}

impl Beside {
    /// `bytes`: what it has for this one item. None for a release of some episodes, of which that is not known.
    pub fn behind(&self, name: &str, quality: Option<&str>, bytes: Option<i64>) -> Behind {
        Behind {
            av1: !self.av1_is_asked_for && Codec::said(name) == Some(Codec::Av1),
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
        match (behind.av1, small) {
            (true, None) => {
                Some("Comes after every release in H.265 or H.264: it is AV1, which most Apple TVs cannot play.".into())
            }
            (true, Some(small)) => Some(format!(
                "Comes after every release in H.265 or H.264: it is AV1, which most Apple TVs cannot play, and {small}."
            )),
            (false, Some(small)) => Some(format!("Comes after the others of its quality: {small}.")),
            (false, None) => None,
        }
    }
}

/// The sentence of a release that stands behind others and was taken all the same.
pub(super) fn taken_although(behind: &str) -> String {
    behind.replacen("Comes after every release in H.265 or H.264", "There was none in H.265 or H.264", 1).replacen(
        "Comes after the others of its quality",
        "There was no other of its quality",
        1,
    )
}

/// How much a release is preferred. For one in AV1 only the entries count that ask for the dub: a release group or another
/// word of the list does not bring AV1 before H.265 or H.264, but the only release with the dub comes first.
pub(super) fn liking(
    entries: &[String],
    season_group: Option<&str>,
    name: &str,
    group: Option<&str>,
    av1_is_asked_for: bool,
) -> i64 {
    if av1_is_asked_for || Codec::said(name) != Some(Codec::Av1) {
        return preferences::score(entries, season_group, name, group).0;
    }
    let only_dub: Vec<String> =
        entries.iter().map(|e| if ar_catalog::asks_for_dub(e) { e.clone() } else { String::new() }).collect();
    preferences::score(&only_dub, None, name, None).0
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
        Ok(Beside { there: self.present(item_id)?, av1_is_asked_for: asks_for_av1(preferred.iter().chain(&required)) })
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

    #[test]
    fn only_the_dub_brings_av1_forward() {
        let list: Vec<String> = ["ONE", "Dual Audio"].map(String::from).into();
        let of = |name: &str, asked| liking(&list, Some("ONE"), name, Some("ONE"), asked);
        let (av1, other) = ("Show.S01E01.Dual-Audio.AV1-ONE", "Show.S01E01.Dual-Audio.x265-TWO");
        assert_eq!(of(av1, false), liking(&list, None, other, Some("TWO"), false));
        assert!(of(av1, true) > of(av1, false));
        assert!(of(av1, false) > liking(&list, None, "Show.S01E01.x265-TWO", Some("TWO"), false));
        assert!(asks_for_av1(["x265 | AV1".to_string()].iter()) && !asks_for_av1(list.iter()));
    }
}
