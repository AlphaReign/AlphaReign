//! Where the video keyframes of a file are, read from the file's own index: the Cues of a
//! Matroska file, the sample tables of an MP4. Both are a few kilobytes, so this takes
//! milliseconds even for a large film. Files without such an index are read packet by packet
//! with ffprobe instead (see `facts`), which reads the whole file.
//!
//! Times are presentation times in seconds, as ffmpeg reports them for the packets.

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

/// Keyframe times, sorted, and where they came from.
#[derive(Debug, Clone, PartialEq)]
pub struct Keyframes {
    pub times: Vec<f64>,
    pub from: &'static str,
}

/// Read the keyframe index of an MKV/WebM or MP4/MOV file. `None` when the file has no index
/// that can be read this way.
pub fn read_index(path: &Path) -> Option<Keyframes> {
    let mut file = BufReader::new(File::open(path).ok()?);
    let mut magic = [0u8; 12];
    file.read_exact(&mut magic).ok()?;
    file.seek(SeekFrom::Start(0)).ok()?;
    let times = if magic[..4] == [0x1A, 0x45, 0xDF, 0xA3] {
        mkv::cues(&mut file).ok().flatten().map(|t| (t, "mkv-cues"))
    } else if &magic[4..8] == b"ftyp" || &magic[4..8] == b"moov" || &magic[4..8] == b"free" || &magic[4..8] == b"wide" {
        mp4::sync_samples(&mut file).ok().flatten().map(|t| (t, "mp4-index"))
    } else {
        None
    }?;
    let (mut times, from) = times;
    times.sort_by(|a, b| a.total_cmp(b));
    times.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    if times.is_empty() {
        return None;
    }
    Some(Keyframes { times, from })
}

/// Keyframe times as stored in the database: f64 seconds, little-endian.
pub fn to_blob(times: &[f64]) -> Vec<u8> {
    times.iter().flat_map(|t| t.to_le_bytes()).collect()
}

pub fn from_blob(blob: &[u8]) -> Vec<f64> {
    blob.as_chunks::<8>().0.iter().map(|c| f64::from_le_bytes(*c)).collect()
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_string())
}

mod mkv {
    //! Just enough EBML to find TimestampScale, the first video track and the Cues.
    use super::*;

    const SEGMENT: u32 = 0x1853_8067;
    const SEEK_HEAD: u32 = 0x114D_9B74;
    const SEEK: u32 = 0x4DBB;
    const SEEK_ID: u32 = 0x53AB;
    const SEEK_POSITION: u32 = 0x53AC;
    const INFO: u32 = 0x1549_A966;
    const TIMESTAMP_SCALE: u32 = 0x2AD7B1;
    const TRACKS: u32 = 0x1654_AE6B;
    const TRACK_ENTRY: u32 = 0xAE;
    const TRACK_NUMBER: u32 = 0xD7;
    const TRACK_TYPE: u32 = 0x83;
    const CUES: u32 = 0x1C53_BB6B;
    const CUE_POINT: u32 = 0xBB;
    const CUE_TIME: u32 = 0xB3;
    const CUE_TRACK_POSITIONS: u32 = 0xB7;
    const CUE_TRACK: u32 = 0xF7;
    const CLUSTER: u32 = 0x1F43_B675;

    /// A size of all ones: the element runs to the end of its parent.
    const UNKNOWN: u64 = u64::MAX;

    fn read_id(r: &mut impl Read) -> io::Result<u32> {
        let mut first = [0u8; 1];
        r.read_exact(&mut first)?;
        let len = first[0].leading_zeros() as usize + 1;
        if len > 4 {
            return Err(invalid("bad element id"));
        }
        let mut id = first[0] as u32;
        for _ in 1..len {
            r.read_exact(&mut first)?;
            id = (id << 8) | first[0] as u32;
        }
        Ok(id)
    }

    fn read_size(r: &mut impl Read) -> io::Result<u64> {
        let mut first = [0u8; 1];
        r.read_exact(&mut first)?;
        let len = first[0].leading_zeros() as usize + 1;
        if len > 8 {
            return Err(invalid("bad element size"));
        }
        let mask = if len == 8 { 0 } else { 0xFFu8 >> len };
        let mut size = (first[0] & mask) as u64;
        let mut all_ones = (first[0] & mask) == mask;
        for _ in 1..len {
            r.read_exact(&mut first)?;
            all_ones &= first[0] == 0xFF;
            size = (size << 8) | first[0] as u64;
        }
        Ok(if all_ones { UNKNOWN } else { size })
    }

    fn read_uint(r: &mut impl Read, size: u64) -> io::Result<u64> {
        if size > 8 {
            return Err(invalid("integer too long"));
        }
        let mut value = 0u64;
        let mut byte = [0u8; 1];
        for _ in 0..size {
            r.read_exact(&mut byte)?;
            value = (value << 8) | byte[0] as u64;
        }
        Ok(value)
    }

    /// The children of an element of `size` bytes at the reader's place: (id, size, data start).
    fn children<R: Read + Seek>(r: &mut R, size: u64) -> io::Result<Vec<(u32, u64, u64)>> {
        let start = r.stream_position()?;
        let end = start.checked_add(size).ok_or_else(|| invalid("size overflow"))?;
        let mut out = Vec::new();
        while r.stream_position()? < end {
            let id = read_id(r)?;
            let len = read_size(r)?;
            let at = r.stream_position()?;
            if len == UNKNOWN {
                return Err(invalid("element of unknown size inside a known one"));
            }
            out.push((id, len, at));
            r.seek(SeekFrom::Start(at + len))?;
        }
        Ok(out)
    }

    /// The Cue times of the first video track, in seconds.
    pub fn cues<R: Read + Seek>(r: &mut R) -> io::Result<Option<Vec<f64>>> {
        // The EBML header, then the Segment.
        let id = read_id(r)?;
        let size = read_size(r)?;
        if id != 0x1A45_DFA3 || size == UNKNOWN {
            return Err(invalid("not EBML"));
        }
        r.seek(SeekFrom::Current(size as i64))?;
        if read_id(r)? != SEGMENT {
            return Err(invalid("no Segment"));
        }
        let segment_size = read_size(r)?;
        let segment = r.stream_position()?;
        let file_end = r.seek(SeekFrom::End(0))?;
        let segment_end = if segment_size == UNKNOWN { file_end } else { (segment + segment_size).min(file_end) };

        // Top-level elements, up to the first Cluster; the SeekHead says where the rest are.
        let mut places: Vec<(u32, u64)> = Vec::new();
        r.seek(SeekFrom::Start(segment))?;
        while r.stream_position()? < segment_end {
            let at = r.stream_position()?;
            let id = read_id(r)?;
            let size = read_size(r)?;
            let data = r.stream_position()?;
            if id == CLUSTER || size == UNKNOWN {
                break;
            }
            places.push((id, at));
            if id == SEEK_HEAD {
                for (child, len, child_at) in children(r, size)? {
                    if child != SEEK {
                        continue;
                    }
                    r.seek(SeekFrom::Start(child_at))?;
                    let (mut target, mut position) = (None, None);
                    for (field, flen, fat) in children(r, len)? {
                        r.seek(SeekFrom::Start(fat))?;
                        match field {
                            SEEK_ID => target = Some(read_uint(r, flen)? as u32),
                            SEEK_POSITION => position = Some(read_uint(r, flen)?),
                            _ => {}
                        }
                    }
                    if let (Some(target), Some(position)) = (target, position) {
                        places.push((target, segment + position));
                    }
                }
            }
            r.seek(SeekFrom::Start(data + size))?;
        }

        let element = |r: &mut R, wanted: u32| -> io::Result<Option<u64>> {
            let Some(&(_, at)) = places.iter().find(|(id, _)| *id == wanted) else { return Ok(None) };
            r.seek(SeekFrom::Start(at))?;
            if read_id(r)? != wanted {
                return Ok(None);
            }
            let size = read_size(r)?;
            Ok(if size == UNKNOWN { None } else { Some(size) })
        };

        let mut scale = 1_000_000u64;
        if let Some(size) = element(r, INFO)? {
            for (id, len, at) in children(r, size)? {
                if id == TIMESTAMP_SCALE {
                    r.seek(SeekFrom::Start(at))?;
                    scale = read_uint(r, len)?;
                }
            }
        }
        let mut video_track = None;
        if let Some(size) = element(r, TRACKS)? {
            for (id, len, at) in children(r, size)? {
                if id != TRACK_ENTRY || video_track.is_some() {
                    continue;
                }
                r.seek(SeekFrom::Start(at))?;
                let (mut number, mut kind) = (None, None);
                for (field, flen, fat) in children(r, len)? {
                    r.seek(SeekFrom::Start(fat))?;
                    match field {
                        TRACK_NUMBER => number = Some(read_uint(r, flen)?),
                        TRACK_TYPE => kind = Some(read_uint(r, flen)?),
                        _ => {}
                    }
                }
                if kind == Some(1) {
                    video_track = number;
                }
            }
        }
        let Some(video_track) = video_track else { return Ok(None) };
        let Some(size) = element(r, CUES)? else { return Ok(None) };
        let mut times = Vec::new();
        for (id, len, at) in children(r, size)? {
            if id != CUE_POINT {
                continue;
            }
            r.seek(SeekFrom::Start(at))?;
            let mut time = None;
            let mut for_video = false;
            for (field, flen, fat) in children(r, len)? {
                r.seek(SeekFrom::Start(fat))?;
                match field {
                    CUE_TIME => time = Some(read_uint(r, flen)?),
                    CUE_TRACK_POSITIONS => {
                        for (pos, plen, pat) in children(r, flen)? {
                            if pos == CUE_TRACK {
                                r.seek(SeekFrom::Start(pat))?;
                                for_video |= read_uint(r, plen)? == video_track;
                            }
                        }
                    }
                    _ => {}
                }
            }
            if let (Some(time), true) = (time, for_video) {
                times.push(time as f64 * scale as f64 / 1e9);
            }
        }
        Ok(if times.is_empty() { None } else { Some(times) })
    }
}

mod mp4 {
    //! The sync samples of the first video track, from its sample tables (stss, stts, ctts) and
    //! its edit list, the way ffmpeg turns them into presentation times.
    use super::*;

    struct Box_ {
        kind: [u8; 4],
        data: u64,
        end: u64,
    }

    fn next_box<R: Read + Seek>(r: &mut R, limit: u64) -> io::Result<Option<Box_>> {
        let at = r.stream_position()?;
        if at + 8 > limit {
            return Ok(None);
        }
        let mut head = [0u8; 8];
        r.read_exact(&mut head)?;
        let mut size = u32::from_be_bytes(head[..4].try_into().expect("4")) as u64;
        let kind: [u8; 4] = head[4..].try_into().expect("4");
        let mut data = at + 8;
        if size == 1 {
            let mut large = [0u8; 8];
            r.read_exact(&mut large)?;
            size = u64::from_be_bytes(large);
            data += 8;
        } else if size == 0 {
            size = limit - at;
        }
        if size < data - at || at + size > limit {
            return Err(invalid("box runs past its parent"));
        }
        Ok(Some(Box_ { kind, data, end: at + size }))
    }

    fn find<R: Read + Seek>(r: &mut R, from: u64, limit: u64, kind: &[u8; 4]) -> io::Result<Option<Box_>> {
        r.seek(SeekFrom::Start(from))?;
        while let Some(b) = next_box(r, limit)? {
            if &b.kind == kind {
                r.seek(SeekFrom::Start(b.data))?;
                return Ok(Some(b));
            }
            r.seek(SeekFrom::Start(b.end))?;
        }
        Ok(None)
    }

    fn all<R: Read + Seek>(r: &mut R, from: u64, limit: u64, kind: &[u8; 4]) -> io::Result<Vec<Box_>> {
        let mut out = Vec::new();
        r.seek(SeekFrom::Start(from))?;
        while let Some(b) = next_box(r, limit)? {
            let end = b.end;
            if &b.kind == kind {
                out.push(b);
            }
            r.seek(SeekFrom::Start(end))?;
        }
        Ok(out)
    }

    fn u32_at(r: &mut impl Read) -> io::Result<u32> {
        let mut b = [0u8; 4];
        r.read_exact(&mut b)?;
        Ok(u32::from_be_bytes(b))
    }

    fn u64_at(r: &mut impl Read) -> io::Result<u64> {
        let mut b = [0u8; 8];
        r.read_exact(&mut b)?;
        Ok(u64::from_be_bytes(b))
    }

    /// Version and flags of a full box.
    fn full<R: Read>(r: &mut R) -> io::Result<u8> {
        Ok((u32_at(r)? >> 24) as u8)
    }

    pub fn sync_samples<R: Read + Seek>(r: &mut R) -> io::Result<Option<Vec<f64>>> {
        let file_end = r.seek(SeekFrom::End(0))?;
        let Some(moov) = find(r, 0, file_end, b"moov")? else { return Ok(None) };
        for trak in all(r, moov.data, moov.end, b"trak")? {
            let Some(mdia) = find(r, trak.data, trak.end, b"mdia")? else { continue };
            let Some(hdlr) = find(r, mdia.data, mdia.end, b"hdlr")? else { continue };
            let _ = hdlr;
            full(r)?;
            u32_at(r)?;
            let mut handler = [0u8; 4];
            r.read_exact(&mut handler)?;
            if &handler != b"vide" {
                continue;
            }
            let Some(_) = find(r, mdia.data, mdia.end, b"mdhd")? else { continue };
            let timescale = if full(r)? == 1 {
                u64_at(r)?;
                u64_at(r)?;
                u32_at(r)?
            } else {
                u32_at(r)?;
                u32_at(r)?;
                u32_at(r)?
            } as f64;
            if timescale <= 0.0 {
                return Err(invalid("timescale 0"));
            }
            // The edit list: where presentation starts in the track's media time.
            let mut media_start = 0i64;
            if let Some(edts) = find(r, trak.data, trak.end, b"edts")?
                && find(r, edts.data, edts.end, b"elst")?.is_some()
            {
                let version = full(r)?;
                let count = u32_at(r)?;
                for _ in 0..count {
                    let (_duration, time) = if version == 1 {
                        (u64_at(r)?, u64_at(r)? as i64)
                    } else {
                        (u32_at(r)? as u64, u32_at(r)? as i32 as i64)
                    };
                    u32_at(r)?;
                    if time >= 0 {
                        media_start = time;
                        break;
                    }
                }
            }
            let Some(minf) = find(r, mdia.data, mdia.end, b"minf")? else { continue };
            let Some(stbl) = find(r, minf.data, minf.end, b"stbl")? else { continue };
            // Decode times of every sample.
            let Some(_) = find(r, stbl.data, stbl.end, b"stts")? else { continue };
            full(r)?;
            let entries = u32_at(r)?;
            let mut decode = Vec::new();
            let mut t = 0u64;
            for _ in 0..entries {
                let count = u32_at(r)?;
                let delta = u32_at(r)? as u64;
                if decode.len() as u64 + count as u64 > 50_000_000 {
                    return Err(invalid("too many samples"));
                }
                for _ in 0..count {
                    decode.push(t);
                    t += delta;
                }
            }
            // Composition offsets, when there are B-frames.
            let mut offsets = vec![0i64; decode.len()];
            if find(r, stbl.data, stbl.end, b"ctts")?.is_some() {
                let version = full(r)?;
                let entries = u32_at(r)?;
                let mut i = 0usize;
                for _ in 0..entries {
                    let count = u32_at(r)?;
                    let raw = u32_at(r)?;
                    let offset = if version == 1 { raw as i32 as i64 } else { raw as i64 };
                    for _ in 0..count {
                        if let Some(slot) = offsets.get_mut(i) {
                            *slot = offset;
                        }
                        i += 1;
                    }
                }
            }
            let pts = |i: usize| (decode[i] as i64 + offsets[i] - media_start) as f64 / timescale;
            // No stss: every sample is a keyframe.
            let times = if find(r, stbl.data, stbl.end, b"stss")?.is_some() {
                full(r)?;
                let entries = u32_at(r)?;
                let mut times = Vec::with_capacity(entries as usize);
                for _ in 0..entries {
                    let number = u32_at(r)? as usize;
                    if number >= 1 && number <= decode.len() {
                        times.push(pts(number - 1));
                    }
                }
                times
            } else {
                (0..decode.len()).map(pts).collect()
            };
            return Ok(if times.is_empty() { None } else { Some(times) });
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyframe_times_survive_the_database() {
        let times = vec![0.0, 2.419, 5.005, 7421.333];
        assert_eq!(from_blob(&to_blob(&times)), times);
    }

    #[test]
    fn a_file_that_is_neither_mkv_nor_mp4_has_no_index_here() {
        let path = std::env::temp_dir().join(format!("ar-stream-kf-{}.ts", std::process::id()));
        std::fs::write(&path, [0x47u8; 188 * 4]).unwrap();
        assert_eq!(read_index(&path), None);
        let _ = std::fs::remove_file(&path);
    }
}
