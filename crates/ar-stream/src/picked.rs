//! Single keyframes of a film, taken from the places its own index names, without reading the rest: of a
//! 60 GB film about 1 GB for a picture every ten seconds. They come out as a small Matroska stream for
//! ffmpeg, with the codec's own setup from the film, each picture at the time it stands for.

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;

use crate::alone;
use crate::keyframes::{mkv, mp4};

const H264: &str = "V_MPEG4/ISO/AVC";
const HEVC: &str = "V_MPEGH/ISO/HEVC";

pub(crate) struct Picker {
    file: BufReader<File>,
    kind: Kind,
    /// When each keyframe is shown, in the order of the index.
    times: Vec<f64>,
    /// So that a decoder does not wait for the pictures between, or put these in another order: H.264 gets
    /// other heads, HEVC other names for its units, whose length is so many bytes.
    h264: Option<alone::Setup>,
    hevc: Option<usize>,
    head: Vec<u8>,
    track: u64,
}

enum Kind {
    Mkv(mkv::Index),
    Mp4(mp4::Index),
}

fn element(id: &[u8], body: &[u8]) -> Vec<u8> {
    let mut out = id.to_vec();
    out.extend((0x0100_0000_0000_0000u64 | body.len() as u64).to_be_bytes());
    out.extend(body);
    out
}

fn number(id: &[u8], value: u64) -> Vec<u8> {
    element(id, &value.to_be_bytes())
}

fn hevc(codec: &str, setup: &[u8]) -> Option<usize> {
    setup.get(21).filter(|_| codec == HEVC).map(|b| (b & 3) as usize + 1)
}

/// A keyframe with others before it that need earlier ones (CRA) is written like one where the film was cut
/// (BLA): only the name of its units differs, and that one does not count on from the picture before.
fn cut(picture: &mut [u8], length: usize) {
    let mut at = 0;
    while let Some(long) = picture.get(at..at + length) {
        let long = long.iter().fold(0usize, |n, b| n << 8 | *b as usize);
        at += length;
        if let Some(first) = picture.get_mut(at).filter(|b| **b >> 1 & 63 == 21) {
            *first = *first & 0x81 | 18 << 1;
        }
        at = at.saturating_add(long);
    }
}

fn h264(codec: &str, setup: &[u8]) -> Option<alone::Setup> {
    alone::Setup::read(setup).filter(|_| codec == H264)
}

/// The codec and its setup out of a TrackEntry.
fn codec_of(entry: &[u8]) -> (String, Vec<u8>) {
    let (mut codec, mut setup) = (String::new(), Vec::new());
    let mut rest = entry;
    while let Some(&first) = rest.first() {
        let id = first.leading_zeros() as usize + 1;
        let Some(&second) = rest.get(id) else { break };
        let size = second.leading_zeros() as usize + 1;
        let Some(coded) = rest.get(id..id + size).filter(|_| size <= 8 && id <= 4) else { break };
        let long = coded.iter().fold(0u64, |n, b| n << 8 | *b as u64) & !(1u64 << (7 * size));
        let Some(body) = (id + size).checked_add(long as usize).and_then(|end| rest.get(id + size..end)) else { break };
        match &rest[..id] {
            [0x86] => codec = String::from_utf8_lossy(body).trim_end_matches('\0').to_string(),
            [0x63, 0xA2] => setup = body.to_vec(),
            _ => {}
        }
        rest = &rest[id + size + body.len()..];
    }
    (codec, setup)
}

impl Picker {
    /// None when the file has no index that can be used this way.
    pub fn open(path: &Path) -> Option<Self> {
        let mut file = BufReader::new(File::open(path).ok()?);
        let mut magic = [0u8; 4];
        file.read_exact(&mut magic).ok()?;
        file.seek(SeekFrom::Start(0)).ok()?;
        if magic == [0x1A, 0x45, 0xDF, 0xA3] {
            let index = mkv::index(&mut file).ok()??;
            let (track, entry) = index.head(&mut file).ok()?;
            let (codec, setup) = codec_of(&entry);
            let times = index.points.iter().map(|p| p.time).collect();
            let head = element(&[0xAE], &entry);
            let (h264, hevc) = (h264(&codec, &setup), hevc(&codec, &setup));
            return Some(Self { file, kind: Kind::Mkv(index), times, h264, hevc, head, track });
        }
        let index = mp4::index(&mut file).ok()??;
        let of = index.head(&mut file).ok()??;
        // Dolby Vision without a base layer keeps its colours only when ffmpeg reads the file itself.
        let codec = match &of.name {
            b"avc1" | b"avc3" => H264,
            b"hvc1" | b"hev1" => HEVC,
            b"av01" => "V_AV1",
            b"vp09" => "V_VP9",
            _ => return None,
        };
        let size = [number(&[0xB0], of.width as u64), number(&[0xBA], of.height as u64)].concat();
        let mut entry = [number(&[0xD7], 1), number(&[0x73, 0xC5], 1), number(&[0x83], 1)].concat();
        entry.extend(element(&[0x86], codec.as_bytes()));
        if !of.setup.is_empty() {
            entry.extend(element(&[0x63, 0xA2], &of.setup));
        }
        entry.extend(element(&[0xE0], &size));
        let times = index.times.clone();
        let (h264, hevc) = (h264(codec, &of.setup), hevc(codec, &of.setup));
        Some(Self { file, kind: Kind::Mp4(index), times, h264, hevc, head: element(&[0xAE], &entry), track: 1 })
    }

    /// Which keyframe stands for each picture: the nearest to its time.
    fn nearest(&self, count: usize, interval: f64) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.times.len()).collect();
        order.sort_by(|a, b| self.times[*a].total_cmp(&self.times[*b]));
        let mut at = 0;
        (0..count)
            .map(|n| {
                let wanted = n as f64 * interval;
                let off = |n: usize| (self.times[order[n]] - wanted).abs();
                while at + 1 < order.len() && off(at + 1) <= off(at) {
                    at += 1;
                }
                order[at]
            })
            .collect()
    }

    /// Write `count` pictures, one for every `interval` seconds, and say how many of them were found.
    pub fn write(mut self, count: usize, interval: f64, out: &mut impl Write) -> io::Result<usize> {
        let chosen = self.nearest(count, interval);
        let places = match &self.kind {
            Kind::Mp4(index) => index.places(&mut self.file, &chosen)?.unwrap_or_default(),
            Kind::Mkv(_) => Vec::new(),
        };
        let ebml =
            [number(&[0x42, 0x86], 1), number(&[0x42, 0xF7], 1), number(&[0x42, 0xF2], 4), number(&[0x42, 0xF3], 8)]
                .concat();
        let ebml =
            [ebml, element(&[0x42, 0x82], b"matroska"), number(&[0x42, 0x87], 4), number(&[0x42, 0x85], 2)].concat();
        out.write_all(&element(&[0x1A, 0x45, 0xDF, 0xA3], &ebml))?;
        // A segment that ends with the stream.
        out.write_all(&[0x18, 0x53, 0x80, 0x67, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF])?;
        let info =
            [number(&[0x2A, 0xD7, 0xB1], 1_000_000), element(&[0x4D, 0x80], b"ar"), element(&[0x57, 0x41], b"ar")];
        out.write_all(&element(&[0x15, 0x49, 0xA9, 0x66], &info.concat()))?;
        out.write_all(&element(&[0x16, 0x54, 0xAE, 0x6B], &self.head))?;
        let mut last: (usize, Vec<u8>) = (usize::MAX, Vec::new());
        let mut found = 0;
        for (n, which) in chosen.into_iter().enumerate() {
            if last.0 != which {
                let picture = match &self.kind {
                    Kind::Mkv(index) => index.picture(&mut self.file, &index.points[which])?,
                    Kind::Mp4(_) => match places.get(n) {
                        Some(&(at, long)) if long > 0 && long <= 64 << 20 => {
                            self.file.seek(SeekFrom::Start(at))?;
                            let mut picture = vec![0; long as usize];
                            self.file.read_exact(&mut picture)?;
                            Some(picture)
                        }
                        _ => None,
                    },
                };
                let Some(mut picture) = picture else { continue };
                if let Some(setup) = &mut self.h264 {
                    picture = setup.alone(picture, n as u32);
                }
                if let Some(length) = self.hevc {
                    cut(&mut picture, length);
                }
                last = (which, picture);
            } else {
                // The same again: the one before stands until another comes.
                found += 1;
                continue;
            }
            let mut block = (0x1000_0000u32 | self.track as u32).to_be_bytes().to_vec();
            block.extend([0, 0, 0x80]);
            block.extend(&last.1);
            let time = number(&[0xE7], (n as f64 * interval * 1000.0).round() as u64);
            out.write_all(&element(&[0x1F, 0x43, 0xB6, 0x75], &[time, element(&[0xA3], &block)].concat()))?;
            found += 1;
        }
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    /// The pictures ffmpeg decodes: when each is shown, and the sum over its content.
    fn decoded(input: &[&str], stdin: Option<Vec<u8>>) -> Vec<(f64, String)> {
        let mut run = Command::new("ffmpeg")
            .args(["-v", "error"])
            .args(input)
            .args(["-map", "0:v:0", "-fps_mode", "passthrough", "-enc_time_base", "1:1000", "-f", "framemd5", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut pipe = run.stdin.take().unwrap();
        let feeder = std::thread::spawn(move || pipe.write_all(&stdin.unwrap_or_default()));
        let out = run.wait_with_output().unwrap();
        let _ = feeder.join();
        assert!(out.stderr.is_empty(), "{input:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| !l.starts_with('#'))
            .map(|l| {
                let parts: Vec<&str> = l.split(',').map(str::trim).collect();
                (parts[2].parse::<f64>().unwrap() / 1000.0, parts[5].to_string())
            })
            .collect()
    }

    #[test]
    fn pictures_are_the_keyframes_of_the_film() {
        if Command::new("ffmpeg").arg("-version").output().is_err() {
            return;
        }
        let dir = ar_db::TempFolder::new();
        let x265 = "keyint=60:min-keyint=20:bframes=4:open-gop=1:log-level=none";
        let ways: &[(&str, &[&str])] = &[
            ("a.mkv", &["-c:v", "libx264", "-g", "50", "-bf", "3"]),
            ("a.mp4", &["-c:v", "libx264", "-g", "50", "-bf", "3"]),
            ("open.mkv", &["-c:v", "libx264", "-g", "50", "-bf", "3", "-flags", "-cgop", "-x264-params", "open-gop=1"]),
            ("open.mp4", &["-c:v", "libx264", "-g", "50", "-bf", "3", "-flags", "-cgop", "-x264-params", "open-gop=1"]),
            (
                "lines.mkv",
                &["-c:v", "libx264", "-g", "50", "-flags", "+ildct+ilme-cgop", "-x264-params", "open-gop=1:slices=4"],
            ),
            (
                "plain.mkv",
                &["-c:v", "libx264", "-g", "50", "-flags", "-cgop", "-x264-params", "open-gop=1:cabac=0:8x8dct=0"],
            ),
            (
                "blu.mkv",
                &[
                    "-c:v",
                    "libx264",
                    "-g",
                    "24",
                    "-flags",
                    "-cgop",
                    "-x264-params",
                    "open-gop=1:bluray-compat=1:slices=4:aud=1:repeat-headers=1:nal-hrd=vbr:vbv-maxrate=40000:vbv-bufsize=30000",
                ],
            ),
            (
                "ten.mkv",
                &[
                    "-c:v",
                    "libx264",
                    "-g",
                    "50",
                    "-flags",
                    "-cgop",
                    "-x264-params",
                    "open-gop=1",
                    "-pix_fmt",
                    "yuv420p10le",
                ],
            ),
            ("b.mkv", &["-c:v", "libx265", "-x265-params", x265, "-pix_fmt", "yuv420p10le"]),
            ("b.mp4", &["-c:v", "libx265", "-x265-params", x265, "-pix_fmt", "yuv420p10le", "-tag:v", "hvc1"]),
            // The number that tells the order is the same for every keyframe.
            (
                "same.mkv",
                &[
                    "-c:v",
                    "libx265",
                    "-x265-params",
                    "keyint=48:min-keyint=48:scenecut=0:open-gop=1:log2-max-poc-lsb=4:log-level=none",
                ],
            ),
            // One keyframe in half a minute.
            ("few.mkv", &["-c:v", "libx264", "-g", "300", "-keyint_min", "300", "-sc_threshold", "0"]),
            ("c.webm", &["-c:v", "libvpx-vp9", "-g", "50", "-deadline", "realtime", "-cpu-used", "8"]),
        ];
        for (name, how) in ways {
            let film = dir.path().join(name);
            let made = Command::new("ffmpeg")
                .args(["-v", "error", "-f", "lavfi", "-i", "testsrc2=size=320x180:rate=10:duration=60"])
                .args(*how)
                .arg(&film)
                .output()
                .unwrap();
            assert!(made.status.success(), "{name}: {}", String::from_utf8_lossy(&made.stderr));
            let path = film.to_str().unwrap();
            let all = decoded(&["-i", path], None);
            let mut stream = Vec::new();
            let found = Picker::open(&film).unwrap_or_else(|| panic!("{name}")).write(12, 5.0, &mut stream).unwrap();
            assert_eq!(found, 12, "{name}");
            let picked = decoded(&["-f", "matroska", "-i", "pipe:0"], Some(stream));
            // Where two times have the same keyframe there is one picture for both.
            let least = if *name == "few.mkv" { 2 } else { 10 };
            assert!(picked.len() >= least && picked[0].0 < 0.002, "{name}: {picked:?}");
            assert!(picked.windows(2).all(|w| w[0].0 < w[1].0), "{name}: {picked:?}");
            for n in 0..12 {
                let wanted = n as f64 * 5.0;
                let Some((_, sum)) = picked.iter().rfind(|(at, _)| *at < wanted + 0.002) else {
                    panic!("{name}: {picked:?}")
                };
                // Exactly as it is in the film, and as near as the keyframes are.
                let far = if *name == "few.mkv" { 30.1 } else { 3.1 };
                let same: Vec<f64> = all.iter().filter(|(_, s)| s == sum).map(|(t, _)| *t).collect();
                assert!(same.iter().any(|t| (t - wanted).abs() <= far), "{name}: picture {n} is that of {same:?}");
            }
        }
    }
}
