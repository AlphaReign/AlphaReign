//! The level a copied picture is sent with. Some files name a far higher one than their picture needs, such
//! as 6.2 for plain 1080p, and Apple's players take HEVC up to 5.1 and H.264 up to 5.2 only. What is named
//! too high is set lower in the playlist and in the stream's own headers; the picture stays as it is.

use crate::command::{Map, VideoOp};
use crate::facts::Stream;

/// What a level allows: its number, the samples (H.264: blocks of 16 x 16) of one picture and of a second,
/// those it keeps to build others from, and its bits a second.
struct Level(i64, u64, u64, u64, u64);

/// H.264, table A-1, from level 3 on; the bits are those of the High profile.
const H264: [Level; 12] = [
    Level(30, 1_620, 40_500, 8_100, 12_500_000),
    Level(31, 3_600, 108_000, 18_000, 17_500_000),
    Level(32, 5_120, 216_000, 20_480, 25_000_000),
    Level(40, 8_192, 245_760, 32_768, 25_000_000),
    Level(41, 8_192, 245_760, 32_768, 62_500_000),
    Level(42, 8_704, 522_240, 34_816, 62_500_000),
    Level(50, 22_080, 589_824, 110_400, 168_750_000),
    Level(51, 36_864, 983_040, 184_320, 300_000_000),
    Level(52, 36_864, 2_073_600, 184_320, 300_000_000),
    Level(60, 139_264, 4_177_920, 696_320, 300_000_000),
    Level(61, 139_264, 8_355_840, 696_320, 600_000_000),
    Level(62, 139_264, 16_711_680, 696_320, 1_000_000_000),
];

/// HEVC, tables A.8 and A.9, from level 3 on, Main tier. All 16 pictures may be kept when one is at most a
/// quarter of the largest.
const HEVC: [Level; 10] = [
    Level(90, 552_960, 16_588_800, 552_960, 6_000_000),
    Level(93, 983_040, 33_177_600, 983_040, 10_000_000),
    Level(120, 2_228_224, 66_846_720, 2_228_224, 12_000_000),
    Level(123, 2_228_224, 133_693_440, 2_228_224, 20_000_000),
    Level(150, 8_912_896, 267_386_880, 8_912_896, 25_000_000),
    Level(153, 8_912_896, 534_773_760, 8_912_896, 40_000_000),
    Level(156, 8_912_896, 1_069_547_520, 8_912_896, 60_000_000),
    Level(180, 35_651_584, 1_069_547_520, 35_651_584, 60_000_000),
    Level(183, 35_651_584, 2_139_095_040, 35_651_584, 120_000_000),
    Level(186, 35_651_584, 4_278_190_080, 35_651_584, 240_000_000),
];

/// The level to send a copied stream with, when the one it names is higher than its picture needs. None: it
/// stays as it is, also when too little is known of it.
pub fn lower(stream: &Stream) -> Option<i64> {
    // `most`: the highest level Apple's players take.
    let (table, unit, kept, most) = match stream.codec.as_str() {
        "h264" => (&H264[..], 16, 16, 52),
        "hevc" => (&HEVC[..], 1, 4, 153),
        _ => return None,
    };
    let named = stream.level?;
    let (width, height) = (stream.width? as u64, stream.height? as u64);
    let rate = stream.frame_rate.filter(|r| r.is_finite() && *r > 0.0)?;
    let (across, down) = (width.div_ceil(unit), height.div_ceil(unit));
    let size = across * down;
    // The bits are an average; some seconds have more.
    let bits = stream.bit_rate.unwrap_or(0).saturating_mul(2);
    let needed = |kept: u64| {
        let fits = |l: &&Level| {
            size <= l.1
                && across.max(down).pow(2) <= l.1 * 8
                && (size as f64 * rate).round() as u64 <= l.2
                && size * kept <= l.3
                && bits <= l.4
        };
        table.iter().find(fits).map(|l| l.0)
    };
    // How many pictures it keeps is not known, so there is room for as many as a stream may keep. A large
    // picture would need a level for that which Apple's players do not take: then the highest they do take,
    // when all the rest fits it.
    let level = match (needed(kept)?, needed(1)) {
        (full, Some(rest)) if full > most && rest <= most => most,
        (full, _) => full,
    };
    (level < named).then_some(level)
}

/// The level as part of a cache's name, so that pieces with the file's own one in their headers are not taken
/// for new ones. Empty when it stays.
pub(crate) fn in_key(maps: &[Map]) -> String {
    let lowered = |m: &Map| match m {
        Map::Video { op: VideoOp::Copy, source, .. } => lower(source),
        _ => None,
    };
    maps.iter().find_map(lowered).map(|l| format!("-l{l}")).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(codec: &str, level: i64, size: (u32, u32), rate: f64, bits: u64) -> Stream {
        Stream {
            codec: codec.into(),
            level: Some(level),
            width: Some(size.0),
            height: Some(size.1),
            frame_rate: Some(rate),
            bit_rate: Some(bits),
            ..Default::default()
        }
    }

    #[test]
    fn a_level_named_too_high_is_lowered_to_what_the_picture_needs() {
        let (hd, uhd, sd) = ((1920, 1080), (3840, 2160), (640, 480));
        for (codec, named, size, rate, bits, wanted) in [
            ("hevc", 186, hd, 23.976, 1_500_000, Some(150)),
            ("hevc", 153, hd, 23.976, 1_500_000, Some(150)),
            // Never higher, and what fits stays.
            ("hevc", 150, hd, 23.976, 1_500_000, None),
            ("hevc", 120, hd, 23.976, 1_500_000, None),
            ("hevc", 186, hd, 120.0, 1_500_000, Some(150)),
            ("hevc", 186, hd, 23.976, 18_000_000, Some(153)),
            ("hevc", 186, (1280, 720), 25.0, 1_000_000, Some(150)),
            // 4K: what Apple's players take, as long as the picture itself fits.
            ("hevc", 186, uhd, 23.976, 15_000_000, Some(153)),
            ("hevc", 153, uhd, 23.976, 15_000_000, None),
            ("hevc", 186, uhd, 120.0, 15_000_000, Some(180)),
            ("hevc", 186, (7680, 4320), 60.0, 50_000_000, None),
            ("h264", 51, sd, 23.976, 900_000, Some(32)),
            ("h264", 32, sd, 23.976, 900_000, None),
            ("h264", 30, sd, 23.976, 900_000, None),
            ("h264", 52, hd, 23.976, 8_000_000, Some(51)),
            ("h264", 51, hd, 23.976, 8_000_000, None),
            ("h264", 41, hd, 23.976, 8_000_000, None),
            ("h264", 62, uhd, 23.976, 40_000_000, Some(52)),
            ("av1", 23, hd, 23.976, 1_500_000, None),
        ] {
            let found = lower(&stream(codec, named, size, rate, bits));
            assert_eq!(found, wanted, "{codec} {named} {size:?} {rate} {bits}");
        }
        // Too little is known: it stays.
        let whole = stream("hevc", 186, hd, 23.976, 1_500_000);
        assert_eq!(lower(&Stream { frame_rate: None, ..whole.clone() }), None);
        assert_eq!(lower(&Stream { width: None, ..whole.clone() }), None);
        assert_eq!(lower(&Stream { level: None, ..whole.clone() }), None);
        // Without its bits the size and the rate decide.
        assert_eq!(lower(&Stream { bit_rate: None, ..whole }), Some(150));
    }
}
