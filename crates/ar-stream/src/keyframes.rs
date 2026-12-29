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

pub(crate) mod mkv {
    //! Just enough EBML to find TimestampScale, the first video track and the Cues.
    use std::collections::HashSet;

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
    const CUE_CLUSTER_POSITION: u32 = 0xF1;
    const CUE_RELATIVE_POSITION: u32 = 0xF0;
    const CLUSTER: u32 = 0x1F43_B675;
    const CLUSTER_TIME: u32 = 0xE7;
    const SIMPLE_BLOCK: u32 = 0xA3;
    const BLOCK_GROUP: u32 = 0xA0;
    const BLOCK: u32 = 0xA1;
    /// No keyframe is larger, and no head of a track.
    const LARGEST: u64 = 64 << 20;

    /// Where a keyframe is, as the Cues say it.
    #[derive(Debug, Clone)]
    pub struct Point {
        /// In seconds, and in the file's own steps.
        pub time: f64,
        steps: u64,
        cluster: Option<u64>,
        inside: Option<u64>,
    }

    pub struct Index {
        pub points: Vec<Point>,
        track: u64,
        /// The TrackEntry's content: the codec and what a decoder needs to begin.
        entry: (u64, u64),
        end: u64,
    }

    /// A size of all ones: the element runs to the end of its parent.
    const UNKNOWN: u64 = u64::MAX;
    const MAX_CHILDREN: usize = 500_000;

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
    fn children<R: Read + Seek>(r: &mut R, size: u64, limit: u64) -> io::Result<Vec<(u32, u64, u64)>> {
        let start = r.stream_position()?;
        let end = start.checked_add(size).ok_or_else(|| invalid("size overflow"))?;
        if end > limit {
            return Err(invalid("element runs past its parent"));
        }
        let mut out = Vec::new();
        while r.stream_position()? < end {
            if out.len() >= MAX_CHILDREN {
                return Err(invalid("too many child elements"));
            }
            let id = read_id(r)?;
            let len = read_size(r)?;
            let at = r.stream_position()?;
            if len == UNKNOWN {
                return Err(invalid("element of unknown size inside a known one"));
            }
            let next = at.checked_add(len).ok_or_else(|| invalid("size overflow"))?;
            if next > end {
                return Err(invalid("child runs past its parent"));
            }
            out.push((id, len, at));
            r.seek(SeekFrom::Start(next))?;
        }
        Ok(out)
    }

    fn read_seek_head<R: Read + Seek>(
        r: &mut R,
        size: u64,
        segment: u64,
        segment_end: u64,
        places: &mut Vec<(u32, u64)>,
    ) -> io::Result<()> {
        for (child, len, child_at) in children(r, size, segment_end)? {
            if child != SEEK {
                continue;
            }
            r.seek(SeekFrom::Start(child_at))?;
            let (mut target, mut position) = (None, None);
            let child_end = child_at.checked_add(len).ok_or_else(|| invalid("size overflow"))?;
            for (field, flen, fat) in children(r, len, child_end)? {
                r.seek(SeekFrom::Start(fat))?;
                match field {
                    SEEK_ID => target = Some(read_uint(r, flen)? as u32),
                    SEEK_POSITION => position = Some(read_uint(r, flen)?),
                    _ => {}
                }
            }
            if let (Some(target), Some(position)) = (target, position)
                && let Some(abs) = segment.checked_add(position)
                && abs < segment_end
            {
                places.push((target, abs));
            }
        }
        Ok(())
    }

    /// The Cue times of the first video track, in seconds.
    pub fn cues<R: Read + Seek>(r: &mut R) -> io::Result<Option<Vec<f64>>> {
        Ok(index(r)?.map(|i| i.points.into_iter().map(|p| p.time).collect()))
    }

    impl Index {
        /// What the file says of the track, as it stands there, and the number of the track.
        pub fn head<R: Read + Seek>(&self, r: &mut R) -> io::Result<(u64, Vec<u8>)> {
            if self.entry.1 > LARGEST {
                return Err(invalid("the head of the track is too large"));
            }
            r.seek(SeekFrom::Start(self.entry.0))?;
            let mut entry = vec![0; self.entry.1 as usize];
            r.read_exact(&mut entry)?;
            Ok((self.track, entry))
        }

        /// The picture at a point, as it lies in the file. None when it is not where the Cues say.
        pub fn picture<R: Read + Seek>(&self, r: &mut R, point: &Point) -> io::Result<Option<Vec<u8>>> {
            let Some(cluster) = point.cluster.filter(|at| *at < self.end) else { return Ok(None) };
            r.seek(SeekFrom::Start(cluster))?;
            if read_id(r)? != CLUSTER {
                return Ok(None);
            }
            let size = read_size(r)?;
            let data = r.stream_position()?;
            let end = if size == UNKNOWN { self.end } else { data.saturating_add(size).min(self.end) };
            // The cluster's own time is its first child or near it.
            let mut began = None;
            let mut seen = 0;
            while r.stream_position()? < end && seen < 100_000 {
                seen += 1;
                let id = read_id(r)?;
                let len = read_size(r)?;
                let at = r.stream_position()?;
                if len == UNKNOWN || id == CLUSTER || at.saturating_add(len) > end {
                    return Ok(None);
                }
                match id {
                    CLUSTER_TIME => {
                        began = Some(read_uint(r, len)?);
                        if let Some(inside) =
                            point.inside.map(|i| data.saturating_add(i)).filter(|i| *i > at && *i < end)
                        {
                            r.seek(SeekFrom::Start(inside))?;
                            continue;
                        }
                    }
                    SIMPLE_BLOCK => {
                        if let Some(picture) = self.block(r, len, began, point)? {
                            return Ok(Some(picture));
                        }
                    }
                    BLOCK_GROUP => {
                        for (child, clen, cat) in children(r, len, end)? {
                            if child == BLOCK {
                                r.seek(SeekFrom::Start(cat))?;
                                if let Some(picture) = self.block(r, clen, began, point)? {
                                    return Ok(Some(picture));
                                }
                            }
                        }
                    }
                    _ => {}
                }
                r.seek(SeekFrom::Start(at.saturating_add(len)))?;
            }
            Ok(None)
        }

        /// The content of a block when it is the one at this point: of this track and time, and one frame.
        fn block<R: Read + Seek>(
            &self,
            r: &mut R,
            len: u64,
            began: Option<u64>,
            point: &Point,
        ) -> io::Result<Option<Vec<u8>>> {
            let start = r.stream_position()?;
            let track = read_size(r)?;
            let mut head = [0u8; 3];
            r.read_exact(&mut head)?;
            let time = began.map(|b| b as i64 + i16::from_be_bytes([head[0], head[1]]) as i64);
            let one_frame = head[2] & 0x06 == 0;
            let left = len.saturating_sub(r.stream_position()? - start);
            if track != self.track || time != Some(point.steps as i64) || !one_frame || left == 0 || left > LARGEST {
                return Ok(None);
            }
            let mut picture = vec![0; left as usize];
            r.read_exact(&mut picture)?;
            Ok(Some(picture))
        }
    }

    /// The Cues of the first video track.
    pub fn index<R: Read + Seek>(r: &mut R) -> io::Result<Option<Index>> {
        // The EBML header, then the Segment.
        let id = read_id(r)?;
        let size = read_size(r)?;
        if id != 0x1A45_DFA3 || size == UNKNOWN {
            return Err(invalid("not EBML"));
        }
        let header_data = r.stream_position()?;
        let after_header = header_data.checked_add(size).ok_or_else(|| invalid("header overflow"))?;
        let file_end = r.seek(SeekFrom::End(0))?;
        if after_header > file_end {
            return Err(invalid("header runs past file"));
        }
        r.seek(SeekFrom::Start(after_header))?;
        if read_id(r)? != SEGMENT {
            return Err(invalid("no Segment"));
        }
        let segment_size = read_size(r)?;
        let segment = r.stream_position()?;
        let segment_end =
            if segment_size == UNKNOWN { file_end } else { segment.saturating_add(segment_size).min(file_end) };

        // Top-level elements, up to the first Cluster; the SeekHead says where the rest are.
        let mut places: Vec<(u32, u64)> = Vec::new();
        let mut visited_seek_heads: HashSet<u64> = HashSet::new();
        r.seek(SeekFrom::Start(segment))?;
        while r.stream_position()? < segment_end {
            let at = r.stream_position()?;
            let id = read_id(r)?;
            let size = read_size(r)?;
            let data = r.stream_position()?;
            if id == CLUSTER || size == UNKNOWN {
                break;
            }
            let Some(next) = data.checked_add(size) else { break };
            if next <= at || next > segment_end {
                break;
            }
            places.push((id, at));
            if id == SEEK_HEAD && visited_seek_heads.insert(at) {
                read_seek_head(r, size, segment, segment_end, &mut places)?;
            }
            r.seek(SeekFrom::Start(next))?;
        }

        // Follow chained secondary SeekHead elements (up to 8 total) so Cues referenced by a
        // trailing SeekHead are discovered without scanning Clusters.
        while visited_seek_heads.len() < 8 {
            let next_sh = places
                .iter()
                .find_map(|&(id, at)| (id == SEEK_HEAD && !visited_seek_heads.contains(&at)).then_some(at));
            let Some(at) = next_sh else { break };
            visited_seek_heads.insert(at);
            if at >= segment_end || r.seek(SeekFrom::Start(at)).is_err() {
                continue;
            }
            if read_id(r).ok() != Some(SEEK_HEAD) {
                continue;
            }
            let Ok(size) = read_size(r) else { continue };
            if size == UNKNOWN {
                continue;
            }
            let Ok(data) = r.stream_position() else { continue };
            if data.checked_add(size).is_some_and(|end| end <= segment_end) {
                let _ = read_seek_head(r, size, segment, segment_end, &mut places);
            }
        }

        let element = |r: &mut R, wanted: u32| -> io::Result<Option<u64>> {
            let Some(&(_, at)) = places.iter().find(|(id, _)| *id == wanted) else { return Ok(None) };
            if at >= segment_end {
                return Ok(None);
            }
            r.seek(SeekFrom::Start(at))?;
            if read_id(r)? != wanted {
                return Ok(None);
            }
            let size = read_size(r)?;
            if size == UNKNOWN {
                return Ok(None);
            }
            let data = r.stream_position()?;
            if data.checked_add(size).is_none_or(|end| end > segment_end) {
                return Ok(None);
            }
            Ok(Some(size))
        };

        let mut scale = 1_000_000u64;
        if let Some(size) = element(r, INFO)? {
            for (id, len, at) in children(r, size, segment_end)? {
                if id == TIMESTAMP_SCALE {
                    r.seek(SeekFrom::Start(at))?;
                    scale = read_uint(r, len)?;
                }
            }
        }
        if scale == 0 {
            return Err(invalid("timestamp scale 0"));
        }
        let mut video_track = None;
        let mut entry = (0, 0);
        if let Some(size) = element(r, TRACKS)? {
            for (id, len, at) in children(r, size, segment_end)? {
                if id != TRACK_ENTRY || video_track.is_some() {
                    continue;
                }
                r.seek(SeekFrom::Start(at))?;
                let entry_end = at.checked_add(len).ok_or_else(|| invalid("size overflow"))?;
                let (mut number, mut kind) = (None, None);
                for (field, flen, fat) in children(r, len, entry_end)? {
                    r.seek(SeekFrom::Start(fat))?;
                    match field {
                        TRACK_NUMBER => number = Some(read_uint(r, flen)?),
                        TRACK_TYPE => kind = Some(read_uint(r, flen)?),
                        _ => {}
                    }
                }
                if kind == Some(1) {
                    video_track = number;
                    entry = (at, len);
                }
            }
        }
        let Some(video_track) = video_track else { return Ok(None) };
        let Some(size) = element(r, CUES)? else { return Ok(None) };
        let mut points = Vec::new();
        for (id, len, at) in children(r, size, segment_end)? {
            if id != CUE_POINT {
                continue;
            }
            r.seek(SeekFrom::Start(at))?;
            let point_end = at.checked_add(len).ok_or_else(|| invalid("size overflow"))?;
            let mut time = None;
            let mut for_video = false;
            let (mut cluster, mut inside) = (None, None);
            for (field, flen, fat) in children(r, len, point_end)? {
                r.seek(SeekFrom::Start(fat))?;
                match field {
                    CUE_TIME => time = Some(read_uint(r, flen)?),
                    CUE_TRACK_POSITIONS => {
                        let pos_end = fat.checked_add(flen).ok_or_else(|| invalid("size overflow"))?;
                        let (mut this, mut at, mut within) = (false, None, None);
                        for (pos, plen, pat) in children(r, flen, pos_end)? {
                            r.seek(SeekFrom::Start(pat))?;
                            match pos {
                                CUE_TRACK => this = read_uint(r, plen)? == video_track,
                                CUE_CLUSTER_POSITION => at = segment.checked_add(read_uint(r, plen)?),
                                CUE_RELATIVE_POSITION => within = Some(read_uint(r, plen)?),
                                _ => {}
                            }
                        }
                        if this {
                            for_video = true;
                            (cluster, inside) = (at, within);
                        }
                    }
                    _ => {}
                }
            }
            if let (Some(time), true) = (time, for_video) {
                points.push(Point { time: time as f64 * scale as f64 / 1e9, steps: time, cluster, inside });
            }
        }
        Ok((!points.is_empty()).then_some(Index { points, track: video_track, entry, end: segment_end }))
    }
}

pub(crate) mod mp4 {
    //! The sync samples of the first video track, from its sample tables (stss, stts, ctts) and
    //! its edit list, the way ffmpeg turns them into presentation times.
    use super::*;

    const MAX_TABLE_RUNS: usize = 2_000_000;
    const MAX_TOTAL_SAMPLES: u64 = 50_000_000;
    const MAX_SYNC_SAMPLES: usize = 2_000_000;

    /// The keyframes of the first video track: when each is shown, and which sample it is.
    pub struct Index {
        pub times: Vec<f64>,
        samples: Vec<u64>,
        total: u64,
        table: (u64, u64),
    }

    /// The codec of a track: the name of its sample entry, the size of the picture, and the box a decoder
    /// needs to begin (avcC, hvcC, av1C).
    pub struct Head {
        pub name: [u8; 4],
        pub width: u16,
        pub height: u16,
        pub setup: Vec<u8>,
    }

    impl Index {
        pub fn head<R: Read + Seek>(&self, r: &mut R) -> io::Result<Option<Head>> {
            let Some(stsd) = find(r, self.table.0, self.table.1, b"stsd")? else { return Ok(None) };
            r.seek(SeekFrom::Start(stsd.data + 8))?;
            let Some(entry) = next_box(r, stsd.end)? else { return Ok(None) };
            // A visual sample entry: 24 bytes, the size, 50 more, then its boxes.
            if entry.end - entry.data < 78 {
                return Ok(None);
            }
            r.seek(SeekFrom::Start(entry.data + 24))?;
            let size = u32_at(r)?;
            let mut setup = Vec::new();
            for kind in [b"avcC", b"hvcC", b"av1C"] {
                if let Some(b) = find(r, entry.data + 78, entry.end, kind)? {
                    if b.end - b.data > 1 << 20 {
                        return Ok(None);
                    }
                    setup = vec![0; (b.end - b.data) as usize];
                    r.read_exact(&mut setup)?;
                    break;
                }
            }
            Ok(Some(Head { name: entry.kind, width: (size >> 16) as u16, height: size as u16, setup }))
        }

        /// Where the keyframes with these numbers (places in `times`) lie in the file: offset and length.
        pub fn places<R: Read + Seek>(&self, r: &mut R, wanted: &[usize]) -> io::Result<Option<Vec<(u64, u64)>>> {
            let (from, to) = self.table;
            let Some(stsz) = find(r, from, to, b"stsz")? else { return Ok(None) };
            full(r)?;
            let same = u32_at(r)?;
            let count = u32_at(r)? as u64;
            if count < self.total || (same == 0 && count > stsz.end.saturating_sub(r.stream_position()?) / 4) {
                return Err(invalid("stsz runs past box"));
            }
            let sizes: Vec<u32> = if same == 0 { u32s(r, count)? } else { Vec::new() };
            let size = |sample: u64| if same == 0 { sizes[sample as usize] as u64 } else { same as u64 };

            let mut chunks: Vec<u64> = Vec::new();
            for (kind, wide) in [(b"stco", false), (b"co64", true)] {
                let Some(b) = find(r, from, to, kind)? else { continue };
                full(r)?;
                let count = u32_at(r)? as u64;
                if count > b.end.saturating_sub(r.stream_position()?) / if wide { 8 } else { 4 } {
                    return Err(invalid("chunk offsets run past box"));
                }
                if wide {
                    let raw = u32s(r, count * 2)?;
                    chunks = raw.as_chunks::<2>().0.iter().map(|[a, b]| (*a as u64) << 32 | *b as u64).collect();
                } else {
                    chunks = u32s(r, count)?.into_iter().map(u64::from).collect();
                }
                break;
            }
            let Some(stsc) = find(r, from, to, b"stsc")? else { return Ok(None) };
            full(r)?;
            let count = u32_at(r)? as u64;
            if count > stsc.end.saturating_sub(r.stream_position()?) / 12 {
                return Err(invalid("stsc runs past box"));
            }
            let runs = u32s(r, count * 3)?;
            let runs = runs.as_chunks::<3>().0;

            // Through the chunks once, with the wanted samples in their order.
            let mut order: Vec<usize> = (0..wanted.len()).collect();
            order.sort_by_key(|n| self.samples.get(wanted[*n]).copied().unwrap_or(u64::MAX));
            let mut out = vec![(0, 0); wanted.len()];
            let mut next = 0;
            let mut sample = 0u64;
            for (n, [first, each, _]) in runs.iter().enumerate() {
                let until = runs.get(n + 1).map_or(chunks.len() as u64 + 1, |r| r[0] as u64);
                for chunk in (*first).max(1) as u64..until {
                    let Some(mut at) = chunks.get(chunk as usize - 1).copied() else { break };
                    let after = (sample + *each as u64).min(self.total);
                    while next < order.len() {
                        let Some(&which) = self.samples.get(wanted[order[next]]) else { return Ok(None) };
                        if which >= after {
                            break;
                        }
                        while sample < which {
                            at += size(sample);
                            sample += 1;
                        }
                        out[order[next]] = (at, size(which));
                        next += 1;
                    }
                    if next == order.len() {
                        return Ok(Some(out));
                    }
                    sample = after;
                }
            }
            Ok(None)
        }
    }

    struct Box_ {
        kind: [u8; 4],
        data: u64,
        end: u64,
    }

    fn next_box<R: Read + Seek>(r: &mut R, limit: u64) -> io::Result<Option<Box_>> {
        let at = r.stream_position()?;
        if limit < 8 || at > limit - 8 {
            return Ok(None);
        }
        let mut head = [0u8; 8];
        r.read_exact(&mut head)?;
        let mut size = u32::from_be_bytes(head[..4].try_into().expect("4")) as u64;
        let kind: [u8; 4] = head[4..].try_into().expect("4");
        let mut header_len = 8u64;
        if size == 1 {
            if limit < 16 || at > limit - 16 {
                return Err(invalid("box header runs past its parent"));
            }
            let mut large = [0u8; 8];
            r.read_exact(&mut large)?;
            size = u64::from_be_bytes(large);
            header_len = 16;
        } else if size == 0 {
            size = limit - at;
        }
        let data = at.checked_add(header_len).ok_or_else(|| invalid("box offset overflow"))?;
        let end = at.checked_add(size).ok_or_else(|| invalid("box size overflow"))?;
        if size < header_len || end <= at || end > limit {
            return Err(invalid("box runs past its parent"));
        }
        Ok(Some(Box_ { kind, data, end }))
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

    fn u32s<R: Read>(r: &mut R, count: u64) -> io::Result<Vec<u32>> {
        if count > MAX_TOTAL_SAMPLES {
            return Err(invalid("too long a table"));
        }
        let mut raw = vec![0; count as usize * 4];
        r.read_exact(&mut raw)?;
        Ok(raw.as_chunks::<4>().0.iter().map(|b| u32::from_be_bytes(*b)).collect())
    }

    /// Version and flags of a full box.
    fn full<R: Read>(r: &mut R) -> io::Result<u8> {
        Ok((u32_at(r)? >> 24) as u8)
    }

    fn is_cover_art_codec<R: Read + Seek>(r: &mut R, stbl: &Box_) -> io::Result<bool> {
        let Some(stsd) = find(r, stbl.data, stbl.end, b"stsd")? else { return Ok(false) };
        if stsd.end.saturating_sub(stsd.data) < 16 {
            return Ok(false);
        }
        full(r)?;
        let count = u32_at(r)?;
        if count == 0 {
            return Ok(false);
        }
        let Some(entry) = next_box(r, stsd.end)? else { return Ok(false) };
        Ok(matches!(&entry.kind, b"jpeg" | b"png " | b"mjp2" | b"gif "))
    }

    pub fn sync_samples<R: Read + Seek>(r: &mut R) -> io::Result<Option<Vec<f64>>> {
        Ok(index(r)?.map(|i| i.times))
    }

    pub fn index<R: Read + Seek>(r: &mut R) -> io::Result<Option<Index>> {
        let file_end = r.seek(SeekFrom::End(0))?;
        let Some(moov) = find(r, 0, file_end, b"moov")? else { return Ok(None) };
        let movie_timescale = if find(r, moov.data, moov.end, b"mvhd")?.is_some() {
            let ts = if full(r)? == 1 {
                u64_at(r)?;
                u64_at(r)?;
                u32_at(r)?
            } else {
                u32_at(r)?;
                u32_at(r)?;
                u32_at(r)?
            };
            ts as f64
        } else {
            0.0
        };

        let mut fallback_single: Option<Index> = None;
        for trak in all(r, moov.data, moov.end, b"trak")? {
            let Some(mdia) = find(r, trak.data, trak.end, b"mdia")? else { continue };
            let Some(_) = find(r, mdia.data, mdia.end, b"hdlr")? else { continue };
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
            // The edit list: empty dwell entries (time == -1) in movie timescale delay presentation,
            // and the first media edit says where presentation starts in the track's media time.
            let mut media_start = 0i64;
            let mut empty_dwell = 0.0f64;
            if let Some(edts) = find(r, trak.data, trak.end, b"edts")?
                && let Some(elst) = find(r, edts.data, edts.end, b"elst")?
            {
                let version = full(r)?;
                let count = u32_at(r)?;
                let entry_bytes = if version == 1 { 20u64 } else { 12u64 };
                let pos = r.stream_position()?;
                if (count as u64) > elst.end.saturating_sub(pos) / entry_bytes {
                    return Err(invalid("elst runs past box"));
                }
                for _ in 0..count {
                    let (duration, time) = if version == 1 {
                        (u64_at(r)?, u64_at(r)? as i64)
                    } else {
                        (u32_at(r)? as u64, u32_at(r)? as i32 as i64)
                    };
                    u32_at(r)?;
                    if time == -1 {
                        if movie_timescale > 0.0 {
                            empty_dwell += duration as f64 / movie_timescale;
                        }
                    } else if time >= 0 {
                        media_start = time;
                        break;
                    }
                }
            }
            let Some(minf) = find(r, mdia.data, mdia.end, b"minf")? else { continue };
            let Some(stbl) = find(r, minf.data, minf.end, b"stbl")? else { continue };
            let cover_art = is_cover_art_codec(r, &stbl)?;

            // Run-length decode times from stts without expanding per-sample vectors.
            let Some(stts) = find(r, stbl.data, stbl.end, b"stts")? else { continue };
            full(r)?;
            let stts_entries = u32_at(r)?;
            let stts_pos = r.stream_position()?;
            if (stts_entries as u64) > stts.end.saturating_sub(stts_pos) / 8 || stts_entries as usize > MAX_TABLE_RUNS {
                return Err(invalid("stts runs past box"));
            }
            let mut stts_runs: Vec<(u32, u64)> = Vec::with_capacity(stts_entries as usize);
            let mut total_samples = 0u64;
            for _ in 0..stts_entries {
                let count = u32_at(r)?;
                let delta = u32_at(r)? as u64;
                total_samples = total_samples.checked_add(count as u64).ok_or_else(|| invalid("sample overflow"))?;
                if total_samples > MAX_TOTAL_SAMPLES {
                    return Err(invalid("too many samples"));
                }
                if count > 0 {
                    stts_runs.push((count, delta));
                }
            }
            if total_samples == 0 || (cover_art && total_samples <= 1) {
                continue;
            }

            // Run-length composition offsets from ctts, when there are B-frames.
            let mut ctts_runs: Vec<(u32, i64)> = Vec::new();
            if let Some(ctts) = find(r, stbl.data, stbl.end, b"ctts")? {
                let version = full(r)?;
                let ctts_entries = u32_at(r)?;
                let ctts_pos = r.stream_position()?;
                if (ctts_entries as u64) > ctts.end.saturating_sub(ctts_pos) / 8
                    || ctts_entries as usize > MAX_TABLE_RUNS
                {
                    return Err(invalid("ctts runs past box"));
                }
                ctts_runs.reserve(ctts_entries as usize);
                for _ in 0..ctts_entries {
                    let count = u32_at(r)?;
                    let raw = u32_at(r)?;
                    let offset = if version == 1 { raw as i32 as i64 } else { raw as i64 };
                    if count > 0 {
                        ctts_runs.push((count, offset));
                    }
                }
            }

            let mut stts_i = 0usize;
            let mut stts_base_sample = 0u64;
            let mut stts_base_dts = 0i128;
            let mut ctts_i = 0usize;
            let mut ctts_base_sample = 0u64;
            let mut pts_at = |sample: u64| -> f64 {
                while stts_i < stts_runs.len() && sample >= stts_base_sample + stts_runs[stts_i].0 as u64 {
                    stts_base_dts += stts_runs[stts_i].0 as i128 * stts_runs[stts_i].1 as i128;
                    stts_base_sample += stts_runs[stts_i].0 as u64;
                    stts_i += 1;
                }
                let delta = stts_runs.get(stts_i).map_or(0, |r| r.1 as i128);
                let dts = stts_base_dts + (sample - stts_base_sample) as i128 * delta;

                while ctts_i < ctts_runs.len() && sample >= ctts_base_sample + ctts_runs[ctts_i].0 as u64 {
                    ctts_base_sample += ctts_runs[ctts_i].0 as u64;
                    ctts_i += 1;
                }
                let cts = ctts_runs.get(ctts_i).map_or(0, |r| r.1 as i128);
                (dts + cts - media_start as i128) as f64 / timescale + empty_dwell
            };

            // No stss: every sample is a keyframe.
            let samples: Vec<u64> = if let Some(stss) = find(r, stbl.data, stbl.end, b"stss")? {
                full(r)?;
                let entries = u32_at(r)?;
                let stss_pos = r.stream_position()?;
                if (entries as u64) > stss.end.saturating_sub(stss_pos) / 4 || entries as usize > MAX_SYNC_SAMPLES {
                    return Err(invalid("stss runs past box"));
                }
                let mut sync_indices = Vec::with_capacity(entries as usize);
                for _ in 0..entries {
                    let number = u32_at(r)? as u64;
                    if number >= 1 && number <= total_samples {
                        sync_indices.push(number - 1);
                    }
                }
                sync_indices.sort_unstable();
                sync_indices.dedup();
                sync_indices
            } else {
                if total_samples > MAX_SYNC_SAMPLES as u64 {
                    return Err(invalid("too many sync samples"));
                }
                (0..total_samples).collect()
            };
            if samples.is_empty() {
                continue;
            }
            let times = samples.iter().copied().map(&mut pts_at).collect();
            let found = Index { times, samples, total: total_samples, table: (stbl.data, stbl.end) };
            if total_samples <= 1 {
                if fallback_single.is_none() {
                    fallback_single = Some(found);
                }
                continue;
            }
            return Ok(Some(found));
        }
        Ok(fallback_single)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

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

    #[test]
    fn crafted_mp4_oversized_stss_and_wrapped_box_are_rejected_without_oom_or_loop() {
        // 1) A box with 64-bit size wrapping back to offset 0 must fail immediately, not loop.
        let mut wrapped = Vec::new();
        wrapped.extend_from_slice(&8u32.to_be_bytes());
        wrapped.extend_from_slice(b"free");
        wrapped.extend_from_slice(&1u32.to_be_bytes());
        wrapped.extend_from_slice(b"moov");
        wrapped.extend_from_slice(&(u64::MAX - 7).to_be_bytes());
        let mut cur = Cursor::new(wrapped);
        assert!(mp4::sync_samples(&mut cur).is_err());

        // 2) An stss claiming u32::MAX entries inside a tiny box must fail before allocating.
        fn mp4_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
            let mut out = ((body.len() + 8) as u32).to_be_bytes().to_vec();
            out.extend_from_slice(kind);
            out.extend_from_slice(body);
            out
        }
        let hdlr = mp4_box(b"hdlr", &[0, 0, 0, 0, 0, 0, 0, 0, b'v', b'i', b'd', b'e']);
        let mut mdhd_body = vec![0u8; 12];
        mdhd_body.extend_from_slice(&1000u32.to_be_bytes());
        let mdhd = mp4_box(b"mdhd", &mdhd_body);
        let mut stts_body = vec![0, 0, 0, 0];
        stts_body.extend_from_slice(&1u32.to_be_bytes());
        stts_body.extend_from_slice(&10u32.to_be_bytes());
        stts_body.extend_from_slice(&40u32.to_be_bytes());
        let stts = mp4_box(b"stts", &stts_body);
        let mut stss_body = vec![0, 0, 0, 0];
        stss_body.extend_from_slice(&u32::MAX.to_be_bytes());
        let stss = mp4_box(b"stss", &stss_body);
        let stbl = mp4_box(b"stbl", &[stts, stss].concat());
        let minf = mp4_box(b"minf", &stbl);
        let mdia = mp4_box(b"mdia", &[hdlr, mdhd, minf].concat());
        let trak = mp4_box(b"trak", &mdia);
        let moov = mp4_box(b"moov", &trak);
        let mut cur = Cursor::new(moov);
        assert!(mp4::sync_samples(&mut cur).is_err());
    }
}
