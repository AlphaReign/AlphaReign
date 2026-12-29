//! The same sound in two episodes: the opening of a series, or the music under its credits. A soundtrack
//! becomes one number of 32 bits for every eighth of a second, which says between which of 33 pitches the
//! loudness rises and falls. It stays nearly the same when the sound was compressed in another way, at
//! another loudness, or begins at another time.

/// What the sound is decoded to: one channel, 16 bits.
pub(crate) const RATE: usize = 5512;
/// So many samples are looked at together (0.37 s), and every so many (0.125 s) anew.
const FRAME: usize = 2048;
const HOP: usize = 689;
/// Frames in a second.
pub(crate) const PER_SECOND: f64 = RATE as f64 / HOP as f64;
/// The pitches: 33 bands of the same width to the ear, from 300 to 2000 Hz.
const BANDS: usize = 33;
/// Quieter than this (of 32768) counts as silence, which is alike everywhere and says nothing.
const SILENT: f32 = 40.0;

/// Two sounds are the same where so few bits differ, over two seconds. Chance gives a half.
const SAME: f32 = 0.35;
const WINDOW: usize = 16;

/// A soundtrack as numbers. Zero: silence.
pub(crate) type Print = Vec<u32>;

/// A stretch that is the same in two prints, in frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Same {
    pub a: usize,
    pub b: usize,
    pub len: usize,
}

/// A transform of a fixed size, with its tables.
struct Fourier {
    turns: Vec<(f32, f32)>,
    hill: Vec<f32>,
    /// Where each band begins, in lines of the spectrum; one more for the end.
    edges: [usize; BANDS + 1],
}

impl Fourier {
    fn new() -> Self {
        use std::f32::consts::PI;
        let turn = |n: usize| (2.0 * PI * n as f32 / FRAME as f32).sin_cos();
        let edge = |n: usize| {
            let hertz = 300.0 * (2000.0_f32 / 300.0).powf(n as f32 / BANDS as f32);
            (hertz * FRAME as f32 / RATE as f32).round() as usize
        };
        Fourier {
            turns: (0..FRAME / 2).map(turn).map(|(sin, cos)| (cos, -sin)).collect(),
            hill: (0..FRAME).map(|n| 0.5 - 0.5 * (2.0 * PI * n as f32 / FRAME as f32).cos()).collect(),
            edges: std::array::from_fn(edge),
        }
    }

    /// How loud each band is.
    fn bands(&self, samples: &[i16]) -> [f32; BANDS] {
        let bits = FRAME.trailing_zeros();
        let mut values = vec![(0.0_f32, 0.0_f32); FRAME];
        for (n, (sample, hill)) in samples.iter().zip(&self.hill).enumerate() {
            values[(n as u32).reverse_bits() as usize >> (32 - bits)].0 = f32::from(*sample) * hill;
        }
        let mut half = 1;
        while half < FRAME {
            let step = FRAME / (2 * half);
            for block in values.chunks_exact_mut(2 * half) {
                let (low, high) = block.split_at_mut(half);
                for (n, (l, h)) in low.iter_mut().zip(high).enumerate() {
                    let (cos, sin) = self.turns[n * step];
                    let turned = (h.0 * cos - h.1 * sin, h.0 * sin + h.1 * cos);
                    (*l, *h) = ((l.0 + turned.0, l.1 + turned.1), (l.0 - turned.0, l.1 - turned.1));
                }
            }
            half *= 2;
        }
        std::array::from_fn(|n| {
            let band = &values[self.edges[n]..self.edges[n + 1].max(self.edges[n] + 1)];
            band.iter().map(|(re, im)| re * re + im * im).sum()
        })
    }
}

/// The numbers of a soundtrack: samples of one channel at `RATE`.
pub(crate) fn print_of(samples: &[i16]) -> Print {
    let fourier = Fourier::new();
    let mut before: Option<[f32; BANDS]> = None;
    let mut out = Print::with_capacity(samples.len() / HOP);
    let mut at = 0;
    while let Some(frame) = samples.get(at..at + FRAME) {
        at += HOP;
        let loud = (frame.iter().map(|s| f32::from(*s).powi(2)).sum::<f32>() / FRAME as f32).sqrt();
        if loud < SILENT {
            before = None;
            out.push(0);
            continue;
        }
        let now = fourier.bands(frame);
        let last = before.replace(now).unwrap_or([0.0; BANDS]);
        let mut number = 0;
        for n in 0..BANDS - 1 {
            number = number << 1 | u32::from(now[n] - now[n + 1] > last[n] - last[n + 1]);
        }
        // Never the one that stands for silence.
        out.push(number.max(1));
    }
    out
}

fn differ(a: u32, b: u32) -> u32 {
    // Silence says neither yes nor no.
    if a == 0 || b == 0 { 16 } else { (a ^ b).count_ones() }
}

/// The longest stretch of at least `least` frames that is the same in both.
pub(crate) fn longest_same(a: &[u32], b: &[u32], least: usize) -> Option<Same> {
    let least = least.max(WINDOW);
    if a.len() < least || b.len() < least {
        return None;
    }
    let limit = (SAME * 32.0 * WINDOW as f32) as u32;
    let mut best: Option<Same> = None;
    // Every way of laying one along the other.
    for shift in 0..a.len() + b.len() - 2 * least + 1 {
        let (from_a, from_b) =
            if shift <= a.len() - least { (a.len() - least - shift, 0) } else { (0, shift - (a.len() - least)) };
        let pairs = a[from_a..].iter().zip(&b[from_b..]).map(|(x, y)| differ(*x, *y));
        let together = (a.len() - from_a).min(b.len() - from_b);
        if together < best.map_or(least, |s| s.len) {
            continue;
        }
        let mut ring = [0u32; WINDOW];
        let (mut sum, mut begun) = (0, None);
        for (n, bits) in pairs.enumerate() {
            sum = sum + bits - std::mem::replace(&mut ring[n % WINDOW], bits);
            let same = n + 1 >= WINDOW && sum <= limit;
            match (same, begun) {
                (true, None) => begun = Some(n + 1 - WINDOW),
                (false, Some(from)) => {
                    keep(&mut best, a, b, (from_a + from, from_b + from), n - from, least);
                    begun = None;
                }
                _ => {}
            }
        }
        if let Some(from) = begun {
            keep(&mut best, a, b, (from_a + from, from_b + from), together - from, least);
        }
    }
    best
}

/// Take a stretch when it is the longest so far: its ends made exact, and not when most of it is silence.
fn keep(
    best: &mut Option<Same>,
    a: &[u32],
    b: &[u32],
    (mut at_a, mut at_b): (usize, usize),
    mut len: usize,
    least: usize,
) {
    let alike = |n: usize| differ(a[at_a + n], b[at_b + n]) <= 11;
    // The first and the last three together that are the same.
    let first = (0..len.saturating_sub(2)).find(|n| (0..3).all(|k| alike(n + k)));
    let last = (2..len).rev().find(|n| (0..3).all(|k| alike(n - k)));
    let (Some(first), Some(last)) = (first, last) else { return };
    if last <= first {
        return;
    }
    (at_a, at_b, len) = (at_a + first, at_b + first, last + 1 - first);
    let heard = a[at_a..at_a + len].iter().zip(&b[at_b..at_b + len]).filter(|(x, y)| **x != 0 && **y != 0).count();
    if len >= least && heard * 10 >= len * 6 && best.is_none_or(|s| len > s.len) {
        *best = Some(Same { a: at_a, b: at_b, len });
    }
}

/// What most of the other episodes say is the same: from the stretches found with each of them, in frames of
/// this one, the one that the most agree on, and of those the longest. `needed`: so many have to agree.
pub(crate) fn agreed(found: &[(usize, usize)], needed: usize) -> Option<(usize, usize)> {
    let close = |a: &(usize, usize), b: &(usize, usize)| {
        let both = (a.0 + a.1).min(b.0 + b.1).saturating_sub(a.0.max(b.0));
        both * 10 >= a.1.max(b.1) * 8
    };
    let voices = |one: &(usize, usize)| found.iter().filter(|other| close(one, other)).count();
    let best = found.iter().max_by_key(|one| (voices(one), one.1))?;
    if voices(best) < needed {
        return None;
    }
    // The middle of what they say, so that one that is a little off does not count.
    let mut same: Vec<_> = found.iter().filter(|other| close(best, other)).collect();
    let middle = same.len() / 2;
    same.sort_by_key(|s| s.0);
    let from = same[middle].0;
    same.sort_by_key(|s| s.0 + s.1);
    let to = same[middle].0 + same[middle].1;
    Some((from, to.saturating_sub(from)))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A tune that is another one for every `seed`: chords that change every quarter to half a second.
    pub(crate) fn tune(seed: u64, seconds: f64) -> Vec<f32> {
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut random = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 40) as f32 / (1 << 24) as f32
        };
        let total = (seconds * RATE as f64) as usize;
        let mut out = Vec::with_capacity(total);
        while out.len() < total {
            let notes: [(f32, f32); 5] =
                std::array::from_fn(|_| (300.0 * 6.0_f32.powf(random()), 0.3 + 0.7 * random()));
            let long = (RATE as f32 * (0.25 + 0.25 * random())) as usize;
            for n in 0..long.min(total - out.len()) {
                let t = n as f32 / RATE as f32;
                let fade = (-3.0 * t).exp();
                let sum: f32 = notes.iter().map(|(f, loud)| (t * f * std::f32::consts::TAU).sin() * loud).sum();
                out.push(sum * fade * 2500.0 + (random() - 0.5) * 300.0);
            }
        }
        out
    }

    /// An episode: speech and noise, the tune, more of its own. As it comes out of a lossy codec: another
    /// loudness, and noise over everything.
    fn episode(own: u64, theme: &[f32], before: f64, after: f64, loud: f32) -> Vec<i16> {
        let mut all = tune(own, before);
        all.extend_from_slice(theme);
        all.extend(tune(own + 1000, after));
        let hiss = tune(own + 2000, all.len() as f64 / RATE as f64 + 1.0);
        all.iter().zip(hiss).map(|(s, h)| ((s + h * 0.08) * loud) as i16).collect()
    }

    fn seconds(frames: usize) -> f64 {
        frames as f64 / PER_SECOND
    }

    #[test]
    fn the_same_tune_is_found_wherever_it_begins_and_however_loud_it_is() {
        let theme = tune(7, 45.0);
        let one = print_of(&episode(1, &theme, 63.37, 80.0, 1.0));
        let two = print_of(&episode(2, &theme, 5.02, 120.0, 0.4));
        let same = longest_same(&one, &two, 120).unwrap();
        for (found, right) in [(seconds(same.a), 63.37), (seconds(same.b), 5.02), (seconds(same.len), 45.0)] {
            assert!((found - right).abs() < 0.8, "{found} and not {right}: {same:?}");
        }
        // The other way round it is the same.
        let turned = longest_same(&two, &one, 120).unwrap();
        assert_eq!((turned.a, turned.b), (same.b, same.a));
    }

    #[test]
    fn different_sounds_silence_and_a_short_jingle_are_not_the_same() {
        let print = |own: u64, theme: &[f32]| print_of(&episode(own, theme, 40.0, 40.0, 1.0));
        assert_eq!(longest_same(&print(1, &[]), &print(2, &[]), 120), None);
        assert_eq!(longest_same(&print(1, &tune(7, 6.0)), &print(2, &tune(7, 6.0)), 120), None);
        let quiet = vec![0i16; RATE * 60];
        assert_eq!(longest_same(&print_of(&quiet), &print_of(&quiet), 120), None);
        assert_eq!(longest_same(&[], &print(1, &[]), 120), None);
    }

    #[test]
    fn the_stretch_most_episodes_agree_on_is_taken() {
        // Two say the opening, one a longer stretch elsewhere.
        assert_eq!(agreed(&[(100, 300), (2000, 700), (104, 298)], 2), Some((104, 298)));
        assert_eq!(agreed(&[(100, 300), (2000, 700)], 2), None);
        assert_eq!(agreed(&[(100, 300)], 1), Some((100, 300)));
        assert_eq!(agreed(&[], 1), None);
    }

    /// `cargo test --release -p ar-stream alike -- --nocapture` prints how long two episodes take.
    #[test]
    fn it_does_not_take_long() {
        let theme = tune(7, 60.0);
        let pieces: Vec<_> = [(1, 200.0), (2, 90.0)].map(|(own, at)| episode(own, &theme, at, 540.0 - at, 1.0)).into();
        let since = std::time::Instant::now();
        let prints: Vec<Print> = pieces.iter().map(|p| print_of(p)).collect();
        let printed = since.elapsed();
        assert!(longest_same(&prints[0], &prints[1], 120).is_some());
        println!("prints of 2 x 10 minutes: {printed:?}, compared: {:?}", since.elapsed() - printed);
    }
}
