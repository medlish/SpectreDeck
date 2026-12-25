//! Beat FX and Sound Color FX, after rekordbox's descriptions in the DDJ-FLX10
//! manual. The code is our own. Runs on the sound thread: no allocation.
//! Everything periodic follows the beat grid, so both DJs hear the same.
use std::f32::consts::{PI, TAU};

pub const NAMES: [&str; 14] = ["LOW CUT ECHO", "ECHO", "MT DELAY", "SPIRAL", "REVERB", "TRANS", "ENIGMA JET", "FLANGER", "PHASER", "STRETCH", "SLIP ROLL", "ROLL", "MOBIUS SAW", "MOBIUS TRI"];
pub const COLORS: [&str; 6] = ["SPACE", "DUB ECHO", "CRUSH", "PITCH", "NOISE", "FILTER"];
/// Number of the filter among the colour effects, and of "none".
pub const FILTER: usize = 5;
pub const NONE: usize = 7;
/// Channel number that stands for the master.
pub const MASTER: usize = 4;

const B16: [f32; 9] = [0.0625, 0.125, 0.25, 0.5, 1.0, 2.0, 4.0, 8.0, 16.0];
const B64: [f32; 11] = [0.0625, 0.125, 0.25, 0.5, 1.0, 2.0, 4.0, 8.0, 16.0, 32.0, 64.0];
const SIGNED: [f32; 22] = [-64.0, -32.0, -16.0, -8.0, -4.0, -2.0, -1.0, -0.5, -0.25, -0.125, -0.0625, 0.0625, 0.125, 0.25, 0.5, 1.0, 2.0, 4.0, 8.0, 16.0, 32.0, 64.0];
const SIZE: [f32; 7] = [1.0, 10.0, 25.0, 50.0, 75.0, 90.0, 100.0];
/// The values the BEAT buttons step through, and where they start.
pub fn beats(kind: usize) -> &'static [f32] { match kind { 4 => &SIZE, 6 | 12 | 13 => &SIGNED, 7 | 8 => &B64, _ => &B16 } }
pub fn first_beat(kind: usize) -> usize { match kind { 4 => 3, 6 | 12 | 13 => 15, _ => 4 } }
/// As shown on screen and on the controller's effect display.
pub fn beat_text(kind: usize, i: usize) -> String {
    let l = beats(kind);
    let v = l[i.min(l.len() - 1)];
    if kind == 4 { return format!("{v:.0}%"); }
    let a = v.abs();
    let sign = if v < 0.0 { "-" } else if l.len() == SIGNED.len() { "+" } else { "" };
    if a < 1.0 { format!("{sign}1/{:.0}", 1.0 / a) } else { format!("{sign}{a:.0}") }
}

type S2 = [f32; 2];
fn add(a: S2, b: S2, g: f32) -> S2 { [a[0] + b[0] * g, a[1] + b[1] * g] }
fn mix(a: S2, b: S2, m: f32) -> S2 { [a[0] + (b[0] - a[0]) * m, a[1] + (b[1] - a[1]) * m] }
fn soft(x: f32) -> f32 { if x.abs() < 0.9 { x } else { x.signum() * (0.9 + 0.3 * ((x.abs() - 0.9) / 0.3).tanh()) } }

/// Sound of the recent past. Anything from before `from` counts as silence, so
/// starting afresh costs nothing.
struct Ring { b: Vec<S2>, n: usize, from: usize }
impl Ring {
    fn new(bits: u32) -> Self { Self { b: vec![[0.0; 2]; 1 << bits], n: 1 << bits, from: 1 << bits } }
    fn clear(&mut self) { self.from = self.n; }
    #[inline]
    fn put(&mut self, x: S2) { let m = self.b.len() - 1; self.b[self.n & m] = [soft(x[0]), soft(x[1])]; self.n += 1; }
    #[inline]
    fn abs(&self, p: f64) -> S2 {
        let i = p.max(0.0) as usize;
        let f = (p - i as f64) as f32;
        let g = |i: usize| if i < self.from || i >= self.n || self.n - i > self.b.len() { [0.0; 2] } else { self.b[i & (self.b.len() - 1)] };
        mix(g(i), g(i + 1), f)
    }
    /// `d` frames ago. Call before `put`.
    #[inline]
    fn ago(&self, d: f64) -> S2 { self.abs(self.n as f64 - d.clamp(1.0, self.b.len() as f64 - 4.0)) }
}

/// One-pole splits: cheap, and gentle enough for effect sends.
#[derive(Default, Clone, Copy)]
struct Pole([f32; 2]);
impl Pole {
    fn low(&mut self, x: S2, k: f32) -> S2 { for c in 0..2 { self.0[c] += (x[c] - self.0[c]) * k; } self.0 }
    fn high(&mut self, x: S2, k: f32) -> S2 { let l = self.low(x, k); [x[0] - l[0], x[1] - l[1]] }
}
fn pole(hz: f32, sr: f32) -> f32 { 1.0 - (-TAU * hz / sr).exp() }

/// A room (after Freeverb: combs, then all-passes).
struct Verb { sr: f32, size: f32, fb: [f32; 8], gain: f32, comb: Vec<(Vec<S2>, usize, S2)>, all: Vec<(Vec<S2>, usize)> }
impl Verb {
    fn new(sr: f32) -> Self {
        let k = sr / 44100.0;
        Self {
            sr, size: -1.0, fb: [0.0; 8], gain: 1.0,
            comb: [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617].map(|n| (vec![[0.0; 2]; (n as f32 * k) as usize], 0, [0.0; 2])).into(),
            all: [556, 441, 341, 225].map(|n| (vec![[0.0; 2]; (n as f32 * k) as usize], 0)).into(),
        }
    }
    fn clear(&mut self) { for c in &mut self.comb { c.0.fill([0.0; 2]); c.2 = [0.0; 2]; } for a in &mut self.all { a.0.fill([0.0; 2]); } }
    /// Seconds until the sound has died away (60 dB), for `size` 0..1.
    pub fn seconds(size: f32) -> f32 { 0.3 * 30f32.powf(size.clamp(0.0, 1.0)) }
    /// `size` 0..1.
    #[inline]
    fn run(&mut self, x: S2, size: f32) -> S2 {
        if size != self.size {
            self.size = size;
            for (f, c) in self.fb.iter_mut().zip(&self.comb) { *f = 10f32.powf(-3.0 * c.0.len() as f32 / self.sr / Self::seconds(size)); }
            // A long tail piles up: hold it back, so size changes the length more than the level.
            let m = self.fb.iter().sum::<f32>() / 8.0;
            self.gain = 1.9 * (1.0 - m * m).powf(0.4);
        }
        let damp = 0.25;
        // A touch of left in right widens the room.
        let i = [(x[0] * 0.8 + x[1] * 0.2) * 0.03, (x[1] * 0.8 + x[0] * 0.2) * 0.03];
        let mut o = [0f32; 2];
        for (k, (b, n, lp)) in self.comb.iter_mut().enumerate() {
            let y = b[*n];
            // Right reads the combs in another order of signs, so the sides differ.
            o[0] += y[0]; o[1] += if k % 2 == 0 { y[1] } else { -y[1] };
            for c in 0..2 { lp[c] = y[c] * (1.0 - damp) + lp[c] * damp + 1e-20; b[*n][c] = i[c] + lp[c] * self.fb[k]; }
            *n += 1; if *n >= b.len() { *n = 0; }
        }
        for (b, n) in &mut self.all {
            let y = b[*n];
            for c in 0..2 { b[*n][c] = o[c] + y[c] * 0.5; o[c] = y[c] - o[c]; }
            *n += 1; if *n >= b.len() { *n = 0; }
        }
        [o[0] * self.gain, o[1] * self.gain]
    }
}

/// What the Beat FX unit is set to.
#[derive(Clone, Copy, PartialEq)]
pub struct Set { pub kind: usize, pub on: bool, pub level: f32, /** Beats, or percent for the reverb. */ pub beats: f32 }

pub struct BeatFx {
    sr: f32, ring: Ring, verb: Verb, kind: usize, on: f32, was_on: bool, level: f32,
    /// Delay in frames: the one heard, the one it moves to, and the fade between them.
    d: [f64; 2], xf: f32, slew: f64,
    poles: [Pole; 2], gate: f32, ap: [[f32; 2]; 12], fb: S2, osc: [f32; 7],
    /// Roll: beat at which the captured piece starts, its place in the ring, and its length in beats.
    start: f64, start_at: f64, len: f64, before: f32,
    /// The beat to begin on, when switched on just before it.
    due: Option<f64>, going: bool,
}
impl BeatFx {
    pub fn new(sr: f64) -> Self {
        let sr = sr as f32;
        Self { sr, ring: Ring::new(20), verb: Verb::new(sr), kind: 1, on: 0.0, was_on: false, level: 0.5, d: [1.0; 2], xf: 1.0, slew: 1.0, poles: Default::default(), gate: 1.0, ap: Default::default(), fb: [0.0; 2], osc: [0.0; 7], start: 0.0, start_at: 0.0, len: 1.0, before: 1.0, due: None, going: false }
    }
    /// Forget everything, for example when it moves to another channel.
    pub fn clear(&mut self) { self.ring.clear(); self.verb.clear(); self.on = 0.0; self.was_on = false; self.poles = Default::default(); self.ap = Default::default(); self.fb = [0.0; 2]; self.xf = 1.0; self.d = [0.0; 2]; }
    /// Switched off and faded out.
    pub fn silent(&self) -> bool { self.on < 1e-4 }
    /// Is there anything to hear or to capture?
    pub fn idle(&self, s: &Set) -> bool { !s.on && self.on < 1e-4 && s.kind == self.kind && !matches!(s.kind, 0..=4 | 9..=11) }

    /// One frame. `beat` is the running beat count, `bl` frames per beat.
    #[inline]
    pub fn run(&mut self, x: S2, s: &Set, beat: f64, bl: f64) -> S2 {
        if s.kind != self.kind { self.clear(); self.kind = s.kind; self.going = false; }
        // Quantize: pressed a little early, it begins on the beat. Pressed late, it
        // begins at once and in step, because everything below follows the grid.
        if !s.on { self.going = false; self.due = None; } else if !self.going {
            let u = if self.kind == 4 { 1.0 } else { (s.beats.abs() as f64).clamp(0.0625, 1.0) };
            let due = *self.due.get_or_insert_with(|| if (beat / u).rem_euclid(1.0) > 0.7 { (beat / u).ceil() * u } else { beat });
            if beat >= due - 1e-9 || due - beat > 1.0 { self.going = true; self.due = None; }
        }
        let s = &Set { on: self.going, ..*s };
        let k = 1.0 / (0.004 * self.sr);
        self.on += (s.on as u8 as f32 - self.on).clamp(-k, k);
        self.level += (s.level - self.level) * 0.002;
        let (on, lv) = (self.on, self.level);
        // LEVEL/DEPTH: up to the middle the effect comes in, then the original goes out.
        let wet = (lv * 2.0).min(1.0);
        let dry = 1.0 - on * (lv * 2.0 - 1.0).max(0.0);
        let t = s.beats.abs() as f64;
        let len = (t * bl).min(self.ring.b.len() as f64 - 8.0);
        // Delay times change by a short crossfade: no whistling.
        if self.kind <= 2 {
            if self.d[0] <= 0.0 { self.d = [len; 2]; }
            if self.xf >= 1.0 && (len - self.d[1]).abs() > 2.0 { self.d = [self.d[1], len]; self.xf = 0.0; }
            else if self.xf >= 1.0 { self.d[1] += (len - self.d[1]) * 0.001; }
            if self.xf < 1.0 { self.xf += 1.0 / (0.02 * self.sr); }
        }
        let ph = if t > 0.0 { beat / t } else { 0.0 };
        let y = match self.kind {
            0 | 1 => {
                let w = if self.xf < 1.0 { mix(self.ring.ago(self.d[0]), self.ring.ago(self.d[1]), self.xf.min(1.0)) } else { self.ring.ago(self.d[1]) };
                let i = if self.kind == 0 { let p = pole(400.0, self.sr); let a = self.poles[0].high(x, p); self.poles[1].high(a, p) } else { x };
                self.ring.put(add([i[0] * on, i[1] * on], w, 0.62));
                add([x[0] * dry, x[1] * dry], w, wet)
            }
            2 => {
                let mut w = [0f32; 2];
                for i in 1..=7 {
                    let g = 0.85f32.powi(i as i32 - 1) * 0.8;
                    let f = i as f64 / 8.0;
                    let v = if self.xf < 1.0 { mix(self.ring.ago(self.d[0] * f), self.ring.ago(self.d[1] * f), self.xf.min(1.0)) } else { self.ring.ago(self.d[1] * f) };
                    // Left and right in turn.
                    w[0] += v[0] * g * if i % 2 == 0 { 0.9 } else { 0.35 };
                    w[1] += v[1] * g * if i % 2 == 0 { 0.35 } else { 0.9 };
                }
                self.ring.put([x[0] * on, x[1] * on]);
                add([x[0] * dry, x[1] * dry], w, wet)
            }
            3 => {
                if self.d[0] <= 0.0 { self.d = [len; 2]; self.slew = len; }
                // The time glides, which bends the pitch of what still rings.
                self.slew += (len - self.slew).clamp(-0.5, 0.5);
                let mut w = self.ring.ago(self.slew);
                for (j, a) in self.ap.iter_mut().take(4).enumerate() { let g = [0.6, 0.5, 0.45, 0.4][j]; for c in 0..2 { let v = w[c] - g * a[c]; let o = a[c] + g * v; a[c] = v; w[c] = o; } }
                self.ring.put(add([x[0] * on, x[1] * on], w, 0.55 + 0.37 * lv));
                add([x[0] * dry, x[1] * dry], w, wet)
            }
            4 => { let w = self.verb.run([x[0] * on, x[1] * on], s.beats / 100.0); add([x[0] * dry, x[1] * dry], w, wet * 1.1) }
            5 => {
                let open = ph.rem_euclid(1.0) < (0.75 - 0.5 * lv) as f64;
                self.gate += (open as u8 as f32 - self.gate) * (1.0 / (0.0012 * self.sr));
                let g = 1.0 - on * wet * (1.0 - self.gate);
                [x[0] * g, x[1] * g]
            }
            6 => {
                // Four flangers on an endless staircase: one fades out as the next comes in.
                let mut w = [0f32; 2];
                let p = if s.beats < 0.0 { -ph } else { ph };
                for i in 0..4 {
                    let q = (p + i as f64 / 4.0).rem_euclid(1.0);
                    let a = (q as f32 * PI).sin();
                    let d = 0.00025 * 2f64.powf(5.0 * (1.0 - q));
                    w = add(w, self.ring.ago(d * self.sr as f64 + 1.0), a * a);
                }
                self.ring.put(add(x, w, 0.33 * on * lv));
                add(x, w, on * lv * 0.8)
            }
            7 => {
                let tri = (ph.rem_euclid(1.0) * 2.0 - 1.0).abs();
                let w = self.ring.ago((0.0004 + 0.0055 * tri * tri) * self.sr as f64 + 1.0);
                self.ring.put(add(x, w, on * lv * 0.72));
                let y = add(x, w, on * lv);
                mix(x, [y[0] * 0.75, y[1] * 0.75], on)
            }
            8 => {
                let lfo = 0.5 - 0.5 * ((ph.rem_euclid(1.0)) as f32 * TAU).cos();
                let f = 180.0 * 2f32.powf(5.3 * lfo);
                let a = { let t = (PI * f / self.sr).min(1.4).tan(); (t - 1.0) / (t + 1.0) };
                let mut w = add(x, self.fb, 0.6 * lv);
                for z in self.ap.iter_mut().take(8) { for c in 0..2 { let o = a * w[c] + z[c]; z[c] = w[c] - a * o; w[c] = o; } }
                self.fb = [soft(w[0]), soft(w[1])];
                add(x, w, on * lv * 0.9)
            }
            9 => {
                // Every cycle starts from the live sound and then falls behind.
                let e = ph.rem_euclid(1.0) * t * bl;
                let slow = 0.75 * lv as f64;
                let g = 0.07 * self.sr as f64;
                let mut w = [0f32; 2];
                for i in 0..2 {
                    let q = e / g + i as f64 * 0.5;
                    let from = ((q.floor() - i as f64 * 0.5) * g).max(0.0);
                    let h = (q.rem_euclid(1.0) as f32 * PI).sin();
                    w = add(w, self.ring.ago(from * slow + 1.0), h * h);
                }
                self.ring.put(x);
                mix(x, w, on)
            }
            10 | 11 => {
                let fresh = s.on && !self.was_on;
                if fresh || (self.kind == 10 && (t - self.len).abs() > 1e-6) || !s.on {
                    // The piece begins on a beat (or its fraction), however late the press.
                    let q = t.min(1.0);
                    self.start = (beat / q + 1e-6).floor() * q;
                    self.start_at = self.ring.n as f64 - (beat - self.start) * bl;
                }
                self.len = t;
                let e = beat - self.start;
                // Enough captured: hold it, however long the roll runs.
                if (self.ring.n as f64 - self.start_at) < self.ring.b.len() as f64 - 2.0 * self.sr as f64 || !s.on { self.ring.put(x); }
                let w = if e < t { x } else {
                    let r = e % t;
                    let p = self.start_at + r * bl;
                    let v = self.ring.abs(p);
                    // The seam: the old end fades out under the new start.
                    let f = (r * bl) as f32 / (0.004 * self.sr);
                    if f < 1.0 { mix(self.ring.abs(p + t * bl), v, f) } else { v }
                };
                mix(x, w, on * wet)
            }
            _ => {
                let u = if s.beats < 0.0 { -ph } else { ph };
                let mut w = 0f32;
                for i in 0..7 {
                    let p = (u + i as f64).rem_euclid(7.0) as f32;
                    let f = 32.0 * 2f32.powf(p);
                    let a = { let z = (p - 3.2) / 1.5; (-z * z).exp() * (p * 3.0).min(1.0) * ((7.0 - p) * 3.0).min(1.0) };
                    let dt = f / self.sr;
                    let o = &mut self.osc[i];
                    *o += dt; if *o >= 1.0 { *o -= 1.0; }
                    let v = *o;
                    w += a * if self.kind == 12 {
                        let edge = if v < dt { let z = v / dt; 2.0 * z - z * z - 1.0 } else if v > 1.0 - dt { let z = (v - 1.0) / dt; z * z + 2.0 * z + 1.0 } else { 0.0 };
                        2.0 * v - 1.0 - edge
                    } else { 4.0 * (v - 0.5).abs() - 1.0 };
                }
                let g = on * lv * if self.kind == 12 { 0.12 } else { 0.22 };
                [x[0] + w * g, x[1] + w * g]
            }
        };
        self.was_on = s.on;
        self.before = on;
        y
    }
}

/// The Sound Color FX of one channel, apart from the filter.
pub struct ColorFx { sr: f32, kind: usize, v: f32, ring: Ring, verb: Verb, p: [Pole; 3], held: S2, hold: f32, head: f64, seed: u32, svf: [[f32; 2]; 2], tail: u32, /** Echo time in frames; glides, so a nudge does not click. */ time: f64 }
impl ColorFx {
    pub fn new(sr: f64) -> Self { Self { sr: sr as f32, kind: NONE, v: 0.5, ring: Ring::new(17), verb: Verb::new(sr as f32), p: Default::default(), held: [0.0; 2], hold: 0.0, head: 0.0, seed: 1, svf: Default::default(), tail: 0, time: 0.0 } }
    /// One frame. `knob` 0..1 with nothing in the middle, `bl` frames per beat.
    #[inline]
    pub fn run(&mut self, x: S2, kind: usize, knob: f32, bl: f64) -> S2 {
        let kind = if kind >= FILTER { NONE } else { kind };
        // Another effect takes over once this one has faded to the middle.
        let goal = if kind == self.kind { knob } else { 0.5 };
        self.v += (goal - self.v) * 0.003;
        let raw = (self.v - 0.5).abs() * 2.0;
        if kind != self.kind && raw < 0.01 { self.kind = kind; self.ring.clear(); self.verb.clear(); self.p = Default::default(); self.svf = Default::default(); self.tail = 0; }
        if self.kind == NONE { return x; }
        let a = ((raw - 0.05) / 0.95).max(0.0);
        // Echoes and rooms ring on for a while after the knob is back in the middle.
        if a > 0.0 { self.tail = (self.sr * 8.0) as u32; } else if self.tail == 0 { return x; } else { self.tail -= 1; }
        let right = self.v > 0.5;
        let sr = self.sr;
        match self.kind {
            0 => {
                let s = if right { self.p[0].high(x, pole(350.0, sr)) } else { self.p[0].low(x, pole(2500.0, sr)) };
                let w = self.verb.run([s[0] * a, s[1] * a], 0.55 + 0.4 * a);
                add([x[0] * (1.0 - 0.35 * a), x[1] * (1.0 - 0.35 * a)], w, 1.2)
            }
            1 => {
                let hi = self.p[0].high(x, pole(if right { 2200.0 } else { 250.0 }, sr));
                let s = if right { hi } else { self.p[1].low(hi, pole(2500.0, sr)) };
                let goal = (bl * 0.75).min(self.ring.b.len() as f64 - 8.0);
                if self.time <= 0.0 || (self.time - goal).abs() > goal * 0.2 { self.time = goal; } else { self.time += (goal - self.time) * 0.0005; }
                let w = self.ring.ago(self.time);
                // Each round a little darker, like tape.
                let r = self.p[2].low(w, pole(5000.0, sr));
                self.ring.put(add([s[0] * (a * 3.0).min(1.0), s[1] * (a * 3.0).min(1.0)], r, 0.35 + 0.5 * a));
                add(x, w, 0.9)
            }
            2 => {
                self.hold += 1.0;
                if self.hold >= 1.0 + a * a * 34.0 { self.hold -= 1.0 + a * a * 34.0; let q = 2f32.powf(15.0 - 10.5 * a); self.held = [(x[0] * q).round() / q, (x[1] * q).round() / q]; }
                let mut y = self.held;
                if right { let k = pole(30.0 * 2f32.powf(6.5 * a), sr); y = self.p[0].high(y, k); y = self.p[1].high(y, k); }
                mix(x, y, (a * 8.0).min(1.0))
            }
            3 => {
                // Two reading heads that run at another speed and take turns.
                let f = 2f64.powf(if right { a } else { -a } as f64);
                let win = 0.055 * sr as f64;
                self.head = (self.head + (1.0 - f) / win).rem_euclid(1.0);
                let mut y = [0f32; 2];
                for i in 0..2 { let q = (self.head + i as f64 * 0.5).rem_euclid(1.0); let h = (q as f32 * PI).sin(); y = add(y, self.ring.ago(q * win + 2.0), h * h); }
                self.ring.put(x);
                mix(x, y, (a * 12.0).min(1.0))
            }
            _ => {
                self.seed ^= self.seed << 13; self.seed ^= self.seed >> 17; self.seed ^= self.seed << 5;
                let n = self.seed as f32 / u32::MAX as f32 * 2.0 - 1.0;
                let f = if right { 60.0 * 2f32.powf(7.3 * a) } else { 17000.0 * 2f32.powf(-6.8 * a) };
                let g = (PI * (f / sr).min(0.45)).tan();
                let r = 0.7;
                let s = &mut self.svf[0];
                let k = 1.0 / (1.0 + g * (g + r));
                let v3 = n - s[1]; let v1 = k * (s[0] + g * v3); let v2 = s[1] + g * v1;
                s[0] = 2.0 * v1 - s[0]; s[1] = 2.0 * v2 - s[1];
                let w = if right { n - r * v1 - v2 } else { v2 } * 0.3 * (a * 5.0).min(1.0);
                [x[0] + w, x[1] + w]
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SR: f64 = 44100.0;
    const BL: f64 = SR * 60.0 / 128.0;
    fn click(i: usize) -> S2 { let p = i as f64 % (BL * 4.0); [if p < 40.0 { 0.8 } else { 0.0 }; 2] }
    fn peak(x: &[S2]) -> f32 { x.iter().fold(0f32, |a, s| a.max(s[0].abs()).max(s[1].abs())) }
    fn rms(x: &[S2]) -> f32 { (x.iter().map(|s| s[0] * s[0] + s[1] * s[1]).sum::<f32>() / (2 * x.len()) as f32).sqrt() }
    fn go(kind: usize, beats: f32, level: f32, src: impl Fn(usize) -> S2, on: impl Fn(usize) -> bool, n: usize) -> Vec<S2> {
        let mut f = BeatFx::new(SR);
        (0..n).map(|i| f.run(src(i), &Set { kind, on: on(i), level, beats }, i as f64 / BL, BL)).collect()
    }
    #[test]
    fn echo_comes_on_the_beat_and_rings_out() {
        let y = go(1, 1.0, 0.5, |i| if i > (BL * 3.9) as usize && i < (BL * 7.9) as usize { click(i) } else { [0.0; 2] }, |i| i < (BL * 6.0) as usize, (BL * 13.0) as usize);
        for (b, want) in [(5.0, 0.8), (6.0, 0.5), (7.0, 0.31)] { let a = (b * BL) as usize; let p = peak(&y[a - 5..a + 60]); assert!((p - want).abs() < 0.06, "beat {b}: {p}"); assert!(peak(&y[a + 2000..a + 15000]) < 0.01); }
        assert!(peak(&y[(10.0 * BL) as usize - 5..(10.0 * BL) as usize + 60]) > 0.04, "still rings after switching off");
    }
    #[test]
    fn trans_cuts_in_time() {
        let y = go(5, 0.5, 1.0, |_| [0.5; 2], |_| true, (BL * 4.0) as usize);
        for k in 2..8 { let a = (k as f64 * 0.5 * BL) as usize; assert!(y[a + (BL * 0.1) as usize][0] > 0.49 && y[a + (BL * 0.3) as usize][0] < 0.01); }
    }
    #[test]
    fn effects_start_on_the_beat() {
        // A trans as an ear for "on": pressed just before beat 4, it waits for the beat...
        let first = |press: f64| {
            let y = go(11, 1.0, 1.0, |i| [if (i as f64 / BL).fract() < 0.02 { 0.8 } else { 0.1 * (i as f64 / BL) as f32 / 10.0 }; 2], |i| i as f64 > press * BL, (BL * 9.0) as usize);
            // What repeats is one whole beat: its first sound is the kick, on every beat.
            (5..8).map(|b| { let a = (b as f64 * BL) as usize; peak(&y[a + 200..a + 400]) }).collect::<Vec<_>>()
        };
        for press in [3.8, 4.02, 4.3, 4.6] { let p = first(press); assert!(p.iter().all(|x| *x > 0.7), "pressed at {press}: {p:?}"); }
    }
    #[test]
    fn reverb_size_sets_its_length() {
        // A short burst, then only the tail: how long until it is 30 dB down?
        let tail = |size: f32| {
            let y = go(4, size, 0.5, |i| if i < 8000 { [((i * 7919) % 2000) as f32 / 1000.0 - 1.0; 2] } else { [0.0; 2] }, |_| true, SR as usize * 12);
            let at = |k: usize| rms(&y[8000 + k * 2205..8000 + (k + 1) * 2205]);
            let first = at(1);
            ((1..230).find(|k| at(*k) < first * 0.0316).unwrap_or(230) as f32 * 0.05, first)
        };
        let l = [1.0, 25.0, 50.0, 75.0, 100.0].map(tail);
        println!("reverb, seconds to -30 dB and level: {l:?}");
        assert!(l.windows(2).all(|w| w[1].0 > w[0].0 * 1.4), "every step is clearly longer: {l:?}");
        assert!(l[0].0 < 0.4 && l[4].0 > 2.5);
        assert!(l.iter().all(|x| x.1 < l[2].1 * 2.5 && x.1 > l[2].1 / 2.5), "about as loud: {l:?}");
    }
    #[test]
    fn roll_repeats_exactly() {
        let src = |i: usize| { let t = i as f64 / SR; [(t * 300.0 * 6.283 * (1.0 + t * 0.1)).sin() as f32 * 0.5; 2] };
        for kind in [10, 11] {
            // Pressed a little after beat 4: the piece from beat 4 on repeats every half beat.
            let on = (4.05 * BL) as usize;
            let y = go(kind, 0.5, 1.0, src, |i| i > on, (BL * 60.0) as usize);
            for (b, k) in [(4.6, 1.0), (5.2, 2.0), (30.3, 52.0), (55.3, 102.0)] {
                let i = (b * BL) as usize;
                let want = src((i as f64 - k * 0.5 * BL).round() as usize)[0];
                assert!((y[i][0] - want).abs() < 0.12, "{kind} at beat {b}: {} {want}", y[i][0]);
            }
        }
    }
    #[test]
    fn everything_stays_sane() {
        // A busy signal through every effect, every beat value and level, with switching.
        let src = |i: usize| { let t = i as f32 / SR as f32; let p = (i as f64 % BL) as f32 / SR as f32; [(t * 440.0 * TAU).sin() * 0.3 + (-p * 25.0).exp() * (p * 60.0 * TAU).sin() * 0.6, (t * 443.0 * TAU).sin() * 0.3 + (-p * 25.0).exp() * (p * 60.0 * TAU).sin() * 0.6] };
        for kind in 0..14 {
            let mut f = BeatFx::new(SR);
            let l = beats(kind);
            let (mut top, mut diff) = (0f32, 0.0);
            let n = SR as usize * 12;
            let t0 = std::time::Instant::now();
            for i in 0..n {
                let s = Set { kind, on: i % 120_000 < 90_000, level: ((i / 30_000) % 5) as f32 / 4.0, beats: l[(i / 25_000) % l.len()] };
                let x = src(i);
                let y = f.run(x, &s, i as f64 / BL, BL);
                assert!(y[0].is_finite() && y[1].is_finite());
                top = top.max(y[0].abs()).max(y[1].abs()); diff += (y[0] - x[0]).abs() as f64;
            }
            println!("{:13} peak {top:.2}, changes the sound by {:.3}, {:.2}% of real time", NAMES[kind], diff / n as f64, t0.elapsed().as_secs_f64() / 12.0 * 100.0);
            assert!(top < 3.0 && diff / n as f64 > 0.004, "{}", NAMES[kind]);
        }
        for kind in 0..5 {
            let mut f = ColorFx::new(SR);
            let mut top = 0f32;
            let mut mid = vec![];
            for i in 0..SR as usize * 30 {
                let v = if i < 400_000 { 0.5 + 0.5 * (i as f32 / 50_000.0).sin() } else { 0.5 };
                let x = src(i);
                let y = f.run(x, kind, v, BL);
                assert!(y[0].is_finite());
                top = top.max(y[0].abs());
                if i > SR as usize * 25 { mid.push([y[0] - x[0], y[1] - x[1]]); }
            }
            println!("{:13} peak {top:.2}, left over in the middle {:.5}", COLORS[kind], rms(&mid));
            assert!(top < 3.5 && rms(&mid) < 1e-6);
        }
    }
    #[test]
    fn beat_texts() {
        assert_eq!((beat_text(1, 0).as_str(), beat_text(1, 4).as_str(), beat_text(6, 14).as_str(), beat_text(6, 2).as_str(), beat_text(4, 3).as_str()), ("1/16", "1", "+1/2", "-16", "50%"));
    }
}
