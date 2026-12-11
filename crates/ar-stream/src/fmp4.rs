//! Reads fragmented MP4 as ffmpeg writes it to a pipe and splits it into the init segment
//! (ftyp and moov) and fragments (moof and mdat), each with its start time. The fragments are then
//! grouped into our own segments, so the cuts are ours, not ffmpeg's.

use tokio::io::{AsyncRead, AsyncReadExt};

/// Something read from the stream.
#[derive(Debug)]
pub enum Piece {
    /// Everything before the first fragment: ftyp, moov.
    Init(Vec<u8>),
    /// One fragment: its decode start time in seconds, and its bytes (moof and mdat).
    Fragment { time: f64, bytes: Vec<u8> },
}

/// Splits a fragmented MP4 stream.
pub struct Splitter<R> {
    reader: R,
    init: Vec<u8>,
    init_sent: bool,
    /// Timescale of each track, by track id, from the moov.
    timescales: Vec<(u32, u32)>,
    /// Bytes of the fragment being gathered.
    pending: Vec<u8>,
    pending_time: Option<f64>,
}

const MAX_BOX: u64 = 1 << 31;

impl<R: AsyncRead + Unpin> Splitter<R> {
    pub fn new(reader: R) -> Self {
        Self {
            reader,
            init: Vec::new(),
            init_sent: false,
            timescales: Vec::new(),
            pending: Vec::new(),
            pending_time: None,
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
            // To the end of the stream.
            self.reader.read_to_end(&mut bytes).await?;
            return Ok(Some((kind, bytes)));
        }
        if size < bytes.len() as u64 || size > MAX_BOX {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, format!("box of {size} bytes")));
        }
        let have = bytes.len();
        bytes.resize(size as usize, 0);
        self.reader.read_exact(&mut bytes[have..]).await?;
        Ok(Some((kind, bytes)))
    }

    /// The next init segment or fragment. `None` at the end of the stream.
    pub async fn next(&mut self) -> std::io::Result<Option<Piece>> {
        loop {
            let Some((kind, bytes)) = self.next_box().await? else {
                return Ok(self.flush());
            };
            match &kind {
                b"moof" => {
                    if !self.init_sent {
                        self.init_sent = true;
                        let piece = Piece::Init(std::mem::take(&mut self.init));
                        self.pending_time = self.fragment_time(&bytes);
                        self.pending = bytes;
                        return Ok(Some(piece));
                    }
                    let done = self.flush();
                    self.pending_time = self.fragment_time(&bytes);
                    self.pending = bytes;
                    if done.is_some() {
                        return Ok(done);
                    }
                }
                b"mdat" if self.init_sent => self.pending.extend_from_slice(&bytes),
                b"moov" => {
                    self.timescales = timescales(&bytes);
                    self.init.extend_from_slice(&bytes);
                }
                // Index boxes are not needed: the playlist is ours.
                b"sidx" | b"mfra" | b"styp" => {}
                _ if !self.init_sent => self.init.extend_from_slice(&bytes),
                _ => {}
            }
        }
    }

    fn flush(&mut self) -> Option<Piece> {
        if self.pending.is_empty() {
            if !self.init_sent && !self.init.is_empty() {
                self.init_sent = true;
                return Some(Piece::Init(std::mem::take(&mut self.init)));
            }
            return None;
        }
        let bytes = std::mem::take(&mut self.pending);
        Some(Piece::Fragment { time: self.pending_time.take().unwrap_or(0.0), bytes })
    }

    /// The decode time of the fragment's first track, from its tfhd and tfdt.
    fn fragment_time(&self, moof: &[u8]) -> Option<f64> {
        let traf = child(&moof[8..], b"traf")?;
        let tfhd = child(traf, b"tfhd")?;
        let track = u32::from_be_bytes(tfhd.get(4..8)?.try_into().ok()?);
        let tfdt = child(traf, b"tfdt")?;
        // With B-frames the first decode time is below zero; ffmpeg writes it as a wrapped number.
        let time = if tfdt[0] == 1 {
            i64::from_be_bytes(tfdt.get(4..12)?.try_into().ok()?)
        } else {
            u32::from_be_bytes(tfdt.get(4..8)?.try_into().ok()?) as i32 as i64
        };
        let scale = self.timescales.iter().find(|(id, _)| *id == track).map(|(_, s)| *s).unwrap_or(1000);
        Some(time as f64 / scale.max(1) as f64)
    }
}

/// The body of the first child box of `kind` in `body` (a list of boxes).
fn child<'a>(body: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    let mut at = 0usize;
    while at + 8 <= body.len() {
        let size = u32::from_be_bytes(body[at..at + 4].try_into().ok()?) as usize;
        if size < 8 || at + size > body.len() {
            return None;
        }
        if &body[at + 4..at + 8] == kind {
            return Some(&body[at + 8..at + size]);
        }
        at += size;
    }
    None
}

/// Each track's id and media timescale, from a moov box.
fn timescales(moov: &[u8]) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    let mut body = &moov[8..];
    while body.len() >= 8 {
        let size = u32::from_be_bytes(body[..4].try_into().unwrap_or_default()) as usize;
        if size < 8 || size > body.len() {
            break;
        }
        if &body[4..8] == b"trak" {
            let trak = &body[8..size];
            let id = child(trak, b"tkhd").and_then(|tkhd| {
                let at = if tkhd[0] == 1 { 20 } else { 12 };
                Some(u32::from_be_bytes(tkhd.get(at..at + 4)?.try_into().ok()?))
            });
            let scale = child(trak, b"mdia").and_then(|mdia| child(mdia, b"mdhd")).and_then(|mdhd| {
                let at = if mdhd[0] == 1 { 20 } else { 12 };
                Some(u32::from_be_bytes(mdhd.get(at..at + 4)?.try_into().ok()?))
            });
            if let (Some(id), Some(scale)) = (id, scale) {
                out.push((id, scale));
            }
        }
        body = &body[size..];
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
        [boxed(b"moof", &boxed(b"traf", &[tfhd, tfdt].concat())), boxed(b"mdat", payload)].concat()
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
            let Piece::Fragment { time, bytes } = piece else { panic!("one init") };
            assert_eq!(&bytes[4..8], b"moof");
            times.push(time);
        }
        assert_eq!(times, vec![0.0, 5.005, 10.01, -0.083_411_111_111_111_11]);
    }
}
