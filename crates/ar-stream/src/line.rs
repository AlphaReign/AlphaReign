//! What held a play up: the line, the server, or neither. Measured while the pieces go out, so that a
//! play that stalls gets a smaller picture only when that helps.
//!
//! The line is the time in which the connection did not take more, against the bytes it took in it. A
//! server in front of this one that takes everything at once and passes it on hides the line; then only
//! what the player has asked for in advance says something.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// What was the limit when a play stalled.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Limit {
    /// The line: bits per second it carried, and how many the picture and the sound need.
    Line { carried: u64, needs: u64 },
    /// The server's own conversion of the picture.
    Converting,
    /// The server, but not by converting the picture: the disk, repackaging or the sound.
    Making,
    /// The player had enough waiting, or the line has shown that it has room.
    Player,
    /// Nothing was measured, as after a new start of the server, or nothing that says it: small pieces vanish in
    /// the buffers on the way, also when the line behind them is slow.
    Unknown,
}

impl Limit {
    /// Whether a smaller picture helps.
    pub fn wants_smaller(self) -> bool {
        matches!(self, Limit::Line { .. } | Limit::Converting)
    }

    /// For the log.
    pub fn words(self) -> String {
        let mbit = |bits: u64| format!("{:.1}", bits as f64 / 1e6);
        match self {
            Limit::Line { carried, needs } => {
                format!("the line, which carried {} of {} Mbit/s", mbit(carried), mbit(needs))
            }
            Limit::Converting => "the server, which converts the picture too slowly".into(),
            Limit::Making => "the server, which read or repackaged too slowly".into(),
            Limit::Player => "neither the line nor the server".into(),
            Limit::Unknown => "not seen".into(),
        }
    }
}

/// What somebody waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wait {
    /// The connection takes no more just now.
    Line = 0,
    /// A converted picture is not made yet.
    Converting = 1,
    /// A repackaged picture, the sound or the disk.
    Making = 2,
}

/// What of a play is judged when it stalls.
const WINDOW: u64 = 45;
/// So much is remembered.
const KEPT: u64 = 120;
/// The buffers between here and the line: what they took has not arrived yet.
const BUFFERS: u64 = 4_000_000;
/// A player with so many seconds waiting was not held up by the line or the server.
const LEAD: f64 = 6.0;
/// Waits shorter than this in the window say nothing.
const LONG_ENOUGH: Duration = Duration::from_secs(5);
/// The line is the limit below this many times what is needed: a player needs some room for itself.
pub(crate) const LINE_MARGIN: f64 = 1.2;
/// Requests with a shorter pause between them belong to one burst.
const PAUSE: Duration = Duration::from_millis(500);
/// A burst shows what the line can do once it is this large, and is looked at in parts this long.
const BURST: u64 = 12_000_000;
const BURST_TIME: Duration = Duration::from_secs(10);
/// So long a measured room counts, and so long what the player says of it.
const ROOM_KEPT: Duration = Duration::from_secs(10 * 60);
const SAID_KEPT: Duration = Duration::from_secs(60);

#[derive(Debug, Default, Clone, Copy)]
struct Second {
    at: u64,
    bytes: u64,
    waited: [Duration; 3],
}

#[derive(Debug, Clone, Copy)]
struct Piece {
    start: f64,
    end: f64,
    bytes: u64,
}

#[derive(Debug)]
struct State {
    begun: Instant,
    last: Instant,
    /// How many wait now, of each kind.
    waiting: [usize; 3],
    seconds: VecDeque<Second>,
    /// The pieces the connection took whole: picture, sound.
    pieces: [VecDeque<Piece>; 2],
    burst: (Instant, u64),
    rooms: VecDeque<(Instant, u64)>,
    said: Option<(Instant, u64)>,
}

/// The measurements of one session.
#[derive(Debug)]
pub struct Meter(Mutex<State>);

impl Default for Meter {
    fn default() -> Self {
        Self::new(Instant::now())
    }
}

impl State {
    fn second(&mut self, at: u64) -> &mut Second {
        if self.seconds.back().is_none_or(|s| s.at < at) {
            self.seconds.push_back(Second { at, ..Default::default() });
            while self.seconds.front().is_some_and(|s| s.at + KEPT < at) {
                self.seconds.pop_front();
            }
        }
        // Two threads may come a moment out of order: the newest second takes it.
        self.seconds.back_mut().expect("one was just added")
    }

    /// Time went on: it counts for everything that waits. Two that wait at once wait once.
    fn tick(&mut self, now: Instant) {
        if now <= self.last {
            return;
        }
        let quiet = self.waiting.iter().all(|n| *n == 0);
        if quiet && now - self.last > PAUSE {
            self.burst = (now, 0);
        }
        let begun = self.begun;
        // Of a long wait only what is remembered anyway.
        let oldest = now.checked_sub(Duration::from_secs(KEPT)).unwrap_or(begun);
        let mut from = self.last.max(oldest);
        while !quiet && from < now {
            let at = (from - begun).as_secs();
            let to = (begun + Duration::from_secs(at + 1)).min(now);
            let waiting = self.waiting;
            let second = self.second(at);
            for (sum, _) in second.waited.iter_mut().zip(waiting).filter(|(_, n)| *n > 0) {
                *sum += to - from;
            }
            from = to;
        }
        self.last = now;
    }

    fn sent(&mut self, now: Instant, bytes: u64) {
        let at = (now - self.begun).as_secs();
        self.second(at).bytes += bytes;
        self.burst.1 += bytes;
        let (since, size) = self.burst;
        let time = now.saturating_duration_since(since);
        if size >= BURST {
            let rate = (size - BUFFERS) as f64 * 8.0 / time.as_secs_f64().max(0.01);
            self.rooms.push_back((now, rate as u64));
            self.burst = (now, 0);
            while self.rooms.front().is_some_and(|(at, _)| now - *at > ROOM_KEPT) {
                self.rooms.pop_front();
            }
        } else if time > BURST_TIME {
            self.burst = (now, 0);
        }
    }

    /// Seconds from `position` on that went out without a gap: picture and sound.
    fn lead(&self, position: f64) -> Option<f64> {
        let one = |pieces: &VecDeque<Piece>| {
            let mut all: Vec<Piece> = pieces.iter().copied().collect();
            all.sort_by(|a, b| a.start.total_cmp(&b.start));
            let to = all.iter().fold(position, |to, p| if p.start <= to + 0.5 { to.max(p.end) } else { to });
            (!all.is_empty()).then_some(to - position)
        };
        self.pieces.iter().filter_map(one).min_by(f64::total_cmp)
    }

    /// Bits a second of what goes out now, by the last pieces.
    fn needs(&self) -> Option<u64> {
        let one = |pieces: &VecDeque<Piece>| {
            let last = || pieces.iter().rev().take(10);
            let seconds: f64 = last().map(|p| p.end - p.start).sum();
            (pieces.len() >= 3 && seconds > 0.0)
                .then(|| (last().map(|p| p.bytes).sum::<u64>() as f64 * 8.0 / seconds) as u64)
        };
        Some(one(&self.pieces[0])? + one(&self.pieces[1]).unwrap_or(0))
    }

    /// What the player said lately.
    fn said(&self, now: Instant) -> Option<u64> {
        self.said.filter(|(at, _)| now - *at <= SAID_KEPT).map(|(_, bits)| bits)
    }

    fn room(&self, now: Instant) -> Option<u64> {
        let bursts = self.rooms.iter().filter(|(at, _)| now - *at <= ROOM_KEPT).map(|(_, rate)| *rate);
        self.said(now).or_else(|| bursts.max())
    }

    /// The best the line did in any five seconds of the window.
    fn best(&self, from: u64) -> u64 {
        let recent: Vec<&Second> = self.seconds.iter().filter(|s| s.at >= from).collect();
        let five = |s: &&Second| {
            let sum: u64 = recent.iter().filter(|o| o.at >= s.at && o.at < s.at + 5).map(|o| o.bytes).sum();
            sum * 8 / 5
        };
        recent.iter().map(five).max().unwrap_or(0)
    }
}

impl Meter {
    pub fn new(now: Instant) -> Self {
        Meter(Mutex::new(State {
            begun: now,
            last: now,
            waiting: [0; 3],
            seconds: VecDeque::new(),
            pieces: Default::default(),
            burst: (now, 0),
            rooms: VecDeque::new(),
            said: None,
        }))
    }

    fn at(&self, now: Instant) -> MutexGuard<'_, State> {
        let mut state = self.0.lock().unwrap_or_else(|p| p.into_inner());
        state.tick(now);
        state
    }

    pub fn begins(&self, what: Wait, now: Instant) {
        self.at(now).waiting[what as usize] += 1;
    }

    pub fn ends(&self, what: Wait, now: Instant) {
        let n = &mut self.at(now).waiting[what as usize];
        *n = n.saturating_sub(1);
    }

    /// The connection took so many bytes.
    pub fn sent(&self, bytes: u64, now: Instant) {
        self.at(now).sent(now, bytes);
    }

    /// The connection took a whole piece of the picture or the sound: seconds of the film, and bytes.
    pub fn piece(&self, picture: bool, (start, end): (f64, f64), bytes: u64) {
        let mut state = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let pieces = &mut state.pieces[usize::from(!picture)];
        pieces.push_back(Piece { start, end, bytes });
        if pieces.len() > 100 {
            pieces.pop_front();
        }
    }

    /// Whether the player has a whole piece of the picture.
    pub fn has_picture(&self) -> bool {
        !self.0.lock().unwrap_or_else(|p| p.into_inner()).pieces[0].is_empty()
    }

    /// The player says how many bits a second it gets when it loads.
    pub fn said(&self, bits: u64, now: Instant) {
        self.at(now).said = Some((now, bits));
    }

    /// Bits a second the line has shown it can carry: as the player says, else the best burst.
    pub fn room(&self, now: Instant) -> Option<u64> {
        self.at(now).room(now)
    }

    /// How long was waited for this in the last two minutes.
    pub fn waited(&self, what: Wait, now: Instant) -> Duration {
        self.at(now).seconds.iter().map(|s| s.waited[what as usize]).sum()
    }

    /// What held the viewer up at `position`. `needs`: bits a second of the stream, as far as the file or the
    /// conversion says it. `gave_up`: the conversion was ended for being too slow.
    pub fn limit(&self, position: f64, needs: u64, gave_up: bool, now: Instant) -> Limit {
        if gave_up {
            return Limit::Converting;
        }
        let state = self.at(now);
        let needs = state.needs().unwrap_or(needs);
        let lead = state.lead(position);
        let arrived = |lead: f64| lead - BUFFERS as f64 * 8.0 / needs.max(1) as f64;
        if lead.is_some_and(|lead| needs > 0 && arrived(lead) >= LEAD) {
            return Limit::Player;
        }
        let from = (now - state.begun).as_secs().saturating_sub(WINDOW);
        let (mut bytes, mut waited) = (0, [Duration::ZERO; 3]);
        for s in state.seconds.iter().filter(|s| s.at >= from) {
            bytes += s.bytes;
            waited.iter_mut().zip(s.waited).for_each(|(sum, w)| *sum += w);
        }
        let [line, converting, making] = waited;
        if converting >= LONG_ENOUGH && converting >= line && converting >= making {
            return Limit::Converting;
        }
        if making >= LONG_ENOUGH && making >= line {
            return Limit::Making;
        }
        let enough = |bits: u64| bits as f64 >= needs as f64 * LINE_MARGIN;
        // What the player measured sees through every buffer on the way.
        if let Some(carried) = state.said(now).filter(|said| needs > 0 && !enough(*said)) {
            return Limit::Line { carried, needs };
        }
        if line >= LONG_ENOUGH && needs > 0 {
            let carried = (bytes as f64 * 8.0 / line.as_secs_f64()) as u64;
            // A player that plays the file itself also stops taking when it has enough, and then takes a lot at once.
            let holds_back = lead.is_none() && state.best(from) as f64 >= needs as f64 * 1.5;
            return if enough(carried) || holds_back { Limit::Player } else { Limit::Line { carried, needs } };
        }
        if needs > 0 && state.room(now).is_some_and(enough) { Limit::Player } else { Limit::Unknown }
    }
}

/// Somebody waits for as long as this is there.
pub struct Waiting(Arc<Meter>, Wait);

impl Waiting {
    pub fn new(meter: &Arc<Meter>, what: Wait) -> Self {
        meter.begins(what, Instant::now());
        Waiting(meter.clone(), what)
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        self.0.ends(self.1, Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1_000_000;

    /// A play of pieces of 6 s. Each: seconds waited for the server, for the line, and bytes.
    struct Play {
        meter: Meter,
        now: Instant,
        at: f64,
    }

    impl Play {
        fn new() -> Self {
            let now = Instant::now();
            Play { meter: Meter::new(now), now, at: 0.0 }
        }

        fn pass(&mut self, seconds: f64) {
            self.now += Duration::from_secs_f64(seconds);
        }

        fn wait(&mut self, what: Wait, seconds: f64) {
            self.meter.begins(what, self.now);
            self.pass(seconds);
            self.meter.ends(what, self.now);
        }

        fn send(&mut self, bytes: u64, seconds: f64) {
            for _ in 0..10 {
                self.wait(Wait::Line, seconds / 10.0);
                self.meter.sent(bytes / 10, self.now);
            }
        }

        fn piece(&mut self, bytes: u64, seconds: f64) {
            self.send(bytes, seconds);
            self.meter.piece(true, (self.at, self.at + 6.0), bytes);
            self.at += 6.0;
        }

        fn limit(&self, position: f64) -> Limit {
            self.meter.limit(position, 40 * MB, false, self.now)
        }
    }

    #[test]
    fn a_line_that_carries_less_than_the_picture_needs_is_the_limit() {
        let mut play = Play::new();
        // 40 Mbit/s of film over a line with 24.
        for _ in 0..6 {
            play.piece(30 * MB, 10.0);
        }
        let Limit::Line { carried, needs } = play.limit(34.0) else { panic!("{:?}", play.limit(34.0)) };
        assert_eq!((carried / MB, needs / MB), (24, 40));
        // A piece that hangs in the middle counts too.
        let mut play = Play::new();
        (0..3).for_each(|_| play.piece(30 * MB, 2.0));
        play.meter.begins(Wait::Line, play.now);
        play.pass(45.0);
        assert!(matches!(play.limit(17.0), Limit::Line { carried: 0..MB, .. }));
    }

    #[test]
    fn a_player_that_stalls_with_enough_waiting_is_not_held_up_by_the_line() {
        let mut play = Play::new();
        (0..6).for_each(|_| play.piece(30 * MB, 10.0));
        // The same slow pieces, but the viewer is far behind them.
        assert_eq!(play.limit(4.0), Limit::Player);
        // The sound is what is missing.
        play.meter.piece(false, (0.0, 6.0), MB);
        assert!(matches!(play.limit(4.0), Limit::Line { .. }));
        // A fast line and a viewer at the end of what was sent, as after a jump.
        let mut play = Play::new();
        (0..6).for_each(|_| play.piece(30 * MB, 1.0));
        assert_eq!(play.limit(35.0), Limit::Player);
        assert_eq!(Play::new().limit(0.0), Limit::Unknown);
    }

    #[test]
    fn the_server_is_the_limit_when_the_viewer_waits_for_it() {
        for (wait, limit) in [(Wait::Converting, Limit::Converting), (Wait::Making, Limit::Making)] {
            let mut play = Play::new();
            for _ in 0..5 {
                play.wait(wait, 8.0);
                play.piece(5 * MB, 0.5);
            }
            assert_eq!(play.limit(29.0), limit);
            assert_eq!(limit.wants_smaller(), wait == Wait::Converting);
        }
        assert_eq!(Play::new().meter.limit(0.0, 0, true, Instant::now()), Limit::Converting);
    }

    #[test]
    fn a_player_that_takes_the_file_itself_and_has_enough_is_not_a_slow_line() {
        // It takes 100 MB at once and then nothing for 20 s: 40 Mbit/s on the whole.
        let mut play = Play::new();
        for _ in 0..3 {
            play.send(100 * MB, 2.0);
            play.wait(Wait::Line, 18.0);
        }
        assert_eq!(play.limit(50.0), Limit::Player);
        // A line that gives 30 Mbit/s all the time.
        let mut play = Play::new();
        (0..60).for_each(|_| play.send(30 * MB / 8, 1.0));
        assert!(matches!(play.limit(50.0), Limit::Line { .. }));
    }

    #[test]
    fn a_slow_line_behind_large_buffers_is_seen_by_the_player() {
        let mut play = Play::new();
        // 720 lines at 1.5 Mbit/s: each piece is gone at once, and the next is asked for late.
        for _ in 0..8 {
            play.piece(1_125_000, 0.01);
            play.pass(9.0);
        }
        assert_eq!(play.limit(47.0), Limit::Unknown, "nothing says that there is room");
        play.meter.said(900_000, play.now);
        assert_eq!(play.limit(47.0), Limit::Line { carried: 900_000, needs: 1_500_000 });
        play.meter.said(50 * MB, play.now);
        assert_eq!(play.limit(47.0), Limit::Player);
        // What it said long ago does not count.
        play.meter.said(900_000, play.now);
        play.pass(61.0);
        assert_eq!(play.limit(47.0), Limit::Unknown);
    }

    #[test]
    fn two_bodies_at_once_are_one_line() {
        let mut play = Play::new();
        play.meter.begins(Wait::Line, play.now);
        (0..40).for_each(|_| play.send(10 * MB, 1.0));
        assert_eq!(play.limit(0.0), Limit::Player, "80 Mbit/s, not 40");
    }

    #[test]
    fn room_is_what_a_burst_or_the_player_shows() {
        let mut play = Play::new();
        // Single small pieces vanish in the buffers and show nothing.
        for _ in 0..50 {
            play.piece(2 * MB, 0.01);
            play.pass(6.0);
        }
        assert_eq!(play.meter.room(play.now), None);
        // One after another: 8 MB a second.
        (0..12).for_each(|_| play.piece(4 * MB, 0.5));
        let room = play.meter.room(play.now).unwrap() / MB;
        assert!((35..=64).contains(&room), "never more than the line has: {room}");
        play.meter.said(90 * MB, play.now);
        assert_eq!(play.meter.room(play.now), Some(90 * MB));
        play.pass(61.0);
        assert!(play.meter.room(play.now).unwrap() < 90 * MB);
        play.pass(600.0);
        assert_eq!(play.meter.room(play.now), None);
    }
}
