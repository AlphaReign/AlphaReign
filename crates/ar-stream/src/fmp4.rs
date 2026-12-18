//! Reads fragmented MP4 as ffmpeg writes it to a pipe and splits it into the init segment
//! (ftyp and moov) and fragments (moof and mdat), each with its start time. The fragments are then
//! grouped into our own segments, so the cuts are ours, not ffmpeg's.

use tokio::io::{AsyncRead, AsyncReadExt};

/// Something read from the stream.
#[derive(Debug)]
pub enum Piece {
    /// Everything before the first fragment: ftyp, moov.
    Init(Vec<u8>),
    /// One fragment: its presentation start time and its length in seconds, and its bytes (moof and mdat).
    Fragment { time: f64, duration: f64, bytes: Vec<u8> },
}

/// Splits a fragmented MP4 stream.
pub struct Splitter<R> {
    reader: R,
    init: Vec<u8>,
    init_sent: bool,
    /// Timescale and default sample length of each track, by track id, from the moov.
    tracks: Vec<(u32, u32, u32)>,
    /// The moof of the fragment whose mdat comes next, with its time and length.
    pending: Vec<u8>,
    pending_span: (f64, f64),
}

const MAX_BOX: u64 = 128 << 20;
const MAX_INIT: usize = 32 << 20;
const READ_CHUNK: usize = 64 * 1024;

impl<R: AsyncRead + Unpin> Splitter<R> {
    pub fn new(reader: R) -> Self {
        Self {
            reader,
            init: Vec::new(),
            init_sent: false,
            tracks: Vec::new(),
            pending: Vec::new(),
            pending_span: (0.0, 0.0),
        }
    }

    /// One whole box: its type and all its bytes, header included. `None` at the end.
    async fn next_box(&mut self) -> std::io::Result<Option<([u8; 4], Vec<u8>)>> {
        let mut head = [0u8; 8];
        match self.reader.read_exact(&mut head).await {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
            Err(e) => return Err(e),
        }
        let kind: [u8; 4] = head[4..].try_into().expect("4");
        let mut size = u32::from_be_bytes(head[..4].try_into().expect("4")) as u64;
        let mut bytes = head.to_vec();
        if size == 1 {
            let mut large = [0u8; 8];
            self.reader.read_exact(&mut large).await?;
            size = u64::from_be_bytes(large);
            bytes.extend_from_slice(&large);
        }
        if size == 0 {
            // To the end of the stream, bounded by MAX_BOX.
            let allowed = MAX_BOX.saturating_sub(bytes.len() as u64);
            (&mut self.reader).take(allowed + 1).read_to_end(&mut bytes).await?;
            if bytes.len() as u64 > MAX_BOX {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "unbounded box exceeds maximum size"));
            }
            return Ok(Some((kind, bytes)));
        }
        if size < bytes.len() as u64 || size > MAX_BOX {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, format!("box of {size} bytes")));
        }
        let mut left = (size as usize) - bytes.len();
        bytes.reserve(left.min(READ_CHUNK));
        let mut chunk = [0u8; READ_CHUNK];
        while left > 0 {
            let want = left.min(READ_CHUNK);
            let got = self.reader.read(&mut chunk[..want]).await?;
            if got == 0 {
                return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "truncated mp4 box"));
            }
            bytes.extend_from_slice(&chunk[..got]);
            left -= got;
        }
        Ok(Some((kind, bytes)))
    }

    fn push_init(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        if self.init.len().saturating_add(bytes.len()) > MAX_INIT {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "init segment exceeds maximum size"));
        }
        self.init.extend_from_slice(bytes);
        Ok(())
    }

    /// The next init segment or fragment, the moment it is complete. `None` at the end.
    pub async fn next(&mut self) -> std::io::Result<Option<Piece>> {
        loop {
            let Some((kind, bytes)) = self.next_box().await? else {
                if !self.init_sent && !self.init.is_empty() {
                    self.init_sent = true;
                    return Ok(Some(Piece::Init(std::mem::take(&mut self.init))));
                }
                return Ok(None);
            };
            match &kind {
                b"moof" => {
                    self.pending_span = self.fragment_span(&bytes).unwrap_or((0.0, 0.0));
                    self.pending = bytes;
                    if !self.init_sent {
                        self.init_sent = true;
                        return Ok(Some(Piece::Init(std::mem::take(&mut self.init))));
                    }
                }
                // The data of the moof before it: the fragment is whole.
                b"mdat" if !self.pending.is_empty() => {
                    let mut fragment = std::mem::take(&mut self.pending);
                    fragment.extend_from_slice(&bytes);
                    let (time, duration) = self.pending_span;
                    return Ok(Some(Piece::Fragment { time, duration, bytes: fragment }));
                }
                b"moov" => {
                    self.tracks = tracks(&bytes);
                    self.push_init(&bytes)?;
                }
                // Index boxes are not needed: the playlist is ours.
                b"sidx" | b"mfra" | b"styp" => {}
                _ if !self.init_sent => self.push_init(&bytes)?,
                _ => {}
            }
        }
    }

    /// The presentation start time and length of the fragment's first track, from tfhd, tfdt and trun.
    fn fragment_span(&self, moof: &[u8]) -> Option<(f64, f64)> {
        let moof_body = box_payload(moof)?;
        let traf = child(moof_body, b"traf")?;
        let tfhd = child(traf, b"tfhd")?;
        let flags = u32::from_be_bytes(tfhd.get(0..4)?.try_into().ok()?) & 0x00ff_ffff;
        let track = u32::from_be_bytes(tfhd.get(4..8)?.try_into().ok()?);
        let (scale, mut default_duration) =
            self.tracks.iter().find(|(id, _, _)| *id == track).map(|(_, s, d)| (*s, *d)).unwrap_or((1000, 0));
        let mut at = 8usize;
        if flags & 0x01 != 0 {
            at = at.checked_add(8)?;
        }
        if flags & 0x02 != 0 {
            at = at.checked_add(4)?;
        }
        if flags & 0x08 != 0 {
            default_duration = u32::from_be_bytes(tfhd.get(at..at.checked_add(4)?)?.try_into().ok()?);
        }
        let tfdt = child(traf, b"tfdt")?;
        // With B-frames the first decode time may be below zero; ffmpeg writes it as a wrapped number.
        let dts = if *tfdt.first()? == 1 {
            i64::from_be_bytes(tfdt.get(4..12)?.try_into().ok()?)
        } else {
            u32::from_be_bytes(tfdt.get(4..8)?.try_into().ok()?) as i32 as i64
        };
        let mut length: u64 = 0;
        let mut first_cto: Option<i64> = None;
        for trun in children(traf, b"trun") {
            let version = *trun.first()?;
            let flags = u32::from_be_bytes(trun.get(0..4)?.try_into().ok()?) & 0x00ff_ffff;
            let count = u32::from_be_bytes(trun.get(4..8)?.try_into().ok()?) as usize;
            let mut at = 8usize;
            if flags & 0x001 != 0 {
                at = at.checked_add(4)?;
            }
            if flags & 0x004 != 0 {
                at = at.checked_add(4)?;
            }
            let per_sample = [0x100, 0x200, 0x400, 0x800].iter().filter(|f| flags & **f != 0).count() * 4;
            let table_bytes = count.checked_mul(per_sample)?;
            let table_end = at.checked_add(table_bytes)?;
            if table_end > trun.len() {
                return None;
            }
            if first_cto.is_none() && count > 0 {
                if flags & 0x800 != 0 {
                    let cto_off = at + [0x100, 0x200, 0x400].iter().filter(|f| flags & **f != 0).count() * 4;
                    let raw = u32::from_be_bytes(trun.get(cto_off..cto_off + 4)?.try_into().ok()?);
                    first_cto = Some(if version == 1 { raw as i32 as i64 } else { raw as i64 });
                } else {
                    first_cto = Some(0);
                }
            }
            if flags & 0x100 != 0 {
                for i in 0..count {
                    let sample = at + i * per_sample;
                    let d = u32::from_be_bytes(trun.get(sample..sample + 4)?.try_into().ok()?) as u64;
                    length = length.saturating_add(d);
                }
            } else {
                length = length.saturating_add((count as u64).saturating_mul(default_duration as u64));
            }
        }
        let pts = dts.saturating_add(first_cto.unwrap_or(0));
        let scale = scale.max(1) as f64;
        Some((pts as f64 / scale, length as f64 / scale))
    }
}

/// Parse one box at the start of `buf`, returning `(kind, payload, rest)`.
fn split_box(buf: &[u8]) -> Option<([u8; 4], &[u8], &[u8])> {
    if buf.len() < 8 {
        return None;
    }
    let raw_size = u32::from_be_bytes(buf[0..4].try_into().ok()?) as u64;
    let kind: [u8; 4] = buf[4..8].try_into().ok()?;
    let (header_len, size) = if raw_size == 1 {
        if buf.len() < 16 {
            return None;
        }
        let large = u64::from_be_bytes(buf[8..16].try_into().ok()?);
        (16usize, usize::try_from(large).ok()?)
    } else if raw_size == 0 {
        (8usize, buf.len())
    } else {
        (8usize, raw_size as usize)
    };
    if size < header_len || size > buf.len() {
        return None;
    }
    Some((kind, &buf[header_len..size], &buf[size..]))
}

fn box_payload(whole_box: &[u8]) -> Option<&[u8]> {
    split_box(whole_box).map(|(_, payload, _)| payload)
}

fn children<'a>(mut body: &'a [u8], wanted: &[u8; 4]) -> impl Iterator<Item = &'a [u8]> + 'a {
    let wanted = *wanted;
    std::iter::from_fn(move || {
        while !body.is_empty() {
            let (kind, payload, rest) = split_box(body)?;
            body = rest;
            if kind == wanted {
                return Some(payload);
            }
        }
        None
    })
}

/// The body of the first child box of `kind` in `body` (a list of boxes).
fn child<'a>(body: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    children(body, kind).next()
}

/// Each track's id, media timescale and default sample length (from mvex/trex), from a moov box.
fn tracks(moov: &[u8]) -> Vec<(u32, u32, u32)> {
    let Some(moov_body) = box_payload(moov) else { return Vec::new() };
    let defaults: Vec<(u32, u32)> = child(moov_body, b"mvex")
        .map(|mvex| {
            children(mvex, b"trex")
                .filter_map(|trex| {
                    let id = u32::from_be_bytes(trex.get(4..8)?.try_into().ok()?);
                    let duration = u32::from_be_bytes(trex.get(12..16)?.try_into().ok()?);
                    Some((id, duration))
                })
                .collect()
        })
        .unwrap_or_default();
    let mut out = Vec::new();
    for trak in children(moov_body, b"trak") {
        let id = child(trak, b"tkhd").and_then(|tkhd| {
            let at = if *tkhd.first()? == 1 { 20 } else { 12 };
            Some(u32::from_be_bytes(tkhd.get(at..at + 4)?.try_into().ok()?))
        });
        let scale = child(trak, b"mdia").and_then(|mdia| child(mdia, b"mdhd")).and_then(|mdhd| {
            let at = if *mdhd.first()? == 1 { 20 } else { 12 };
            Some(u32::from_be_bytes(mdhd.get(at..at + 4)?.try_into().ok()?))
        });
        if let (Some(id), Some(scale)) = (id, scale) {
            let duration = defaults.iter().find(|(t, _)| *t == id).map(|(_, d)| *d).unwrap_or(0);
            out.push((id, scale, duration));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        out
    }

    fn full(version: u8, rest: &[u8]) -> Vec<u8> {
        let mut out = vec![version, 0, 0, 0];
        out.extend_from_slice(rest);
        out
    }

    fn moov(track: u32, timescale: u32) -> Vec<u8> {
        let mut tkhd = vec![0u8; 8];
        tkhd.extend_from_slice(&track.to_be_bytes());
        let mut mdhd = vec![0u8; 8];
        mdhd.extend_from_slice(&timescale.to_be_bytes());
        let trak = [boxed(b"tkhd", &full(0, &tkhd)), boxed(b"mdia", &boxed(b"mdhd", &full(0, &mdhd)))].concat();
        boxed(b"moov", &boxed(b"trak", &trak))
    }

    fn fragment(track: u32, decode: u64, payload: &[u8]) -> Vec<u8> {
        let tfhd = boxed(b"tfhd", &full(0, &track.to_be_bytes()));
        let tfdt = boxed(b"tfdt", &full(1, &decode.to_be_bytes()));
        // Two samples of 1001 ticks each (90 kHz), lengths written per sample.
        let mut trun = vec![0u8, 0, 0x01, 0x00];
        trun.extend_from_slice(&2u32.to_be_bytes());
        trun.extend_from_slice(&1001u32.to_be_bytes());
        trun.extend_from_slice(&1001u32.to_be_bytes());
        let trun = boxed(b"trun", &trun);
        [boxed(b"moof", &boxed(b"traf", &[tfhd, tfdt, trun].concat())), boxed(b"mdat", payload)].concat()
    }

    #[tokio::test]
    async fn a_stream_splits_into_init_and_timed_fragments() {
        let ftyp = boxed(b"ftyp", b"iso5\0\0\0\0");
        let stream = [
            ftyp.clone(),
            moov(1, 90_000),
            fragment(1, 0, b"a"),
            fragment(1, 450_450, b"bb"),
            fragment(1, 900_900, b"c"),
            fragment(1, (-7_507i64) as u64, b"d"),
        ]
        .concat();
        let mut split = Splitter::new(stream.as_slice());
        let Some(Piece::Init(init)) = split.next().await.unwrap() else { panic!("init first") };
        assert!(init.starts_with(&ftyp));
        let mut times = Vec::new();
        while let Some(piece) = split.next().await.unwrap() {
            let Piece::Fragment { time, duration, bytes } = piece else { panic!("one init") };
            assert_eq!(&bytes[4..8], b"moof");
            assert!((duration - 2002.0 / 90_000.0).abs() < 1e-9, "{duration}");
            times.push(time);
        }
        assert_eq!(times, vec![0.0, 5.005, 10.01, -0.083_411_111_111_111_11]);
    }

    #[tokio::test]
    async fn composition_offset_and_default_duration_run_in_constant_time() {
        let ftyp = boxed(b"ftyp", b"iso5\0\0\0\0");
        // tfhd with default_sample_duration (0x08) = 1001; tfdt = -7507; trun v0 with CTO (0x800) = +7507
        let mut tfhd_body = vec![0u8, 0, 0, 0x08];
        tfhd_body.extend_from_slice(&1u32.to_be_bytes());
        tfhd_body.extend_from_slice(&1001u32.to_be_bytes());
        let tfhd = boxed(b"tfhd", &tfhd_body);
        let tfdt = boxed(b"tfdt", &full(1, &((-7_507i64) as u64).to_be_bytes()));
        let mut trun_body = vec![0u8, 0, 0x08, 0x00];
        trun_body.extend_from_slice(&2u32.to_be_bytes());
        trun_body.extend_from_slice(&7_507u32.to_be_bytes());
        trun_body.extend_from_slice(&0u32.to_be_bytes());
        let trun = boxed(b"trun", &trun_body);
        let frag = [boxed(b"moof", &boxed(b"traf", &[tfhd, tfdt, trun].concat())), boxed(b"mdat", b"ok")].concat();
        let stream = [ftyp, moov(1, 90_000), frag].concat();

        let mut split = Splitter::new(stream.as_slice());
        assert!(matches!(split.next().await.unwrap(), Some(Piece::Init(_))));
        let Some(Piece::Fragment { time, duration, .. }) = split.next().await.unwrap() else {
            panic!("expected fragment");
        };
        assert!(time.abs() < 1e-9, "DTS -7507 + CTO +7507 = PTS 0, got {time}");
        assert!((duration - 2002.0 / 90_000.0).abs() < 1e-9, "{duration}");
    }
}
