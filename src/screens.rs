//! The jog wheel displays of the DDJ-FLX10, over its own USB HID connection.
//! The unit draws the picture itself: it gets the colour waveform once per
//! track, then only the playhead. Runs on its own thread, apart from sound.
//!
//! Pioneer DJ does not document this. The message formats were worked out by
//! owners: github.com/Veezuhz/Mixxx_FLX10_Controller_Mapping,
//! github.com/Loui1979/MIXXX-FLX10 and github.com/cccgi/RPi-DJ. The code here is our own.
use crate::audio::Clock;
use crate::model::*;
use crate::node::View;
use parking_lot::Mutex;
use std::collections::VecDeque;
#[cfg(windows)]
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicU32};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub type Report = [u8; 128];
/// SysEx that switches the displays to waveforms, back to MIDI values, and
/// the sign of life that keeps the waveforms on.
pub const ENTER: [u8; 12] = [0xF0, 0x00, 0x40, 0x05, 0x00, 0x00, 0x04, 0x01, 0x00, 0x03, 0x01, 0xF7];
pub const LEAVE: [u8; 12] = [0xF0, 0x00, 0x40, 0x05, 0x00, 0x00, 0x04, 0x01, 0x00, 0x03, 0x00, 0xF7];
pub const ALIVE: [u8; 12] = [0xF0, 0x00, 0x40, 0x05, 0x00, 0x00, 0x04, 0x01, 0x00, 0x50, 0x31, 0xF7];

/// The same sign of life the way rekordbox gives it, which also chooses its layout.
pub const ALIVE_RB: [u8; 12] = [0xF0, 0x00, 0x40, 0x05, 0x00, 0x00, 0x04, 0x01, 0x00, 0x50, 0x00, 0xF7];

/// Any message in the unit's own SysEx family.
pub fn sysex(body: &[u8]) -> Vec<u8> { [&ENTER[..9], body, &[0xF7]].concat() }
/// How rekordbox signs on, once the unit has heard its signs of life. Without the
/// first messages the unit stays with its plain numbers. Tried on a real DDJ-FLX10.
pub fn greet_rb() -> Vec<Vec<u8>> {
    let enter = sysex(&[3, 1]);
    let mut o = vec![vec![0x9F, 0x70, 0x00], enter.clone(), sysex(&[0, 0x0B, 0x31, 0, 0, 0, 0, 0]), sysex(&[0, 0x0C, 0, 0, 2, 0x0E, 0x0E, 0, 0, 0]), enter];
    o.extend((0x11..=0x14).map(|d| sysex(&[d, 15, 15, 15, 15, 15, 15])));
    o
}

/// Shared with the MIDI thread, which sends the messages above.
#[derive(Default)]
pub struct Link {
    /// Wished for in the settings.
    pub want: AtomicBool,
    /// Speak rekordbox's dialect instead of Serato's.
    pub rekordbox: AtomicBool,
    /// The display connection is open.
    pub open: AtomicBool,
    /// Counts up whenever the unit has just been switched to waveforms.
    pub gate: AtomicU32,
    pub text: Mutex<String>,
    /// Surprises to show, by deck.
    pub eggs: Mutex<Vec<(usize, crate::eggs::Egg)>>,
}

const COLS: usize = 19;
const MAX_COLS: usize = 65_000;

fn report(d: usize, cmd: u8) -> Report { let mut p = [0; 128]; p[0] = 0x10 * (d as u8 + 1); p[1] = cmd; p }
/// Minutes, seconds, milliseconds (two bytes, never 1000 or more).
fn clock(s: f64) -> [u8; 4] {
    let ms = (s.max(0.0) * 1000.0) as u32;
    let r = (ms % 1000) as u16;
    [(ms / 60_000).min(255) as u8, (ms / 1000 % 60) as u8, r as u8, (r >> 8) as u8]
}
/// Whole beats, then tenths in the upper half of a byte (seen on a real unit: 14 there reads as 1.4).
fn bpm_bytes(b: f64) -> (u8, u8) { let t = (b * 10.0).round() as u16; ((t / 10) as u8, ((t % 10) as u8) << 4) }
fn header(d: usize, len: f64) -> Report {
    let mut p = report(d, 0x30);
    p[2] = 1; p[4] = 1;
    if len > 0.0 { p[6..10].copy_from_slice(&clock(len)); }
    p
}
/// Three reports that set up the pad area, with its title.
fn labels(d: usize) -> [Report; 3] {
    let mut o: [Report; 3] = std::array::from_fn(|i| { let mut p = report(d, 0x39); p[2] = i as u8 + 1; p[4] = 3; p });
    o[0][7..14].copy_from_slice(b"HOT CUE");
    // One marker per pad, every 32 bytes through the joined payload.
    for (k, i, v) in [(0, 37, 0x3f), (0, 68, 2), (0, 69, 0x3f), (0, 100, 2), (0, 101, 0x3f), (1, 10, 2), (1, 11, 0x3f), (1, 42, 2), (1, 43, 0x3f), (1, 74, 2), (1, 75, 0x3f), (1, 106, 2), (1, 107, 0x3f), (2, 16, 2), (2, 17, 0x3f), (2, 48, 2)] { o[k][i] = v; }
    o
}
fn picture(d: usize, jpg: &[u8]) -> Vec<Report> {
    if jpg.is_empty() || jpg.len() > ART_MAX { return vec![]; }
    let (first, rest) = jpg.split_at(jpg.len().min(119));
    let n = 1 + rest.len().div_ceil(122);
    let mut p = report(d, 0x33);
    p[2] = 1; p[4] = n as u8;
    p[6..8].copy_from_slice(&(jpg.len() as u16).to_le_bytes());
    p[9..9 + first.len()].copy_from_slice(first);
    let mut out = vec![p];
    for (i, c) in rest.chunks(122).enumerate() {
        let mut p = report(d, 0x33);
        p[2] = i as u8 + 2; p[4] = n as u8;
        p[6..6 + c.len()].copy_from_slice(c);
        out.push(p);
    }
    out
}
fn count(d: usize, n: usize) -> Report { let mut p = report(d, 0x35); p[2..4].copy_from_slice(&(n as u16).to_le_bytes()); p }
fn columns(d: usize, at: usize, w: &[u16]) -> Report {
    let mut p = report(d, 0x36);
    p[6] = COLS as u8;
    p[10..14].copy_from_slice(&(at as u32).to_le_bytes());
    for (i, c) in w.iter().skip(at).take(COLS).enumerate() { p[14 + 2 * i..16 + 2 * i].copy_from_slice(&c.to_le_bytes()); }
    p
}

/// How beat lines are drawn into a waveform.
#[derive(Clone, Copy, PartialEq)]
enum Lines { None, /** One column each: Serato's dialect shows every column. */ Fine, /** For rekordbox's, which shows only about every sixth. */ Wide }
/// The waveform as the unit wants it, evenly spread over the whole track, with
/// the beat grid drawn in: the unit shows no lines of its own.
pub fn wave(t: &Track) -> Vec<u16> { shape(t, MAX_COLS, Lines::Fine) }
/// The loudest music's height next to wide beat lines, which have 31.
const TALLEST: u16 = 20;
/// Columns that surely reach the unit's picture. Seen on a real one: of lines
/// three columns wide, about half were missing, in runs.
const SEEN: i64 = 7;
fn shape(t: &Track, most: usize, lines: Lines) -> Vec<u16> {
    const WHITE: u16 = 0x1FF << 7;
    const RED: u16 = 7 << 13 | 31 << 2;
    const RAMP: [u8; 8] = [0, 42, 80, 120, 160, 200, 230, 255];
    let level = |c: u8| (0..8).min_by_key(|k| RAMP[*k].abs_diff(c)).unwrap() as u16;
    let len = t.len_s();
    let n = ((len * WAVE_HZ) as usize).min(most);
    if n == 0 { return vec![]; }
    let hz = n as f64 / len;
    let mut o: Vec<u16> = (0..n).map(|i| {
        let a = (i as f64 / hz - t.wave_off) * WAVE_HZ;
        let b = a + WAVE_HZ / hz;
        if b < 1.0 || t.wave.is_empty() { return 0; }
        let a = a.max(0.0) as usize;
        if a >= t.wave.len() { return 0; }
        let c = t.wave[a..(b as usize).clamp(a + 1, t.wave.len().max(a + 1)).min(t.wave.len())].iter().max_by_key(|c| c[3]).unwrap();
        // With beat lines the music stays a little lower, so that they stand out above and below it.
        let h = c[3] as u16 >> 3;
        level(c[0]) << 13 | level(c[1]) << 10 | level(c[2]) << 7 | (if lines == Lines::Wide { (h * TALLEST + 15) / 31 } else { h }) << 2
    }).collect();
    let g = &t.meta.grid;
    if lines != Lines::None && !g.is_empty() {
        let mut k = g.beat_at(0.0).ceil() as i64;
        loop {
            let i = (g.time_of(k as f64) * hz).round();
            if i >= n as f64 || k > 60_000 { break; }
            let bar = g.is_downbeat(k);
            if lines == Lines::Fine {
                if i >= 0.0 { let i = i as usize; o[i] = if bar { RED } else { WHITE | ((o[i] >> 2) & 31).max(14) << 2 }; }
            } else {
                // The line, a bar's a little wider, with a dark gap on both sides.
                let (half, c) = if bar { (SEEN / 2 + 1, RED) } else { (SEEN / 2, WHITE | 31 << 2) };
                for j in -half - SEEN..=half + SEEN {
                    let at = i as i64 + j;
                    if (0..n as i64).contains(&at) { o[at as usize] = if j.abs() <= half { c } else { 0 }; }
                }
            }
            k += 1;
        }
    }
    o
}

/// A column in orange, as high as it gets.
const LOOP_MARK: u16 = 7 << 13 | 3 << 10 | 31 << 2;

/// The playhead and all numbers on the display.
fn state(d: usize, s: &DeckState, t: &Track, bpm: Option<f64>, now: f64) -> Report {
    let mut p = report(d, 0x27);
    p[2..5].copy_from_slice(&[0xB4, 0x88, 0x01]);
    // The unit counts in seconds as heard, at the current tempo.
    let k = s.tempo.max(0.05);
    let at = s.pos_at(now).max(0.0) / k;
    p[5..9].copy_from_slice(&clock(at));
    p[9..13].copy_from_slice(&clock(t.len_s() / k));
    if let Some(b) = bpm.filter(|b| *b < 255.9) { (p[13], p[14]) = bpm_bytes(b); }
    p[15] = 1;
    p[16..18].copy_from_slice(&(((k - 1.0) * 10_000.0).round().clamp(-32768.0, 32767.0) as i16).to_le_bytes());
    p[19] = 0x07; p[20] = 0x0E;
    // The loop as two times in milliseconds, three bytes each; 0x80 on top says "none".
    p[25] = 0x80;
    if let Some((a, b)) = s.looping {
        p[2] |= 0x08;
        for (i, x) in [(23, a), (26, b)] { p[i..i + 3].copy_from_slice(&((x.max(0.0) / k * 1000.0) as u32).min(0x7F_FFFF).to_le_bytes()[..3]); }
    }
    // The needle, in tenths of a degree.
    p[21..23].copy_from_slice(&(((at / 1.8).fract() * 3600.0) as u16).min(3599).to_le_bytes());
    p[29] = 0x80 + crate::midi::key_number(&t.meta.key);
    // Key shift, counted as in the unit's MIDI list: 13 is the original key.
    p[30] = (13 + s.key as i32).clamp(1, 25) as u8;
    p[31] = [2, 1, 4, 3][d];
    p[32] = 0xAD; p[33] = 0x05;
    p
}

/// The number for a loop's length, read off a real DDJ-FLX10: 4 = 1/64 beat,
/// 5 = 1/32, 6 = 1/16, 7 = 1/8, 8 = 1/4, 10 = 1/2, 12 = 1, 14 = 4, 15 = 8, 18 = 64.
fn loop_code(s: &DeckState, t: &Track) -> Option<u8> {
    let g = &t.meta.grid;
    let (a, b) = s.looping.filter(|_| !g.is_empty())?;
    Some(match (g.beat_at(b) - g.beat_at(a)).max(1e-3).log2().round() as i32 { n if n >= 0 => 12 + n.min(9), -1 => 10, n => (10 + n).max(4) } as u8)
}

// ---- rekordbox's dialect -------------------------------------------------------
// Worked out from recordings by Lou (MIXXX-FLX10) and Veezuhz, and from cccgi's
// description of its fields (RPi-DJ). Here the unit draws beats, cue and loop itself.

fn ms24(s: f64) -> [u8; 3] { let b = ((s.max(0.0) * 1000.0) as u32).min(0x7F_FFFF).to_le_bytes(); [b[0], b[1], b[2]] }
/// A long message in parts: number and count, then 122 bytes each.
fn parts(d: usize, cmd: u8, data: &[u8]) -> Vec<Report> {
    let n = data.len().div_ceil(122) as u16;
    data.chunks(122).enumerate().map(|(i, c)| {
        let mut p = report(d, cmd);
        p[2..4].copy_from_slice(&(i as u16 + 1).to_le_bytes());
        p[4..6].copy_from_slice(&n.to_le_bytes());
        p[6..6 + c.len()].copy_from_slice(c);
        p
    }).collect()
}
fn rb_wave(d: usize, w: &[u16]) -> Vec<Report> {
    let mut o = (w.len() as u32).to_le_bytes().to_vec();
    o.extend(w.iter().flat_map(|c| c.to_le_bytes()));
    parts(d, 0x2E, &o)
}
/// The whole track in 1200 columns, two to an entry. How colours are packed is a guess.
fn rb_overview(d: usize, w: &[u16]) -> Vec<Report> {
    let mut o = vec![0xC0];
    let col = |k: usize| {
        let a = k * w.len() / 1200;
        let b = ((k + 1) * w.len() / 1200).max(a + 1).min(w.len());
        let c = w.get(a..b).and_then(|x| x.iter().copied().max_by_key(|c| c >> 2 & 31)).unwrap_or(0);
        let rgb = (c >> 13) << 13 | (c >> 10 & 7) << 8 | (c >> 7 & 7) << 2;
        (rgb.to_le_bytes(), ((c >> 2 & 31) * 2) as u8)
    };
    for i in 0..600 { let ((a, h), (b, k)) = (col(2 * i), col(2 * i + 1)); o.extend([a[0], a[1], b[0], b[1], h, k, 0]); }
    parts(d, 0x2C, &o)
}
/// The first beat of a track, counted from its grid's start, and its place in the bar.
fn first_beat(g: &Grid) -> (i64, u8) {
    let first = g.beat_at(0.0).ceil() as i64;
    let bar = (first..first + 4).find(|k| g.is_downbeat(*k)).unwrap_or(first);
    (first, ((first - bar).rem_euclid(4) + 1) as u8)
}
/// Every beat: its place in the bar and its time in milliseconds.
fn rb_grid(d: usize, t: &Track) -> Vec<Report> {
    let g = &t.meta.grid;
    let mut o = vec![0, 0];
    if !g.is_empty() {
        let (first, bar) = first_beat(g);
        let mut n = 0u16;
        while n < 12_000 {
            let s = g.time_of((first + n as i64) as f64);
            if s >= t.len_s() { break; }
            o.extend((((bar as u32 - 1 + n as u32) % 4 + 1) << 24 | ((s.max(0.0) * 1000.0).round() as u32 & 0xFF_FFFF)).to_be_bytes());
            n += 1;
        }
        o[..2].copy_from_slice(&n.to_le_bytes());
    }
    parts(d, 0x2F, &o)
}
fn rb_state(d: usize, s: &DeckState, t: &Track, bpm: Option<f64>, now: f64, master: bool) -> Report {
    let mut p = report(d, 0x21);
    p[2] = if s.playing { 0 } else { 2 };
    p[3] = 0x0A;
    // Tempo range: 1 = 6 %, 2 = 10 %, 3 = 16 %, 4 = Wide.
    let range = match s.range { r if r < 0.07 => 1, r if r < 0.11 => 2, r if r < 0.17 => 3, _ => 4 };
    // Bit 2 is MT; bit 3 is a coloured ring, probably rekordbox's separated parts.
    p[4] = range << 4 | (s.keylock as u8) << 2;
    p[5] = 0x01 | (master as u8) << 7 | (s.synced && !master) as u8 * 0x20;
    p[7] = [2, 1, 4, 3][d]; p[8] = 0x80; p[9] = 0xB4;
    p[10] = loop_code(s, t).unwrap_or(0);
    // Times as in the file: waveform and beats are counted that way, too.
    p[11..15].copy_from_slice(&clock(s.pos_at(now)));
    p[15..19].copy_from_slice(&clock(t.len_s()));
    // Whole beats in twelve bits, the lower eight first, then tenths; hundredths have their own place.
    if let Some(b) = bpm.filter(|b| *b < 999.9) {
        let h = (b * 100.0).round() as u32;
        p[21] = (h / 100) as u8; p[22] = ((h / 10 % 10) as u8) << 4 | (h / 100 >> 8) as u8; p[49] = ((h % 10) as u8) << 4;
    }
    p[23..25].copy_from_slice(&(((s.tempo - 1.0) * 10_000.0).round().clamp(-32768.0, 32767.0) as i16).to_le_bytes());
    p[27] = 0x80;
    if let Some((a, b)) = s.looping { p[9] |= 0x08; p[25..28].copy_from_slice(&ms24(a)); p[28..31].copy_from_slice(&ms24(b)); }
    p[31..34].copy_from_slice(&ms24(s.cue));
    p[43] = 0xFF; p[44] = 0xFF;
    p[55..58].copy_from_slice(&ms24(s.cue));
    p[58] = 1;
    p[60] = 0x80 | crate::midi::key_number(&t.meta.key);
    p[61] = (13 + s.key as i32).clamp(1, 25) as u8;
    p
}
fn rb_empty(d: usize) -> Report { let mut p = report(d, 0x21); p[4] = 0x20; p[5] = 1; p[8] = 0x80; p[9] = 0x10; p }

#[derive(Default)]
struct Deck { id: u64, /** The beat grid on the display, and a newer one with the time it came. */ grid: [f64; 5], newer: Option<([f64; 5], Instant)>, wave: Vec<u16>, /** The waveform without loop marks, and the loop marked now. */ plain: Vec<u16>, looped: Option<(f64, f64)>, ready: bool, queue: VecDeque<Report>, sent: Option<Instant>, trickle: Option<Instant>, last: f64, /** A surprise is loaded, or shown until then. */ fun: Option<Fun> }
#[derive(Clone, Copy, PartialEq)]
enum Fun { Loading, Until(Instant) }

/// Tells one beat grid from another, quickly enough to ask a thousand times a second.
fn mark(g: &Grid) -> [f64; 5] { [g.line.map_or(0.0, |l| l.0), g.line.map_or(0.0, |l| l.1), g.first as f64, g.beats.len() as f64, g.beats.first().copied().unwrap_or(0.0)] }
/// After a correction of the beat grid the track is sent again, once the grid has
/// been left alone for this long.
const SETTLED: Duration = Duration::from_millis(700);

/// Reports per second while a track is loaded, about.
const UPLOAD: f64 = 750.0;
impl Deck {
    /// Everything the unit wants for a track, in its order.
    fn load(&mut self, d: usize, t: &Track, art: &[u8], rb: bool) {
        self.ready = false;
        if rb {
            self.queue.push_back(header(d, t.len_s()));
            self.queue.extend(labels(d));
            self.queue.extend(picture(d, art));
            // The whole track at once: without beat lines, they would fill it.
            self.queue.extend(rb_overview(d, &shape(t, 400_000, Lines::None)));
            self.queue.extend(rb_grid(d, t));
            self.queue.extend(rb_wave(d, &self.wave));
            return;
        }
        self.queue.push_back(header(d, t.len_s()));
        self.queue.extend(labels(d));
        self.queue.extend(picture(d, art));
        for _ in 0..3 { self.queue.push_back(count(d, self.wave.len())); }
        for i in (0..self.wave.len()).step_by(COLS) { self.queue.push_back(columns(d, i, &self.wave)); }
        let mut end = report(d, 0x2F); end[2] = 1; end[4] = 1;
        self.queue.push_back(end);
    }
}
/// Decides what to send next. Has no device of its own, so it can be tested.
#[derive(Default)]
pub struct Painter { decks: [Deck; DECKS], blank: Vec<u8>, rb: bool }
impl Painter {
    /// The unit forgot everything (just switched on): start over.
    pub fn restart(&mut self) {
        if self.blank.is_empty() { self.blank = blank(); }
        for d in 0..DECKS {
            self.decks[d] = Deck::default();
            if self.rb { self.decks[d].queue.push_back(rb_empty(d)); }
            self.decks[d].queue.push_back(header(d, 0.0));
            self.decks[d].queue.extend(labels(d));
        }
    }
    /// Shows a surprise. The unit takes pictures and waveforms reliably only as
    /// a new track, so the track is loaded once more with other artwork (for the
    /// artwork view) and figures in the waveform, and afterwards as it was.
    pub fn egg(&mut self, d: usize, e: crate::eggs::Egg, v: &View, now: f64) {
        let k = &mut self.decks[d];
        let Some(tr) = &v.tracks[d] else { return };
        if !k.ready || k.fun.is_some() || !k.queue.is_empty() || k.wave.is_empty() { return; }
        let s = &v.decks[d];
        let per = k.wave.len() as f64 / tr.len_s();
        let g = &tr.meta.grid;
        // Where the playhead will be when everything has arrived.
        let pos = s.pos_at(now) + if s.playing { (k.wave.len() / COLS) as f64 / UPLOAD * s.rate } else { 0.0 };
        // One figure per beat, from the beat at the playhead on; half a second without a grid.
        let beat = |p: f64| if g.is_empty() { p * 2.0 } else { g.beat_at(p) };
        let time = |b: f64| if g.is_empty() { b / 2.0 } else { g.time_of(b) };
        // A resting deck has them on both sides of the playhead.
        let first = beat(pos).floor() - if s.playing { 1.0 } else { crate::eggs::BEATS as f64 / 2.0 };
        let col = |b: f64| ((time(b) * per).max(0.0) as usize).min(k.wave.len());
        for i in col(first)..col(first + crate::eggs::BEATS as f64) {
            let b = beat((i as f64 + 0.5) / per) - first;
            let (c, h) = crate::eggs::wave(e, b.floor() as i64, b.rem_euclid(1.0) as f32);
            k.wave[i] = c[0] << 13 | c[1] << 10 | c[2] << 7 | ((h * 31.0) as u16).min(31) << 2;
        }
        k.load(d, tr, &crate::eggs::still(e), self.rb);
        k.fun = Some(Fun::Loading);
    }
    /// The next report to send, if any is due. Playheads come first.
    pub fn next(&mut self, v: &View, now: f64, t: Instant) -> Option<Report> {
        let running = v.decks.iter().filter(|s| s.playing).count();
        for d in 0..DECKS {
            let k = &mut self.decks[d];
            let id = v.tracks[d].as_ref().map_or(0, |t| t.id);
            let grid = v.tracks[d].as_ref().map_or([0.0; 5], |t| mark(&t.meta.grid));
            if id == k.id && grid != k.grid {
                match k.newer { Some((g, at)) if g == grid => if t.duration_since(at) >= SETTLED && k.fun.is_none() { k.id = 0; }, _ => k.newer = Some((grid, t)) }
            } else { k.newer = None; }
            if id != k.id {
                *k = Deck { id, grid, ..Default::default() };
                if let Some(t) = &v.tracks[d] {
                    k.wave = if self.rb { shape(t, 400_000, Lines::Wide) } else { wave(t) };
                    k.plain = k.wave.clone();
                    k.load(d, t, if t.meta.art.is_empty() { &self.blank } else { &t.meta.art }, self.rb);
                } else { if self.rb { k.queue.push_back(rb_empty(d)); } k.queue.push_back(header(d, 0.0)); }
            }
            let (Some(tr), s) = (&v.tracks[d], &v.decks[d]) else { continue };
            let since = |x: Option<Instant>| x.map_or(Duration::MAX, |x| t.duration_since(x));
            let pos = s.pos_at(now);
            // 200 times a second for two running decks; a resting one needs few.
            let every = if pos != k.last { if running > 2 { 8 } else { 5 } } else { 100 };
            if since(k.sent) >= Duration::from_millis(every) {
                (k.sent, k.last) = (Some(t), pos);
                let mut r = if self.rb { rb_state(d, s, tr, v.bpm[d], now, (v.mix[LEADER].v * 8.0).round() as usize == d) } else { state(d, s, tr, v.bpm[d], now) };
                // The second waveform: the deck in front on the other side.
                r[if self.rb { 7 } else { 31 }] = v.front[(d + 1) % 2] as u8 + 1;
                return Some(r);
            }
            match k.fun {
                Some(Fun::Loading) if k.queue.is_empty() => k.fun = Some(Fun::Until(t + Duration::from_millis(4500))),
                // Over: the track as it really is, from the start.
                Some(Fun::Until(u)) if t >= u => { k.id = 0; return self.next(v, now, t); }
                _ => {}
            }
            // In rekordbox's dialect the unit keeps the waveform and draws the loop itself.
            if self.rb { continue; }
            // The ends of a loop as orange lines in the waveform.
            if k.ready && k.fun.is_none() && k.queue.is_empty() && s.looping != k.looped && !k.wave.is_empty() {
                let per = k.wave.len() as f64 / tr.len_s();
                let ends = |l: Option<(f64, f64)>| l.map_or(vec![], |(a, b)| vec![(a * per) as usize, (b * per) as usize]);
                let (old, new) = (ends(k.looped), ends(s.looping));
                let wide = 3;
                let mut touched: Vec<usize> = vec![];
                for (list, mark) in [(&old, false), (&new, true)] {
                    for at in list.iter() { for i in *at..(*at + wide).min(k.wave.len()) { k.wave[i] = if mark { LOOP_MARK } else { k.plain[i] }; touched.push(i / COLS * COLS); } }
                }
                touched.sort(); touched.dedup();
                k.looped = s.looping;
                for at in touched { k.queue.push_back(columns(d, at, &k.wave)); }
            }
            // Without this the unit drops the waveform after about a minute.
            if k.ready && k.queue.is_empty() && since(k.trickle) >= Duration::from_millis(125) {
                k.trickle = Some(t);
                let at = (pos / tr.len_s() * k.wave.len() as f64).clamp(0.0, k.wave.len().saturating_sub(COLS) as f64) as usize;
                return Some(columns(d, at, &k.wave));
            }
        }
        for k in &mut self.decks {
            if let Some(p) = k.queue.pop_front() { k.ready |= k.queue.is_empty() && !k.wave.is_empty(); return Some(p); }
        }
        None
    }
}
/// A plain dark picture, so a track without artwork does not keep the last one's.
fn blank() -> Vec<u8> {
    let i = image::RgbImage::from_fn(240, 240, |x, y| {
        let r = ((x as f32 - 119.5).powi(2) + (y as f32 - 119.5).powi(2)).sqrt();
        image::Rgb(if r < 8.0 || (84.0..86.0).contains(&r) { [90; 3] } else { [22; 3] })
    });
    let mut o = vec![];
    let _ = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut o, 70).encode_image(&i);
    o
}

#[cfg(windows)]
pub fn start(link: Arc<Link>, view: Arc<Mutex<View>>, clock: Arc<Clock>) {
    let _ = std::thread::Builder::new().name("jog displays".into()).spawn(move || {
        let say = |s: String| *link.text.lock() = s;
        let Ok(mut api) = hidapi::HidApi::new() else { return say("Windows gave no access to the displays".into()) };
        loop {
            link.open.store(false, Relaxed);
            std::thread::sleep(Duration::from_millis(1500));
            if !link.want.load(Relaxed) { say("Off".into()); continue; }
            api.reset_devices().ok();
            if api.add_devices(0x2B73, 0x0041).is_err() { continue; }
            // The unit has several connections; the displays are number 5.
            let found: Vec<_> = api.device_list().cloned().collect();
            let Some(i) = found.iter().find(|i| i.interface_number() == 5).or(found.first()) else { say("No DDJ-FLX10 displays found".into()); continue };
            let dev = match i.open_device(&api) { Ok(d) => d, Err(e) => { say(format!("The displays could not be opened: {e}")); continue } };
            let gate = link.gate.load(Relaxed);
            link.open.store(true, Relaxed);
            say("Switching on".into());
            // The MIDI thread now asks the unit to show waveforms.
            let until = Instant::now() + Duration::from_secs(5);
            while link.gate.load(Relaxed) == gate && Instant::now() < until { std::thread::sleep(Duration::from_millis(10)); }
            if link.gate.load(Relaxed) == gate { say("The unit's MIDI connection is not ready".into()); continue; }
            let rb = link.rekordbox.load(Relaxed);
            let mut p = Painter { rb, ..Default::default() };
            let mut gate = gate;
            let (mut n, mut slow, mut told) = (0u32, 0f64, Instant::now());
            // Another dialect: leave and start afresh.
            while link.want.load(Relaxed) && link.rekordbox.load(Relaxed) == rb {
                let g = link.gate.load(Relaxed);
                if g != gate { gate = g; std::thread::sleep(Duration::from_millis(200)); p.restart(); }
                let v = view.lock().clone();
                for (d, e) in link.eggs.lock().drain(..) { p.egg(d, e, &v, clock.session()); }
                // A few reports per look at the state; each write waits for the unit.
                let mut idle = true;
                for _ in 0..4 {
                    let t = Instant::now();
                    let Some(r) = p.next(&v, clock.session(), t) else { break };
                    idle = false;
                    let mut b = [0u8; 129];
                    b[1..].copy_from_slice(&r);
                    if let Err(e) = dev.write(&b) { say(format!("Connection lost: {e}")); link.open.store(false, Relaxed); }
                    slow = slow.max(t.elapsed().as_secs_f64() * 1000.0);
                    n += 1;
                }
                if !link.open.load(Relaxed) { break; }
                if told.elapsed().as_secs() >= 2 { say(format!("On, {} messages a second, slowest {slow:.0} ms", n / 2)); (n, slow, told) = (0, 0.0, Instant::now()); }
                if idle { std::thread::sleep(Duration::from_millis(1)); }
            }
        }
    });
}
#[cfg(not(windows))]
pub fn start(_: Arc<Link>, _: Arc<Mutex<View>>, _: Arc<Clock>) {}

#[cfg(test)]
mod tests {
    use super::*;
    fn track() -> TrackRef {
        let w: Vec<[u8; 4]> = (0..150 * 60).map(|i| [255, 0, 0, (i % 255) as u8]).collect();
        Arc::new(Track { id: 9, meta: TrackMeta { key: "8A".into(), grid: Grid::constant(120.0, 0.5, 60.0), art: vec![7; 1000], ..Default::default() }, rate: 1000.0, audio: vec![0.0; 120_000].into(), wave: w.into(), wave_off: 0.0, onsets: Default::default(), first_sound: 0.0, fine: Default::default() })
    }
    #[test]
    fn waveform_carries_the_beats() {
        let w = wave(&track());
        assert_eq!(w.len(), 9000);
        assert_eq!(w[75], 7 << 13 | 31 << 2, "bar line at 0.5 s");
        assert_eq!(w[150] >> 7, 0x1FF, "white beat at 1.0 s");
        assert_eq!(w[100] >> 13, 7); assert_eq!((w[100] >> 2) & 31, 100 >> 3);
    }
    #[test]
    fn uploads_once_and_keeps_the_playhead_going() {
        let tr = track();
        let mut v = crate::node::blank_view();
        v.tracks[1] = Some(tr.clone());
        v.decks[1] = DeckState { track: 9, pos: 61.25 - 60.0, playing: true, rate: 1.05, tempo: 1.05, ..Default::default() };
        v.bpm[1] = Some(126.0);
        let mut p = Painter::default();
        p.restart();
        let t0 = Instant::now();
        let mut seen: Vec<Report> = vec![];
        // One report per millisecond, as the unit takes them.
        for ms in 0..3000 { if let Some(r) = p.next(&v, ms as f64 / 1000.0, t0 + Duration::from_millis(ms)) { seen.push(r); } }
        let of = |c: u8| seen.iter().filter(|r| r[0] == 0x20 && r[1] == c).collect::<Vec<_>>();
        assert!(of(0x27).len() > 560, "{}", of(0x27).len());
        // Every column arrives, in order.
        let mut got = vec![0u16; 9000 + COLS];
        for r in of(0x36).iter().take(9000usize.div_ceil(COLS)) { let a = u32::from_le_bytes(r[10..14].try_into().unwrap()) as usize; for i in 0..COLS { got[a + i] = u16::from_le_bytes([r[14 + 2 * i], r[15 + 2 * i]]); } }
        assert_eq!(&got[..9000], &wave(&tr)[..]);
        let mut jpg = vec![];
        for (i, r) in of(0x33).iter().enumerate() { assert_eq!((r[2] as usize, r[4]), (i + 1, 9)); jpg.extend_from_slice(if i == 0 { &r[9..128] } else { &r[6..128] }); }
        assert_eq!(&jpg[..1000], &[7u8; 1000]);
        let r = of(0x27)[0];
        assert_eq!((r[5], r[6], u16::from_le_bytes([r[7], r[8]])), (0, 1, 190), "1.25 s of track are 1.19 s at +5%");
        assert_eq!((r[13], r[14], i16::from_le_bytes([r[16], r[17]]), r[29]), (126, 0, 500, 0x82));
        assert!(of(0x27).iter().all(|r| u16::from_le_bytes([r[7], r[8]]) < 1000));
        // The needle only ever moves forward.
        let n: Vec<f64> = of(0x27).iter().map(|r| u16::from_le_bytes([r[21], r[22]]) as f64).collect();
        assert!(n.windows(2).all(|w| (w[1] - w[0]).rem_euclid(3600.0) < 40.0));
    }
    #[test]
    fn a_surprise_runs_through_the_waveform() {
        let tr = track();
        let plain = wave(&tr);
        for (e, playing) in [(crate::eggs::Egg::Wink, true), (crate::eggs::Egg::HighFive, false), (crate::eggs::Egg::Acid, true)] {
            let mut v = crate::node::blank_view();
            v.tracks[0] = Some(tr.clone());
            v.decks[0] = DeckState { track: 9, playing, rate: playing as u8 as f64, pos: 5.0, looping: (!playing).then_some((5.0, 6.0)), ..Default::default() };
            let mut p = Painter::default();
            p.restart();
            let t0 = Instant::now();
            let mut held = std::collections::HashMap::new();
            let (mut kinds, mut states) = (vec![], 0);
            for ms in 0..20_000u64 {
                let (now, t) = (ms as f64 / 1000.0, t0 + Duration::from_millis(ms));
                if ms == 3000 { p.egg(0, e, &v, now); }
                if let Some(r) = p.next(&v, now, t) {
                    if ms > 3000 { kinds.push(r[1]); states += (r[1] == 0x27) as u32; }
                    if r[1] == 0x36 { let at = u32::from_le_bytes(r[10..14].try_into().unwrap()) as usize; for i in 0..COLS { held.insert(at + i, u16::from_le_bytes([r[14 + 2 * i], r[15 + 2 * i]])); } }
                }
                let changed = plain.iter().enumerate().filter(|(i, c)| held.get(i) != Some(c)).count();
                if ms == 6000 {
                    assert!(changed > 200, "{e:?}: {changed} columns drawn");
                    // They are where the playhead is by now.
                    let at = (v.decks[0].pos_at(now) * plain.len() as f64 / tr.len_s()) as usize;
                    assert!((at..at + 150).any(|i| held.get(&i) != Some(&plain[i])), "{e:?} at the playhead");
                }
                if ms == 19_900 { assert_eq!(changed, if playing { 0 } else { 6 }, "{e:?}: only the loop marks are left"); }
            }
            // Two whole loads: with the surprise, and as before.
            let n = |c: u8| kinds.iter().filter(|k| **k == c).count();
            assert_eq!((n(0x30), n(0x35), n(0x2F)), (2, 6, 2));
            assert!(n(0x33) >= 2 && states > if playing { 2000 } else { 100 }, "the playhead kept going");
        }
    }
    #[test]
    fn loops_show_on_the_platter() {
        let tr = track();
        let mut v = crate::node::blank_view();
        v.tracks[0] = Some(tr.clone());
        v.decks[0] = DeckState { track: 9, playing: true, rate: 1.0, ..Default::default() };
        let mut p = Painter::default();
        p.restart();
        let t0 = Instant::now();
        let ms24 = |r: &Report, i: usize| u32::from_le_bytes([r[i], r[i + 1], r[i + 2], 0]);
        let plain = wave(&tr);
        let mut held = std::collections::HashMap::new();
        for ms in 0..6000u64 {
            v.decks[0].looping = match ms { 3000..=3999 => Some((2.0, 4.0)), 4000..=4999 => Some((2.0, 3.0)), _ => None };
            let Some(r) = p.next(&v, ms as f64 / 1000.0, t0 + Duration::from_millis(ms)) else { continue };
            if r[1] == 0x27 {
                match v.decks[0].looping {
                    Some((a, b)) => assert_eq!((r[2], ms24(&r, 23), ms24(&r, 26)), (0xBC, (a * 1000.0) as u32, (b * 1000.0) as u32)),
                    None => assert_eq!((r[2], &r[23..29]), (0xB4, &[0, 0, 0x80, 0, 0, 0][..])),
                }
            }
            // What the unit has in memory after every upload.
            if r[1] == 0x36 { let at = u32::from_le_bytes(r[10..14].try_into().unwrap()) as usize; for i in 0..COLS { held.insert(at + i, u16::from_le_bytes([r[14 + 2 * i], r[15 + 2 * i]])); } }
            let per = plain.len() as f64 / tr.len_s();
            let marks = |held: &std::collections::HashMap<usize, u16>, s: f64| held.get(&((s * per) as usize)) == Some(&LOOP_MARK);
            if ms == 3900 { assert!(marks(&held, 2.0) && marks(&held, 4.0)); }
            if ms == 4900 { assert!(marks(&held, 2.0) && marks(&held, 3.0) && !marks(&held, 4.0)); }
            if ms == 5900 { assert!(plain.iter().enumerate().all(|(i, c)| held.get(&i) == Some(c)), "the waveform is whole again"); }
        }
    }
    /// Against a recording of rekordbox itself (Veezuhz): deck 1, 2:38.818 long, 124 BPM.
    #[test]
    fn speaks_like_rekordbox() {
        let real = [0x10, 0x21, 0x00, 0x0a, 0x2c, 0x01, 0x00, 0x02, 0x80, 0xb4, 0x00, 0x00, 0x00, 0x02, 0x00, 0x02,
            0x26, 0x32, 0x03, 0x00, 0x00, 0x7c, 0x00, 0x03, 0x00, 0x00, 0x00, 0x80, 0x00, 0x00, 0x00, 0x02,
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 0, 0, 0,
            0x00, 0x30, 0, 0, 0, 0, 0, 0x02, 0, 0, 0x01, 0x00, 0x85, 0x0d, 0, 0u8];
        let g = Grid::constant(124.0, 0.002, 158.8);
        let key = (1..=12).flat_map(|n| [format!("{n}A"), format!("{n}B")]).find(|k| crate::midi::key_number(k) == 5).unwrap();
        let t = Track { audio: vec![0.0; 158_818 * 2].into(), meta: TrackMeta { key, grid: g, ..Default::default() }, ..Arc::try_unwrap(track()).ok().unwrap() };
        let s = DeckState { track: 9, pos: 0.0022, cue: 0.0022, playing: true, tempo: 1.0003, range: 0.10, keylock: true, ..Default::default() };
        let mut p = rb_state(0, &s, &t, Some(124.03), 0.0, false);
        p[4] |= 8; // The coloured ring was on.
        for i in 0..64 { assert_eq!(p[i], real[i], "byte {i}"); }
        // The sizes in the same recordings.
        assert_eq!(rb_wave(0, &vec![0; 58130]).len(), 0x3B9);
        assert_eq!(&rb_wave(0, &vec![0; 58130])[0][..10], &[0x10, 0x2e, 1, 0, 0xb9, 3, 0x12, 0xe3, 0, 0]);
        assert_eq!(rb_overview(0, &[0; 5000]).len(), 0x23);
        assert_eq!(rb_overview(0, &[]).len(), 0x23);
        // Seen on a real unit: 395.5 and 128.53 BPM, MASTER, SYNC.
        let b = |x| { let p = rb_state(0, &s, &t, Some(x), 0.0, true); [p[21], p[22], p[49], p[5]] };
        assert_eq!((b(395.5), b(128.53)), ([139, 0x51, 0, 0x81], [128, 0x50, 0x30, 0x81]));
        // Ranges and a loop.
        for (r, n) in [(0.06, 1), (0.10, 2), (0.16, 3), (1.0, 4)] { assert_eq!(rb_state(0, &DeckState { range: r, ..s }, &t, None, 0.0, false)[4] >> 4, n); }
        let l = rb_state(0, &DeckState { looping: Some((1.0, 2.5)), ..s }, &t, None, 0.0, false);
        assert_eq!((&l[25..31], l[9]), (&[0xE8, 0x03, 0, 0xC4, 0x09, 0][..], 0xBC));
        for (beats, n) in [(1.0 / 64.0, 4), (1.0 / 32.0, 5), (1.0 / 16.0, 6), (0.125, 7), (0.25, 8), (0.5, 10), (1.0, 12), (2.0, 13), (4.0, 14), (8.0, 15), (64.0, 18)] {
            let g = &t.meta.grid;
            assert_eq!(rb_state(0, &DeckState { looping: Some((g.time_of(4.0), g.time_of(4.0 + beats))), ..s }, &t, None, 0.0, false)[10], n, "{beats} beats");
        }
    }
    #[test]
    fn a_whole_track_in_rekordboxs_dialect() {
        let tr = track();
        let mut v = crate::node::blank_view();
        v.tracks[0] = Some(tr.clone());
        v.decks[0] = DeckState { track: 9, playing: true, rate: 1.0, ..Default::default() };
        let mut p = Painter { rb: true, ..Default::default() };
        p.restart();
        let t0 = Instant::now();
        let got: Vec<Report> = (0..3000).filter_map(|ms| p.next(&v, ms as f64 / 1000.0, t0 + Duration::from_millis(ms))).filter(|r| r[0] == 0x10).collect();
        assert!(got.iter().all(|r| ![0x27, 0x35, 0x36].contains(&r[1])), "nothing in the other dialect");
        let whole = |c: u8| got.iter().filter(|r| r[1] == c).flat_map(|r| r[6..].to_vec()).collect::<Vec<u8>>();
        let w = whole(0x2E);
        assert_eq!(u32::from_le_bytes(w[..4].try_into().unwrap()), 9000);
        // The bar at 0.5 s as a red line, the next beat as a white one; none in the overview.
        let col = |i: usize| u16::from_le_bytes([w[4 + 2 * i], w[5 + 2 * i]]);
        assert_eq!((col(75), col(150) >> 7), (7 << 13 | 31 << 2, 0x1FF));
        assert_eq!(whole(0x2C), rb_overview(0, &shape(&tr, 400_000, Lines::None)).iter().flat_map(|r| r[6..].to_vec()).collect::<Vec<u8>>());
        let g = whole(0x2F);
        assert_eq!(u16::from_le_bytes([g[0], g[1]]), 120);
        assert_eq!((&g[2..6], &g[6..10], &g[10..14]), (&[4, 0, 0, 0][..], &[1, 0, 0x01, 0xF4][..], &[2, 0, 0x03, 0xE8][..]), "0 s, then the bar at 0.5 s");
        assert!(got.iter().filter(|r| r[1] == 0x21).count() > 500);
    }
    #[test]
    fn beat_lines_stand_out_of_the_loudest_music() {
        let t = Track { wave: vec![[255, 200, 100, 255]; 9000].into(), ..Arc::try_unwrap(track()).ok().unwrap() };
        let w = shape(&t, 400_000, Lines::Wide);
        // Without the first beat, which the start of the track cuts in half.
        // Whatever columns the unit picks, up to every seventh: each beat has its line, and dark beside it.
        for step in 1..=7 { for from in 0..step {
            let seen: Vec<u16> = w.iter().skip(30 + from).step_by(step).copied().collect();
            let mut runs: Vec<(u16, usize)> = vec![];
            for c in seen { match runs.last_mut() { Some((l, n)) if *l == c => *n += 1, _ => runs.push((c, 1)) } }
            let lines: Vec<(usize, u16)> = runs.iter().enumerate().filter(|(_, (c, _))| c >> 2 & 31 == 31).map(|(i, (c, _))| (i, *c)).collect();
            assert_eq!(lines.len(), 119, "every {step}. column from {from}");
            assert!(lines.iter().skip(1).all(|(i, _)| runs[i - 1].0 == 0 && runs[i + 1].0 == 0));
            assert_eq!(lines.iter().filter(|(_, c)| c >> 7 == 7 << 6).count(), 30, "red bars");
        } }
        assert!(w.iter().all(|c| [0, TALLEST, 31].contains(&(c >> 2 & 31))));
        assert!(shape(&t, 400_000, Lines::None).iter().all(|c| c >> 2 & 31 == 31), "the overview keeps its height");
    }
    #[test]
    fn each_platter_shows_the_other_side_too() {
        for (rb, at) in [(true, 7), (false, 31)] {
            let mut v = crate::node::blank_view();
            for d in 0..DECKS { v.tracks[d] = Some(track()); v.decks[d] = DeckState { track: 9, playing: true, rate: 1.0, ..Default::default() }; }
            for (front, want) in [([0, 1], [2, 1, 2, 1]), ([2, 1], [2, 3, 2, 3]), ([0, 3], [4, 1, 4, 1])] {
                v.front = front;
                let mut p = Painter { rb, ..Default::default() };
                p.restart();
                let t0 = Instant::now();
                let got: Vec<Report> = (0..500).filter_map(|ms| p.next(&v, ms as f64 / 1000.0, t0 + Duration::from_millis(ms))).filter(|r| r[1] == if rb { 0x21 } else { 0x27 } && r[if rb { 3 } else { 2 }] != 0).collect();
                for d in 0..DECKS {
                    let mine: Vec<u8> = got.iter().filter(|r| r[0] == 0x10 * (d as u8 + 1)).map(|r| r[at]).collect();
                    assert!(!mine.is_empty() && mine.iter().all(|x| *x == want[d]), "deck {} with {front:?}: {mine:?}", d + 1);
                }
            }
        }
    }
    #[test]
    fn bpm_in_tenths() { assert_eq!((bpm_bytes(139.89), bpm_bytes(144.4), bpm_bytes(127.96)), ((139, 0x90), (144, 0x40), (128, 0))); }
}
