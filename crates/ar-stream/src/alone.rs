//! A keyframe of H.264 that stands alone. In films with open groups of pictures (most Blu-rays) a keyframe
//! still counts its place from an earlier one, and a decoder that gets nothing but keyframes mixes up their
//! order or drops them. Here such a picture gets the head of one that begins anew (IDR); the picture itself
//! stays as it is. What is not a plain picture (two fields, slice groups) is left alone.

/// What of the film's setup (avcC) says how the head of a slice is written.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Setup {
    /// Bytes that say the length of each unit.
    pub length: usize,
    sps: Vec<Sps>,
    pps: Vec<Pps>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Sps {
    id: u32,
    separate_planes: bool,
    frame_num_bits: u32,
    /// How the order is told: 0 by a number, 1 by differences, 2 not at all.
    order: u32,
    order_bits: u32,
    no_differences: bool,
    frames_only: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Pps {
    id: u32,
    sps: u32,
    cabac: bool,
    bottom_order: bool,
    deblocking: bool,
    redundant: bool,
}

struct Bits<'a> {
    data: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    fn bit(&mut self) -> Option<u32> {
        let byte = *self.data.get(self.at / 8)?;
        let bit = byte >> (7 - self.at % 8) & 1;
        self.at += 1;
        Some(bit as u32)
    }

    fn bits(&mut self, count: u32) -> Option<u32> {
        (0..count).try_fold(0u32, |n, _| Some(n << 1 | self.bit()?))
    }

    fn flag(&mut self) -> Option<bool> {
        Some(self.bit()? == 1)
    }

    /// A number written as so many zeros, a one, and as many bits as there were zeros.
    fn number(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.bit()? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        Some((1u32 << zeros) - 1 + self.bits(zeros)?)
    }
}

#[derive(Default)]
struct Written {
    data: Vec<u8>,
    used: usize,
}

impl Written {
    fn bit(&mut self, bit: u32) {
        if self.used.is_multiple_of(8) {
            self.data.push(0);
        }
        if let Some(last) = self.data.last_mut() {
            *last |= (bit as u8 & 1) << (7 - self.used % 8);
        }
        self.used += 1;
    }

    fn bits(&mut self, value: u32, count: u32) {
        (0..count).rev().for_each(|n| self.bit(value >> n));
    }

    fn number(&mut self, value: u32) {
        let long = 32 - (value + 1).leading_zeros();
        self.bits(0, long - 1);
        self.bits(value + 1, long);
    }

    /// The bits between two places, as they are.
    fn copy(&mut self, from: &[u8], range: std::ops::Range<usize>) {
        let mut bits = Bits { data: from, at: range.start };
        while bits.at < range.end {
            let Some(bit) = bits.bit() else { return };
            self.bit(bit);
        }
    }
}

/// The content of a unit without the bytes that keep it from looking like the start of one.
fn plain(unit: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(unit.len());
    let mut zeros = 0;
    for &b in unit {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        out.push(b);
    }
    out
}

fn guarded(plain: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(plain.len() + plain.len() / 64);
    let mut zeros = 0;
    for &b in plain {
        if zeros >= 2 && b <= 3 {
            out.push(3);
            zeros = 0;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        out.push(b);
    }
    out
}

fn sps_of(unit: &[u8]) -> Option<Sps> {
    let data = plain(unit.get(1..)?);
    let mut b = Bits { data: &data, at: 0 };
    let profile = b.bits(8)?;
    b.bits(16)?;
    let mut out = Sps { id: b.number()?, ..Default::default() };
    if matches!(profile, 100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135) {
        let chroma = b.number()?;
        out.separate_planes = chroma == 3 && b.flag()?;
        b.number()?;
        b.number()?;
        b.bit()?;
        if b.flag()? {
            for list in 0..if chroma == 3 { 12 } else { 8 } {
                if b.flag()? {
                    let (mut last, mut next) = (8i64, 8i64);
                    for _ in 0..if list < 6 { 16 } else { 64 } {
                        if next != 0 {
                            let n = b.number()? as i64;
                            let change = if n % 2 == 1 { (n + 1) / 2 } else { -n / 2 };
                            next = (last + change + 256) % 256;
                        }
                        last = if next == 0 { last } else { next };
                    }
                }
            }
        }
    }
    out.frame_num_bits = b.number()?.checked_add(4)?;
    out.order = b.number()?;
    if out.order == 0 {
        out.order_bits = b.number()?.checked_add(4)?;
    } else if out.order == 1 {
        out.no_differences = b.flag()?;
        b.number()?;
        b.number()?;
        for _ in 0..b.number()?.min(255) {
            b.number()?;
        }
    }
    b.number()?;
    b.bit()?;
    b.number()?;
    b.number()?;
    out.frames_only = b.flag()?;
    (out.frame_num_bits <= 16 && out.order_bits <= 16).then_some(out)
}

fn pps_of(unit: &[u8]) -> Option<Pps> {
    let data = plain(unit.get(1..)?);
    let mut b = Bits { data: &data, at: 0 };
    let mut out = Pps { id: b.number()?, sps: b.number()?, ..Default::default() };
    out.cabac = b.flag()?;
    out.bottom_order = b.flag()?;
    // Slice groups: nobody uses them.
    if b.number()? != 0 {
        return None;
    }
    b.number()?;
    b.number()?;
    b.bits(3)?;
    b.number()?;
    b.number()?;
    b.number()?;
    out.deblocking = b.flag()?;
    b.bit()?;
    out.redundant = b.flag()?;
    Some(out)
}

impl Setup {
    /// From the film's own avcC.
    pub fn read(avcc: &[u8]) -> Option<Self> {
        let mut out = Setup { length: (avcc.get(4)? & 3) as usize + 1, ..Default::default() };
        let mut rest = avcc.get(6..)?;
        let mut take = |count: u8, rest: &mut &[u8]| -> Option<()> {
            for _ in 0..count {
                let (long, after) = rest.split_first_chunk::<2>()?;
                let (unit, after) = after.split_at_checked(u16::from_be_bytes(*long) as usize)?;
                out.learn(unit);
                *rest = after;
            }
            Some(())
        };
        take(avcc[5] & 31, &mut rest)?;
        let (&pps, mut rest) = rest.split_first()?;
        take(pps, &mut rest)?;
        (!out.sps.is_empty() && !out.pps.is_empty()).then_some(out)
    }

    fn learn(&mut self, unit: &[u8]) {
        match unit.first().map(|b| b & 31) {
            Some(7) => {
                if let Some(new) = sps_of(unit) {
                    self.sps.retain(|s| s.id != new.id);
                    self.sps.push(new);
                }
            }
            Some(8) => {
                if let Some(new) = pps_of(unit) {
                    self.pps.retain(|p| p.id != new.id);
                    self.pps.push(new);
                }
            }
            _ => {}
        }
    }

    /// The picture with heads that begin anew. As it was when it does so already, or cannot. `turn` differs
    /// from one picture to the next.
    pub fn alone(&mut self, picture: Vec<u8>, turn: u32) -> Vec<u8> {
        self.rewritten(&picture, turn & 1).unwrap_or(picture)
    }

    fn rewritten(&mut self, picture: &[u8], turn: u32) -> Option<Vec<u8>> {
        let mut out = Vec::with_capacity(picture.len() + 64);
        let mut rest = picture;
        let mut changed = false;
        while !rest.is_empty() {
            let (long, after) = rest.split_at_checked(self.length)?;
            let long = long.iter().fold(0usize, |n, b| n << 8 | *b as usize);
            let (unit, after) = after.split_at_checked(long)?;
            rest = after;
            self.learn(unit);
            let kind = unit.first()? & 31;
            // The end of a sequence or of the stream, and what fills up.
            if matches!(kind, 5 | 10 | 11 | 12) {
                if kind == 5 {
                    return None;
                }
                continue;
            }
            let new = if kind == 1 { Some(self.slice(unit, turn)?) } else { None };
            changed |= new.is_some();
            let unit = new.as_deref().unwrap_or(unit);
            let bytes = (unit.len() as u32).to_be_bytes();
            if self.length < 4 && unit.len() >> (8 * self.length) != 0 {
                return None;
            }
            out.extend(&bytes[4 - self.length..]);
            out.extend(unit);
        }
        changed.then_some(out)
    }

    fn slice(&self, unit: &[u8], turn: u32) -> Option<Vec<u8>> {
        let data = plain(unit.get(1..)?);
        let mut b = Bits { data: &data, at: 0 };
        let (first, kind, pps_id) = (b.number()?, b.number()?, b.number()?);
        if kind % 5 != 2 {
            return None;
        }
        let pps = self.pps.iter().find(|p| p.id == pps_id)?;
        let sps = self.sps.iter().find(|s| s.id == pps.sps)?;
        let mut w = Written::default();
        [first, kind, pps_id].into_iter().for_each(|n| w.number(n));
        if sps.separate_planes {
            w.bits(b.bits(2)?, 2);
        }
        b.bits(sps.frame_num_bits)?;
        w.bits(0, sps.frame_num_bits);
        if !sps.frames_only {
            if b.flag()? {
                return None;
            }
            w.bit(0);
        }
        w.number(turn);
        if sps.order == 0 {
            b.bits(sps.order_bits)?;
            w.bits(0, sps.order_bits);
        }
        let from = b.at;
        if sps.order == 0 && pps.bottom_order {
            b.number()?;
        }
        if sps.order == 1 && !sps.no_differences {
            b.number()?;
            if pps.bottom_order {
                b.number()?;
            }
        }
        if pps.redundant {
            b.number()?;
        }
        w.copy(&data, from..b.at);
        if unit[0] >> 5 & 3 != 0 && b.flag()? {
            // Which earlier pictures are kept: none are there.
            loop {
                match b.number()? {
                    0 => break,
                    3 => {
                        b.number()?;
                        b.number()?;
                    }
                    1 | 2 | 4 | 6 => {
                        b.number()?;
                    }
                    5 => {}
                    _ => return None,
                }
            }
        }
        w.bits(0, 2);
        let from = b.at;
        b.number()?;
        if pps.deblocking && b.number()? != 1 {
            b.number()?;
            b.number()?;
        }
        if pps.cabac {
            w.copy(&data, from..b.at);
            while !w.used.is_multiple_of(8) {
                w.bit(1);
            }
            w.data.extend(data.get(b.at.div_ceil(8)..)?);
        } else {
            // To the last bit that is set, which ends the slice.
            let last = data.iter().rposition(|b| *b != 0)?;
            w.copy(&data, from..last * 8 + 8 - data[last].trailing_zeros() as usize);
        }
        let mut out = vec![3 << 5 | 5];
        out.extend(guarded(&w.data));
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_come_back() {
        let mut w = Written::default();
        for n in [0, 1, 2, 7, 8, 254, 65_535] {
            w.number(n);
        }
        let mut b = Bits { data: &w.data, at: 0 };
        for n in [0, 1, 2, 7, 8, 254, 65_535] {
            assert_eq!(b.number(), Some(n));
        }
    }

    #[test]
    fn guards_are_put_in_and_taken_out() {
        let bytes = [0, 0, 0, 0, 0, 1, 5, 0, 0, 3, 0, 0, 4];
        let safe = guarded(&bytes);
        assert!(!safe.windows(3).any(|w| w[..2] == [0, 0] && w[2] < 3), "{safe:?}");
        assert_eq!(plain(&safe), bytes);
    }

    #[test]
    fn nonsense_is_left_alone() {
        assert_eq!(Setup::read(&[1, 2, 3]), None);
        assert_eq!(Setup::read(&[1, 100, 0, 40, 0xFF, 0xE1, 0, 9, 0x67]), None);
        let mut setup = Setup { length: 4, ..Default::default() };
        for picture in [vec![0, 0, 0, 2, 0x41, 0x80], vec![0, 0, 0, 9, 0x41], vec![], vec![7]] {
            assert_eq!(setup.alone(picture.clone(), 0), picture);
        }
    }
}
