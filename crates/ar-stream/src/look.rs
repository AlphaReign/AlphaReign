//! Is the picture of a made file the picture of its original? Pictures from the same moments of both
//! are compared, in the size and the colours of the made one. It finds a picture that is black, green or
//! purple, one with broken parts, one that is shifted or from another moment, and one that is clearly
//! worse. A little lost grain is none of these.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use crate::command::{self, ToneMap};
use crate::facts::Stream;
use crate::{Error, Result, offline};

/// The two files may count a moment differently by this many pictures.
const EITHER_WAY: usize = 2;
/// Larger pictures are compared in this width.
const WIDEST: u32 = 1920;
/// The side of a block whose mean colour is compared.
const BLOCK: usize = 32;
/// A block is wrong when its mean is this far off, of 255; a picture when so many of its blocks are.
const BLOCK_OFF: f64 = 16.0;
const BLOCKS_WRONG: f64 = 0.02;
/// The whole picture is wrong when its blocks are this far off on average.
const ALL_OFF: f64 = 6.0;
/// The likeness (SSIM of the brightness, 1 is the same) is taken from means of 8 by 8 values, in which
/// grain does not count. Measured with invented films, grainy and dark ones among them: at the qualities
/// of the profiles 0.98 to 1, from another moment 0.64 to 0.88, at a tenth of the bits 0.65 to 0.86.
/// Below the first a picture is not the same one; below the second, on average, a film is clearly worse.
const ANOTHER: f64 = 0.80;
const WORSE: f64 = 0.93;
/// How much is left of the detail 4 to 8 values wide, 1 is all: 0.63 to 1 at the qualities of the
/// profiles. Below this, on average, a film is clearly worse.
const TOO_SOFT: f64 = 0.35;
/// A picture is shifted when it is this much more alike after it was moved (measured: 0.008 to 0.6; one
/// in its place is never more alike elsewhere).
const MOVED: f64 = 0.006;

/// A picture in 4:2:0 with 10 bits for each value.
#[derive(Debug, Clone)]
struct Frame {
    w: usize,
    h: usize,
    values: Vec<u16>,
}

impl Frame {
    fn values(w: usize, h: usize) -> usize {
        w * h + 2 * (w.div_ceil(2) * h.div_ceil(2))
    }

    /// Width, height and values of one plane: brightness, blue, red.
    fn plane(&self, n: usize) -> (usize, usize, &[u16]) {
        let (cw, ch) = (self.w.div_ceil(2), self.h.div_ceil(2));
        match n {
            0 => (self.w, self.h, &self.values[..self.w * self.h]),
            n => (cw, ch, &self.values[self.w * self.h + (n - 1) * cw * ch..][..cw * ch]),
        }
    }

    /// The means of its blocks, in 8-bit values. Colour has half the lines and columns.
    fn blocks(&self, plane: usize) -> Vec<f64> {
        let (w, h, values) = self.plane(plane);
        let side = if plane == 0 { BLOCK } else { BLOCK / 2 };
        let mut out = Vec::with_capacity((w / side + 1) * (h / side + 1));
        for top in (0..h).step_by(side) {
            for left in (0..w).step_by(side) {
                let (right, bottom) = ((left + side).min(w), (top + side).min(h));
                let sum: u64 = (top..bottom)
                    .map(|y| values[y * w + left..y * w + right].iter().map(|v| u64::from(*v)).sum::<u64>())
                    .sum();
                out.push(sum as f64 / 4.0 / ((right - left) * (bottom - top)) as f64);
            }
        }
        out
    }

    fn mean(&self, plane: usize) -> f64 {
        let (.., values) = self.plane(plane);
        values.iter().map(|v| f64::from(*v)).sum::<f64>() / 4.0 / values.len().max(1) as f64
    }
}

/// One plane of brightness.
struct Plane {
    w: usize,
    h: usize,
    v: Vec<u16>,
}

impl Plane {
    /// The means of squares of `by` values of a picture's brightness.
    fn of(f: &Frame, by: usize) -> Plane {
        let (from, _, v) = f.plane(0);
        let (w, h) = (f.w / by, f.h / by);
        let mean = |x: usize, y: usize| {
            let line = |d: usize| v[(y * by + d) * from + x * by..][..by].iter().map(|v| u32::from(*v)).sum::<u32>();
            ((0..by).map(line).sum::<u32>() / (by * by) as u32) as u16
        };
        Plane { w, h, v: (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| mean(x, y)).collect() }
    }

    /// Without `edge` values at each side, taken so many further right and down.
    fn part(&self, edge: usize, right: isize, down: isize) -> Plane {
        let (w, h) = (self.w - 2 * edge, self.h - 2 * edge);
        let (left, top) = (edge.strict_add_signed(right), edge.strict_add_signed(down));
        Plane { w, h, v: (0..h).flat_map(|y| &self.v[(top + y) * self.w + left..][..w]).copied().collect() }
    }
}

/// How much of the detail of `a` in squares of 2 by 2 is in `b` too.
fn detail_kept(a: &Plane, b: &Plane) -> f64 {
    let (mut both, mut all) = (0.0, 0.0);
    for y in (0..a.h.saturating_sub(1)).step_by(2) {
        for x in (0..a.w.saturating_sub(1)).step_by(2) {
            let at = [y * a.w + x, y * a.w + x + 1, (y + 1) * a.w + x, (y + 1) * a.w + x + 1];
            let (va, vb) = (at.map(|i| f64::from(a.v[i])), at.map(|i| f64::from(b.v[i])));
            let (ma, mb) = (va.iter().sum::<f64>() / 4.0, vb.iter().sum::<f64>() / 4.0);
            for (p, q) in va.iter().zip(vb) {
                both += (p - ma) * (q - mb);
                all += (p - ma) * (p - ma);
            }
        }
    }
    // A picture without detail has none to lose.
    if all < (a.w * a.h) as f64 { 1.0 } else { both / all }
}

/// Whether `made` is more alike when it is moved a little. `a` and `b` are means of 2 by 2.
fn is_shifted(a: &Plane, b: &Plane) -> bool {
    const FAR: usize = 8;
    if a.w <= 4 * FAR || a.h <= 4 * FAR {
        return false;
    }
    let made = b.part(FAR, 0, 0);
    let own = likeness(&a.part(FAR, 0, 0), &made);
    [1, 2, 3, 4, 6, 8]
        .into_iter()
        .flat_map(|d| [(d, 0), (-d, 0), (0, d), (0, -d)])
        .any(|(right, down)| likeness(&a.part(FAR, right, down), &made) > own + MOVED)
}

/// How alike two planes of one size are: the mean SSIM of windows of 8 by 8.
fn likeness(a: &Plane, b: &Plane) -> f64 {
    const SIDE: usize = 8;
    let (w, h, a, b) = (a.w, a.h, &a.v, &b.v);
    let (c1, c2) = ((0.01f64 * 1023.0).powi(2), (0.03f64 * 1023.0).powi(2));
    let (mut sum, mut count) = (0.0, 0usize);
    for top in (0..(h + 1).saturating_sub(SIDE)).step_by(SIDE) {
        for left in (0..(w + 1).saturating_sub(SIDE)).step_by(SIDE) {
            let (mut sa, mut sb, mut saa, mut sbb, mut sab) = (0u64, 0u64, 0u64, 0u64, 0u64);
            for y in top..top + SIDE {
                let at = y * w + left;
                for (x, y) in a[at..at + SIDE].iter().zip(&b[at..at + SIDE]) {
                    let (x, y) = (u64::from(*x), u64::from(*y));
                    sa += x;
                    sb += y;
                    saa += x * x;
                    sbb += y * y;
                    sab += x * y;
                }
            }
            let n = (SIDE * SIDE) as f64;
            let (ma, mb) = (sa as f64 / n, sb as f64 / n);
            let (va, vb) = (saa as f64 / n - ma * ma, sbb as f64 / n - mb * mb);
            let both = sab as f64 / n - ma * mb;
            sum += ((2.0 * ma * mb + c1) * (2.0 * both + c2)) / ((ma * ma + mb * mb + c1) * (va + vb + c2));
            count += 1;
        }
    }
    if count == 0 { 1.0 } else { sum / count as f64 }
}

/// What is wrong with the colours or a part of a picture, in words that follow "is".
fn wrong_colours(right: &Frame, made: &Frame) -> Option<String> {
    let mut far: Vec<f64> = Vec::new();
    for plane in 0..3 {
        for (n, (a, b)) in right.blocks(plane).iter().zip(made.blocks(plane)).enumerate() {
            let off = (a - b).abs();
            match far.get_mut(n) {
                Some(most) => *most = most.max(off),
                None => far.push(off),
            }
        }
    }
    let blocks = far.len().max(1) as f64;
    let all = far.iter().sum::<f64>() / blocks;
    let part = far.iter().filter(|off| **off > BLOCK_OFF).count() as f64 / blocks;
    if all <= ALL_OFF && part <= BLOCKS_WRONG {
        return None;
    }
    let ([y, u, v], [ry, ru, rv]) = ([0, 1, 2].map(|n| made.mean(n)), [0, 1, 2].map(|n| right.mean(n)));
    // Most of it is right: a part is not.
    let few = far.iter().filter(|off| **off > ALL_OFF).count() as f64 / blocks < 0.4;
    let grey = (u - 128.0).abs() < 6.0 && (v - 128.0).abs() < 6.0;
    let what = if y < 20.0 && ry - y > ALL_OFF && grey {
        "black"
    } else if few {
        "not that of the original in some parts"
    } else if u < ru - 10.0 && v < rv - 10.0 {
        "green"
    } else if u > ru + 10.0 && v > rv + 10.0 {
        "purple"
    } else if (u - ru).abs().max((v - rv).abs()) > ALL_OFF {
        "in other colours than the original"
    } else if (y - ry).abs() > ALL_OFF {
        if y < ry { "darker than the original" } else { "brighter than the original" }
    } else {
        "not that of the original in some parts"
    };
    Some(what.into())
}

/// A film to take pictures from.
pub(crate) struct Film<'a> {
    pub path: &'a Path,
    pub video: &'a Stream,
    /// What makes SDR of it first, for the original of a film that was made SDR.
    pub tone_map: Option<ToneMap>,
}

/// What came of the comparison of one moment.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Seen {
    /// The same picture: how alike, and how much of its detail is left (1: exactly, all).
    Same(f64, f64),
    /// What is wrong, in words that follow "is".
    Wrong(String),
    /// The original gives no picture there: it says nothing about the made one.
    Nothing,
}

/// The size both are compared in: that of the made picture, or half of it and less for a large one.
fn size(made: &Stream) -> (u32, u32) {
    let (w, h) = (made.width.unwrap_or(0).max(16), made.height.unwrap_or(0).max(16));
    if w <= WIDEST {
        return (w, h);
    }
    let lines = (f64::from(h) * f64::from(WIDEST) / f64::from(w) / 2.0).round() as u32 * 2;
    (WIDEST, lines.max(16))
}

async fn frames(ffmpeg: &Path, film: &Film<'_>, at: f64, count: usize, (w, h): (u32, u32)) -> Result<Vec<Frame>> {
    let args = command::pictures_args(film.path, film.video, film.tone_map, at.max(0.0), count, (w, h));
    let mut command = tokio::process::Command::new(ffmpeg);
    command.args(&args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
    offline::lowest_priority(&mut command);
    let child = command.spawn().map_err(|e| Error::Tool(format!("ffmpeg could not be started: {e}")))?;
    let read = tokio::time::timeout(Duration::from_secs(300), child.wait_with_output()).await;
    let Ok(read) = read else { return Ok(Vec::new()) };
    let read = read.map_err(|e| Error::Io(e.to_string()))?;
    // A picture that did not come for that is not missing in the film.
    if let Some(how) = ar_db::ended::not_by_itself_or_told(&read.status).filter(|how| !how.is_crash()) {
        return Err(Error::ended("ffmpeg", &how));
    }
    let bytes = read.stdout;
    let (w, h) = (w as usize, h as usize);
    Ok(bytes
        .chunks_exact(Frame::values(w, h) * 2)
        .map(|one| Frame { w, h, values: one.as_chunks().0.iter().map(|v| u16::from_le_bytes(*v)).collect() })
        .collect())
}

/// Compare the picture of `made` at `made_at` with that of `original` at `at` (seconds from their
/// beginnings).
pub(crate) async fn compare(
    ffmpeg: &Path,
    original: &Film<'_>,
    at: f64,
    made: &Film<'_>,
    made_at: f64,
) -> Result<Seen> {
    let size = size(made.video);
    let one = 1.0 / original.video.frame_rate.filter(|r| (1.0..=240.0).contains(r)).unwrap_or(24.0);
    let before = (EITHER_WAY as f64 * one).min(at);
    let right = frames(ffmpeg, original, at - before, 2 * EITHER_WAY + 1, size).await?;
    if right.is_empty() {
        return Ok(Seen::Nothing);
    }
    let Some(made) = frames(ffmpeg, made, made_at, 1, size).await?.pop() else {
        return Ok(Seen::Wrong("missing".into()));
    };
    Ok(tokio::task::spawn_blocking(move || judge(&right, &made)).await.unwrap_or(Seen::Nothing))
}

fn judge(right: &[Frame], made: &Frame) -> Seen {
    let half = Plane::of(made, 2);
    let nearest = right
        .iter()
        .map(|r| (Plane::of(r, 2), r))
        .map(|(p, r)| (likeness(&p, &half), p, r))
        .max_by(|a, b| a.0.total_cmp(&b.0));
    let Some((_, nearest_half, nearest)) = nearest else { return Seen::Nothing };
    if is_shifted(&nearest_half, &half) {
        return Seen::Wrong("shifted against the original".into());
    }
    if let Some(why) = wrong_colours(nearest, made) {
        return Seen::Wrong(why);
    }
    let like = likeness(&Plane::of(nearest, 8), &Plane::of(made, 8));
    if like < ANOTHER {
        return Seen::Wrong("not that of the original at this moment".into());
    }
    Seen::Same(like, detail_kept(&Plane::of(nearest, 4), &Plane::of(made, 4)))
}

/// Whether a film is good enough to be used, by the means of its pictures: how alike they are, and how
/// much of their detail is left.
pub(crate) fn good_enough(likeness: f64, detail: f64) -> bool {
    likeness >= WORSE && detail >= TOO_SOFT
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (usize, usize) = (640, 360);

    /// A picture with shapes of all sizes, moved by so many values, with grain of this strength.
    fn drawn(moved: usize, grain: u32, seed: u32) -> Frame {
        let (w, h) = SIZE;
        let mut random = seed.max(1);
        let mut values = Vec::with_capacity(Frame::values(w, h));
        for y in 0..h {
            for x in 0..w {
                let (fx, fy) = ((x + moved) as f64, y as f64);
                let shape =
                    400.0 + 150.0 * (fx / 37.0).sin() * (fy / 23.0).cos() + 90.0 * ((fx + 2.0 * fy) / 7.0).sin();
                random ^= random << 13;
                random ^= random >> 17;
                random ^= random << 5;
                let noise = if grain == 0 { 0 } else { (random % (2 * grain)) as i32 - grain as i32 };
                values.push((shape as i32 + noise).clamp(64, 940) as u16);
            }
        }
        for plane in 0..2 {
            values.extend((0..w / 2 * h / 2).map(|n| (480 + plane * 40 + (n % (w / 2)) * 60 / w) as u16));
        }
        Frame { w, h, values }
    }

    fn changed(mut change: impl FnMut(usize, usize, u16) -> u16) -> Frame {
        let mut f = drawn(0, 0, 1);
        let (w, h) = SIZE;
        for (n, v) in f.values.iter_mut().enumerate() {
            let plane = if n < w * h { 0 } else { 1 + (n - w * h) / (w * h / 4) };
            *v = change(plane, n, *v);
        }
        f
    }

    #[test]
    fn a_wrong_picture_is_found_and_said_and_lost_grain_is_not_wrong() {
        let right = [drawn(30, 60, 5), drawn(0, 60, 7), drawn(60, 60, 9)];
        let why = |made: &Frame| match judge(&right, made) {
            Seen::Wrong(why) => why,
            other => panic!("{other:?}"),
        };
        let Seen::Same(like, detail) = judge(&right, &drawn(0, 0, 1)) else { panic!("the grain is only gone") };
        assert!(like > 0.98 && good_enough(like, detail), "{like} {detail}");
        assert_eq!(why(&changed(|p, _, _| if p == 0 { 64 } else { 512 })), "black");
        assert_eq!(why(&changed(|p, _, v| if p == 0 { v } else { 200 })), "green");
        assert_eq!(why(&changed(|p, _, v| if p == 0 { v } else { 800 })), "purple");
        assert_eq!(why(&changed(|p, _, v| if p == 0 { v / 2 + 32 } else { v })), "darker than the original");
        assert_eq!(why(&drawn(8, 0, 1)), "shifted against the original");
        // The lowest tenth is grey.
        let part = changed(|p, n, v| if p == 0 && n > 640 * 324 { 700 } else { v });
        assert_eq!(why(&part), "not that of the original in some parts");
        // Every detail smeared away.
        let (w, h) = SIZE;
        let whole = drawn(0, 0, 1);
        let smeared = changed(|p, n, v| {
            if p > 0 {
                return v;
            }
            let (x, y) = ((n % w) / 16 * 16, (n / w).min(h - 1) / 16 * 16);
            let sum: u32 = (0..16)
                .flat_map(|dy| (0..16).map(move |dx| (dx, dy)))
                .map(|(dx, dy)| u32::from(whole.values[(y + dy).min(h - 1) * w + x + dx]))
                .sum();
            (sum / 256) as u16
        });
        match judge(&right, &smeared) {
            Seen::Same(like, detail) => assert!(!good_enough(like, detail), "{like} {detail}"),
            Seen::Wrong(_) => {}
            Seen::Nothing => panic!(),
        }
        assert_eq!(judge(&[], &whole), Seen::Nothing);
        // Black in both is right.
        let black = changed(|p, _, _| if p == 0 { 64 } else { 512 });
        assert_eq!(judge(std::slice::from_ref(&black), &black), Seen::Same(1.0, 1.0));
    }
}
