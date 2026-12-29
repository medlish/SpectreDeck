//! The audio engine. Runs on the sound card's thread: no locks, no allocation.
//! It is a pure function of time and state, so two engines given the same
//! states and the same session time produce the same samples.
use crate::fx;
use crate::model::*;

pub enum EngineMsg {
    Deck(usize, DeckState),
    Track(usize, Option<TrackRef>),
    Mix(usize, f32),
    Local(Local),
    /// Where the browser's preview arrives.
    Preview(Box<crate::preview::Voice>),
    /// Where the recorder takes the master from.
    Record(rtrb::Producer<[f32; 2]>),
    /// Where this deck's Master Tempo sound arrives.
    Tape(usize, rtrb::Consumer<Frame>, std::sync::Arc<std::sync::atomic::AtomicU32>),
}

/// One finished frame of Master Tempo sound, with the track position it belongs to.
#[derive(Clone, Copy, Default)]
pub struct Frame { pub pos: f64, pub run: u32, pub s: [f32; 2] }

const TAPS: usize = 16;
const PHASES: usize = 512;
const FADE_S: f64 = 0.003;
const QUEUE: usize = 8;

/// Windowed-sinc table for playing tracks at any speed.
pub struct Sinc(Vec<[f32; TAPS]>);
impl Sinc {
    pub fn new() -> Self {
        let mut t = Vec::with_capacity(PHASES + 1);
        for p in 0..=PHASES {
            let f = p as f64 / PHASES as f64;
            let mut row = [0f64; TAPS];
            for (i, r) in row.iter_mut().enumerate() {
                let x = i as f64 - (TAPS / 2 - 1) as f64 - f;
                let s = if x.abs() < 1e-9 { 1.0 } else { (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x) };
                let w = x / (TAPS / 2) as f64;
                let w = if w.abs() >= 1.0 { 0.0 } else { 0.42 + 0.5 * (std::f64::consts::PI * w).cos() + 0.08 * (2.0 * std::f64::consts::PI * w).cos() };
                *r = s * w;
            }
            let sum: f64 = row.iter().sum();
            let mut o = [0f32; TAPS];
            for i in 0..TAPS { o[i] = (row[i] / sum) as f32; }
            t.push(o);
        }
        Self(t)
    }
    /// The track at `p`, blended near the end of a loop.
    #[inline]
    pub fn looped(&self, tr: &Track, p: f64, s: &DeckState) -> [f32; 2] {
        let y = self.read(tr, p);
        let Some((q, k)) = s.seam(p) else { return y };
        let z = self.read(tr, q);
        [y[0] + (z[0] - y[0]) * k, y[1] + (z[1] - y[1]) * k]
    }
    #[inline]
    pub fn read(&self, tr: &Track, pos_s: f64) -> [f32; 2] {
        let x = pos_s * tr.rate;
        let n = tr.audio.len() / 2;
        if x < 0.0 || x >= n as f64 { return [0.0; 2]; }
        let i = x as usize;
        let ph = (x - i as f64) * PHASES as f64;
        let p = ph as usize;
        let f = (ph - p as f64) as f32;
        let (a, b) = (&self.0[p], &self.0[(p + 1).min(PHASES)]);
        let mut o = [0f32; 2];
        let start = i as isize - (TAPS as isize / 2 - 1);
        if start >= 0 && (start as usize + TAPS) <= n {
            let s = &tr.audio[start as usize * 2..(start as usize + TAPS) * 2];
            for k in 0..TAPS {
                let c = a[k] + (b[k] - a[k]) * f;
                o[0] += s[2 * k] * c;
                o[1] += s[2 * k + 1] * c;
            }
        } else {
            for k in 0..TAPS {
                let j = start + k as isize;
                if j < 0 || j as usize >= n { continue; }
                let c = a[k] + (b[k] - a[k]) * f;
                o[0] += tr.audio[2 * j as usize] * c;
                o[1] += tr.audio[2 * j as usize + 1] * c;
            }
        }
        o
    }
}

#[derive(Clone, Copy, Default)]
struct Coef { b0: f32, b1: f32, b2: f32, a1: f32, a2: f32 }
impl Coef {
    fn pass(sr: f64, f: f64, high: bool) -> Self {
        let w = 2.0 * std::f64::consts::PI * f / sr;
        let (s, c) = w.sin_cos();
        let al = s / std::f64::consts::SQRT_2;
        let a0 = 1.0 + al;
        let k = if high { (1.0 + c) / 2.0 } else { (1.0 - c) / 2.0 };
        Self { b0: (k / a0) as f32, b1: ((if high { -2.0 * k } else { 2.0 * k }) / a0) as f32, b2: (k / a0) as f32, a1: (-2.0 * c / a0) as f32, a2: ((1.0 - al) / a0) as f32 }
    }
}
#[derive(Clone, Copy, Default)]
struct Bq { z: [[f32; 2]; 2] }
impl Bq {
    #[inline]
    fn run(&mut self, c: &Coef, x: [f32; 2]) -> [f32; 2] {
        let mut o = [0f32; 2];
        for ch in 0..2 {
            let z = &mut self.z[ch];
            let y = c.b0 * x[ch] + z[0];
            z[0] = c.b1 * x[ch] - c.a1 * y + z[1];
            z[1] = c.b2 * x[ch] - c.a2 * y;
            o[ch] = y;
        }
        o
    }
}

/// Three-band isolator (24 dB/octave splits), fully silent at zero.
#[derive(Default)]
struct Eq { f: [Bq; 12] }
#[derive(Default)]
struct EqCoef { l1: Coef, h1: Coef, l2: Coef, h2: Coef }
impl Eq {
    #[inline]
    fn run(&mut self, c: &EqCoef, x: [f32; 2], g: [f32; 3]) -> [f32; 2] {
        let f = &mut self.f;
        let a = f[0].run(&c.l1, x); let low = f[1].run(&c.l1, a);
        let a = f[2].run(&c.h1, x); let rest = f[3].run(&c.h1, a);
        // The low band passes through the second split too, to stay in phase.
        let a = f[4].run(&c.l2, low); let ll = f[5].run(&c.l2, a);
        let a = f[6].run(&c.h2, low); let lh = f[7].run(&c.h2, a);
        let a = f[8].run(&c.l2, rest); let mid = f[9].run(&c.l2, a);
        let a = f[10].run(&c.h2, rest); let high = f[11].run(&c.h2, a);
        let mut o = [0f32; 2];
        for ch in 0..2 { o[ch] = (ll[ch] + lh[ch]) * g[0] + mid[ch] * g[1] + high[ch] * g[2]; }
        o
    }
}

#[derive(Default)]
struct Svf { s: [[f32; 2]; 2] }
impl Svf {
    /// `k` 0..1, centre = off, left = low-pass, right = high-pass.
    #[inline]
    fn run(&mut self, x: [f32; 2], k: f32, g: f32) -> [f32; 2] {
        let d = ((k - 0.5).abs() * 2.0 - 0.04).max(0.0);
        let wet = (d * 12.0).min(1.0);
        let r = 1.1f32;
        let a1 = 1.0 / (1.0 + g * (g + r));
        let mut o = [0f32; 2];
        for ch in 0..2 {
            let s = &mut self.s[ch];
            let v3 = x[ch] - s[1];
            let v1 = a1 * (s[0] + g * v3);
            let v2 = s[1] + g * v1;
            s[0] = 2.0 * v1 - s[0];
            s[1] = 2.0 * v2 - s[1];
            let y = if k < 0.5 { v2 } else { x[ch] - r * v1 - v2 };
            o[ch] = x[ch] + (y - x[ch]) * wet;
        }
        o
    }
}

fn eq_gain(v: f32) -> f32 { if v < 0.5 { let x = v * 2.0; x * x } else { 1.0 + (v - 0.5) * 2.0 } }
fn trim_gain(v: f32) -> f32 { let x = v * 2.0; if x < 1.0 { x * x } else { 1.0 + (x - 1.0) * 1.5 } }

/// Playback pitch under Master Tempo or key shift, if the deck uses them now.
pub fn pitch(s: &DeckState) -> Option<f64> {
    // While scratching, the sound follows the hand.
    if !s.playing || s.rate < 0.2 || (s.rate - s.tempo).abs() > 0.11 || !s.keylock && s.key == 0 { return None; }
    Some(if s.keylock { 1.0 } else { s.rate } * if s.key == 0 { 1.0 } else { 2f64.powf(s.key as f64 / 12.0) })
}

/// Master Tempo sound made ahead of time (see stretch.rs), kept by index.
struct Tape { rx: Option<rtrb::Consumer<Frame>>, lost: std::sync::Arc<std::sync::atomic::AtomicU32>, buf: Vec<Frame>, head: usize, /** Where the newest run begins. */ start: usize, run: u32 }
const TAPE: usize = 1 << 15;
impl Tape {
    fn new() -> Self { Self { rx: None, lost: Default::default(), buf: vec![Frame::default(); TAPE], head: 0, start: 0, run: 0 } }
    fn fetch(&mut self) {
        let Some(rx) = &mut self.rx else { return };
        while let Ok(f) = rx.pop() {
            if f.run != self.run { self.run = f.run; self.start = self.head; }
            self.buf[self.head % TAPE] = f;
            self.head += 1;
        }
    }
    fn at(&self, i: usize) -> &Frame { &self.buf[i % TAPE] }
    /// The place in the newest run that plays track position `p`.
    fn find(&self, p: f64, step: f64) -> Option<f64> {
        let mut i = self.start.max(self.head.saturating_sub(TAPE / 2)) + TAPS;
        while i + TAPS < self.head {
            let (a, b) = (self.at(i).pos, self.at(i + 1).pos);
            if p >= a && p < b && b - a < step * 4.0 { return Some(i as f64 + (p - a) / (b - a)); }
            i += if p > a { (((p - a) / (step * 1.3)) as usize).max(1) } else { 16 };
        }
        None
    }
    fn read(&self, sinc: &Sinc, j: f64) -> [f32; 2] {
        let i = j as usize;
        let ph = (j - i as f64) * PHASES as f64;
        let k = ph as usize;
        let f = (ph - k as f64) as f32;
        let (a, b) = (&sinc.0[k], &sinc.0[(k + 1).min(PHASES)]);
        let mut o = [0f32; 2];
        for n in 0..TAPS {
            let c = a[n] + (b[n] - a[n]) * f;
            let s = self.at(i + n + 1 - TAPS / 2).s;
            o[0] += s[0] * c; o[1] += s[1] * c;
        }
        o
    }
}
/// How a voice follows the tape: place, share in the sound, and whether it is letting go.
#[derive(Clone, Copy, Default)]
struct Tap { on: bool, off: bool, j: f64, x: f32, run: u32, wait: u8 }

/// Until the tape has caught up with a press, a simpler method bridges the
/// first hundredths of a second: the track plays at its own pitch in stretches
/// and crossfades to a matching spot when it has drifted a few milliseconds.
/// Just before each drum hit it goes back to the exact position.
#[derive(Clone, Copy, Default)]
struct Grain { on: bool, /** Position now, and of the sound fading out. */ p: f64, q: f64, /** Fade progress. */ x: f32, step: f32, fast: bool, since: f32, wait: u8 }

#[derive(Clone)]
struct Voice { st: DeckState, track: Option<TrackRef>, g: Grain, t: Tap }
impl Voice {
    fn new(st: DeckState, track: Option<TrackRef>) -> Self { Self { st, track, g: Grain::default(), t: Tap::default() } }
}
const OVERLAP: f64 = 0.010;
const REACH: f64 = 0.010;

/// The spot near `ideal` whose sound best continues the one at `from`.
fn best_match(tr: &Track, from: f64, ideal: f64, pitch: f64) -> f64 {
    let r = tr.rate;
    let n = tr.audio.len() / 2;
    let (a, b) = ((from * r) as isize, (ideal * r) as isize);
    let len = ((OVERLAP * pitch * r) as usize / 4).clamp(16, 256);
    let reach = ((REACH * r) as usize / 4).min(256);
    if a < 0 || b < (reach * 4) as isize || a as usize + len * 4 >= n || b as usize + (len + reach) * 4 >= n { return ideal; }
    let (a, b) = (a as usize, b as usize - reach * 4);
    let mono = |i: usize| tr.audio[2 * i] + tr.audio[2 * i + 1];
    // First coarsely, on averages of four samples.
    let four = |i: usize| mono(i) + mono(i + 1) + mono(i + 2) + mono(i + 3);
    let mut x = [0f32; 256];
    let mut y = [0f32; 768];
    for i in 0..len { x[i] = four(a + i * 4); }
    for i in 0..len + 2 * reach { y[i] = four(b + i * 4); }
    let ex: f32 = x[..len].iter().map(|v| v * v).sum();
    if ex < 1e-4 { return ideal; }
    let mut ey: f32 = y[..len].iter().map(|v| v * v).sum();
    let mut best = (f32::MIN, reach);
    for l in 0..=2 * reach {
        let c: f32 = x[..len].iter().zip(&y[l..l + len]).map(|(p, q)| p * q).sum();
        let s = c / (ex * ey.max(1e-6)).sqrt() - 0.12 * (l as f32 - reach as f32).abs() / reach as f32;
        if s > best.0 { best = (s, l); }
        if l < 2 * reach { ey += y[l + len] * y[l + len] - y[l] * y[l]; }
    }
    // Then to the sample.
    let c0 = b + best.1 * 4;
    let mut fine = (f32::MIN, c0);
    for c in c0.saturating_sub(4)..=c0 + 4 {
        let (mut xy, mut yy) = (0f32, 1e-6f32);
        for i in (0..len * 4).step_by(3) { let (p, q) = (mono(a + i), mono(c + i)); xy += p * q; yy += q * q; }
        let s = xy / yy.sqrt();
        if s > fine.0 { fine = (s, c); }
    }
    // Keep the fraction, so the two sounds line up between samples as well.
    (fine.1 as f64 + (from * r).fract()) / r
}
struct DeckRt {
    cur: Voice,
    /// States waiting for their start time, oldest first.
    queue: [DeckState; QUEUE],
    queued: usize,
    loaded: Option<TrackRef>,
    old: Option<Voice>,
    fade: f64,
    tape: Tape,
    eq: Eq,
    flt: Svf,
    /// The filter knob, resting in the middle while another colour effect is chosen.
    fk: f32,
    color: fx::ColorFx,
    beat: Beat,
}

/// A deck's beat count that never jumps back, so effects run on through loops and cues.
#[derive(Clone, Copy)]
struct Beat { n: f64, last: f64, per_s: f64 }

pub struct Engine {
    sr: f64,
    sinc: Sinc,
    decks: [DeckRt; DECKS],
    mix: [f32; MIX_COUNT],
    mix_t: [f32; MIX_COUNT],
    local: Local,
    preview: Option<Box<crate::preview::Voice>>,
    record: Option<rtrb::Producer<[f32; 2]>>,
    loc: [f32; DECKS + 4],
    /// For the master and the headphones.
    top: [Limiter; 3],
    eqc: EqCoef,
    fx: fx::BeatFx,
    fx_ch: usize,
    /// Peak level per deck and for the master, since last read.
    pub peaks: [f32; DECKS + 1],
}

impl Engine {
    pub fn new(sr: f64) -> Self {
        let mut mix = [0.5; MIX_COUNT];
        for (i, m) in mix.iter_mut().enumerate() { *m = mix_default(i); }
        let d = || DeckRt { cur: Voice::new(DeckState::default(), None), queue: [DeckState::default(); QUEUE], queued: 0, loaded: None, old: None, fade: 0.0, tape: Tape::new(), eq: Eq::default(), flt: Svf::default(), fk: 0.5, color: fx::ColorFx::new(sr), beat: Beat { n: 0.0, last: 0.0, per_s: 2.0 } };
        Self {
            sr, fx: fx::BeatFx::new(sr), fx_ch: fx::MASTER, sinc: Sinc::new(), decks: std::array::from_fn(|_| d()), mix, mix_t: mix, local: Local::default(), preview: None, record: None, loc: [0.0; DECKS + 4], top: [Limiter::default(); 3],
            eqc: EqCoef { l1: Coef::pass(sr, 250.0, false), h1: Coef::pass(sr, 250.0, true), l2: Coef::pass(sr, 2500.0, false), h2: Coef::pass(sr, 2500.0, true) },
            peaks: [0.0; DECKS + 1],
        }
    }

    /// Returns a replaced track, so its memory is freed on another thread.
    pub fn apply(&mut self, m: EngineMsg) -> Option<TrackRef> {
        match m {
            // Once per engine, so nothing is freed here.
            EngineMsg::Preview(v) => self.preview = Some(v),
            EngineMsg::Record(p) => self.record = Some(p),
            EngineMsg::Deck(d, s) => {
                let k = &mut self.decks[d];
                // Drop anything this state overrules.
                while k.queued > 0 && (k.queue[k.queued - 1].t >= s.t || k.queued == QUEUE) { k.queued -= 1; }
                k.queue[k.queued] = s;
                k.queued += 1;
            }
            EngineMsg::Track(d, t) => {
                let k = &mut self.decks[d];
                let hit = matches!(&t, Some(x) if x.id == k.cur.st.track);
                // Only the beat grid was corrected: the sound goes on untouched.
                let same = matches!((&t, &k.cur.track), (Some(a), Some(b)) if std::sync::Arc::ptr_eq(&a.audio, &b.audio));
                let old = std::mem::replace(&mut k.loaded, t);
                if hit && same { k.cur.track = k.loaded.clone(); } else if hit {
                    k.cur.track = k.loaded.clone();
                    k.fade = 0.0;
                    k.old = Some(Voice::new(DeckState::default(), None));
                }
                return old;
            }
            EngineMsg::Tape(d, rx, lost) => { let t = &mut self.decks[d].tape; (t.rx, t.lost, t.start) = (Some(rx), lost, t.head); }
            EngineMsg::Mix(i, v) => self.mix_t[i] = v,
            EngineMsg::Local(l) => self.local = l,
        }
        None
    }

    #[inline]
    fn voice(sinc: &Sinc, tape: &Tape, v: &mut Voice, t: f64, sr: f64) -> [f32; 2] {
        let Some(tr) = &v.track else { return [0.0; 2] };
        if let Some(k) = pitch(&v.st) {
            let want = v.st.pos_at(t);
            let y = Self::follow(sinc, tape, &mut v.t, want, v.st.rate / sr, (k - v.st.rate).abs() < 1e-7, sr);
            let w = v.t.x * v.t.x * (3.0 - 2.0 * v.t.x);
            if w >= 1.0 { v.g.on = false; return y; }
            let z = Self::grains(sinc, tr, &v.st, &mut v.g, k, want, sr);
            return [z[0] + (y[0] - z[0]) * w, z[1] + (y[1] - z[1]) * w];
        }
        v.g.on = false;
        v.t = Tap::default();
        // Slow to silence near standstill instead of holding a fixed sample.
        let g = (v.st.rate.abs() * 20.0).min(1.0) as f32;
        if g <= 0.0 { return [0.0; 2]; }
        let o = sinc.looped(tr, v.st.pos_at(t), &v.st);
        [o[0] * g, o[1] * g]
    }

    /// The tape's sound at `want`, moving `step` seconds of track per frame.
    fn follow(sinc: &Sinc, tape: &Tape, v: &mut Tap, want: f64, step: f64, same: bool, sr: f64) -> [f32; 2] {
        if !v.on {
            v.wait = v.wait.wrapping_add(1);
            if same || v.wait % 32 != 0 { return [0.0; 2]; }
            // Enough must lie ahead, or it would run dry at once.
            match tape.find(want, step) {
                Some(j) if (j as usize) + (0.012 * sr) as usize + 2 * TAPS < tape.head => *v = Tap { on: true, j, run: tape.run, ..*v },
                _ => return [0.0; 2],
            }
        } else {
            v.j += 1.0;
            if !v.off {
                // Exactly the frame that belongs to this position, whatever the tempo does.
                let i = v.j as usize;
                let near = (i.saturating_sub(1)..=i + 2).find_map(|i| { let (a, b) = (tape.at(i).pos, tape.at(i + 1).pos); (want >= a && want < b && b - a < step * 4.0).then(|| i as f64 + (want - a) / (b - a)) });
                match near {
                    Some(j) => v.j = j,
                    // Between the last frame before a loop's end and the first after it.
                    None if (tape.at(i + 1).pos - want).abs() < step * 3.0 || (tape.at(i).pos - want).abs() < step * 3.0 => {}
                    None => { v.off = true; if tape.run == v.run { tape.lost.fetch_add(1, std::sync::atomic::Ordering::Relaxed); } }
                }
                let end = if tape.run == v.run { tape.head } else { tape.start };
                // (Passing through the original tempo is no reason to leave.)
                if v.j as usize + TAPS + (0.0035 * sr) as usize > end { v.off = true; }
            }
        }
        v.x = if v.off { v.x - (1.0 / (0.003 * sr)) as f32 } else { v.x + (1.0 / (0.012 * sr)) as f32 }.clamp(0.0, 1.0);
        if v.off && v.x <= 0.0 { *v = Tap::default(); return [0.0; 2]; }
        tape.read(sinc, v.j)
    }

    fn grains(sinc: &Sinc, tr: &Track, st: &DeckState, g: &mut Grain, k: f64, want: f64, sr: f64) -> [f32; 2] {
        let same = (k - st.rate).abs() < 1e-7;
        if !g.on {
            if same { return sinc.looped(tr, want, st); }
            *g = Grain { on: true, p: want, x: 1.0, ..Default::default() };
        }
        let d = g.p - want;
        let splice = |g: &mut Grain, to: f64, fade: f64, fast: bool| { g.q = g.p; g.p = to; g.x = 0.0; g.step = (1.0 / (fade * sr)) as f32; g.fast = fast; g.since = 0.0; };
        if d.abs() > 0.060 { splice(g, want, FADE_S, true); } // a loop went round
        else if g.x >= 1.0 {
            g.since += (1.0 / sr) as f32;
            g.wait += 1;
            if g.wait >= 32 {
                g.wait = 0;
                let o = &tr.onsets;
                let i = o.partition_point(|x| *x <= g.p.max(want));
                let next = o.get(i).map_or(1.0, |o| ((o - g.p) / k).min((o - want) / st.rate));
                let after = if i > 0 { g.p.min(want) - o[i - 1] } else { 1.0 };
                if next < 0.0125 {
                    // A hit is coming: be exactly on time for it.
                    if next > 0.003 && d.abs() > 0.0002 { splice(g, o[i] - (o[i] - want) / st.rate * k, next - 0.0015, false); }
                } else if same && g.since > 0.02 && after > 0.02 {
                    if d.abs() < 1e-6 { g.on = false; } else { splice(g, want, OVERLAP, false); }
                } else if next < 0.040 {
                    // Too close to a hit to start another crossfade.
                } else if g.since > 0.05 && d.abs() > 0.004 && (after > 0.03 || d.abs() > 0.02) {
                    let to = best_match(tr, g.p, want - d.clamp(-0.015, 0.015), k);
                    if (to - g.p).abs() > 0.0005 { splice(g, to, OVERLAP, false); } else { g.since = 0.0; }
                }
            }
        }
        let mut y = sinc.read(tr, g.p);
        if g.x < 1.0 {
            let z = sinc.read(tr, g.q);
            // A fresh start keeps its attack; otherwise a smooth even crossfade.
            let (a, b) = if g.fast { ((g.x * 6.0).min(1.0), 1.0 - g.x) } else { let s = g.x * g.x * (3.0 - 2.0 * g.x); (s, 1.0 - s) };
            for c in 0..2 { y[c] = y[c] * a + z[c] * b; }
            g.x += g.step;
            g.q += k / sr;
        }
        g.p += k / sr;
        y
    }

    /// Fill `out` (interleaved, `ch` channels). `t0` is the session time of the
    /// first frame and `dt` the session time per frame.
    pub fn render(&mut self, out: &mut [f32], ch: usize, t0: f64, dt: f64) {
        let k = (1.0 - (-1.0 / (0.004 * self.sr)).exp()) as f32;
        let mut target = [0f32; DECKS + 4];
        for d in 0..DECKS { target[d] = self.local.pfl[d] as u8 as f32; }
        target[DECKS..].copy_from_slice(&[self.local.cue_mix, self.local.phones, self.local.master, self.local.master_cue as u8 as f32]);
        let fstep = 1.0 / (FADE_S * self.sr);
        // Filter cutoff moves once per block; its input is already smoothed.
        let mut fg = [0f32; DECKS];
        for d in 0..DECKS {
            let v = self.decks[d].fk as f64;
            let f = if v < 0.5 { 18000.0 * (80.0f64 / 18000.0).powf(1.0 - v * 2.0) } else { 25.0 * (9000.0f64 / 25.0).powf(v * 2.0 - 1.0) };
            fg[d] = (std::f64::consts::PI * (f / self.sr).min(0.45)).tan() as f32;
        }
        for d in &mut self.decks { d.tape.fetch(); }
        // Beat counts for the effects.
        let fx_rest = self.mix_t[FX_ON] < 0.5 && self.fx.silent();
        let frames = (out.len() / ch) as f64;
        for dk in &mut self.decks {
            let s = &dk.cur.st;
            let b = &mut dk.beat;
            let grid = dk.cur.track.as_ref().map(|t| &t.meta.grid).filter(|g| !g.is_empty());
            let p = s.pos_at(t0);
            if let Some(g) = grid { b.per_s = (g.bpm_at(p) / 60.0).clamp(0.5, 5.0) * if s.playing { s.rate.abs().max(0.2) } else { s.tempo.max(0.2) }; }
            if let (Some(g), true) = (grid, s.playing) {
                // Counted from a downbeat, so long cycles turn over on the one.
                let now = g.beat_at(p) + g.first as f64 - 1.0;
                let step = now - b.last;
                if (0.0..0.2).contains(&step) { b.n += step; } else {
                    // After a jump the count keeps running, in step with the new bar. In a
                    // loop only the beat has to match, or long cycles would never finish.
                    let m = if s.looping.is_some() { 1.0 } else { 4.0 };
                    b.n += (now - b.n + m / 2.0).rem_euclid(m) - m / 2.0;
                }
                // Nothing to hear yet: follow the track's own count, for cycles over a bar.
                if fx_rest && s.looping.is_none() { b.n = now; }
                b.last = now;
            } else { b.n += frames * dt * b.per_s; }
        }
        let (ckind, fkind) = (pick(self.mix_t[CFX], 8.0), pick(self.mix_t[FX_TYPE], 16.0).min(fx::NAMES.len() - 1));
        let list = fx::beats(fkind);
        let set = fx::Set { kind: fkind, on: self.mix_t[FX_ON] > 0.5, level: self.mix_t[FX_LEVEL], beats: list[pick(self.mix_t[FX_BEAT + fkind], 32.0).min(list.len() - 1)] };
        let fch = pick(self.mix_t[FX_CH], 8.0);
        if fch != self.fx_ch { self.fx_ch = fch; self.fx.clear(); }
        let src = if fch < DECKS { fch } else { pick(self.mix_t[LEADER], 8.0).min(DECKS - 1) };
        let fx_on = fch <= fx::MASTER && !self.fx.idle(&set);
        let (fb, fps) = (self.decks[src].beat.n, self.decks[src].beat.per_s);
        for (n, fr) in out.chunks_exact_mut(ch).enumerate() {
            let t = t0 + n as f64 * dt;
            for i in 0..MIX_COUNT { self.mix[i] += (self.mix_t[i] - self.mix[i]) * k; }
            for i in 0..DECKS + 4 { self.loc[i] += (target[i] - self.loc[i]) * k; }
            let mut main = [0f32; 2];
            let mut phones = [0f32; 2];
            for d in 0..DECKS {
                let dk = &mut self.decks[d];
                if dk.queued > 0 {
                    let nx = dk.queue[0];
                    if t >= nx.t || nx.t - t > 2.0 {
                        dk.queue.copy_within(1..dk.queued, 0);
                        dk.queued -= 1;
                        let c = &dk.cur.st;
                        let jump = (c.pos_at(nx.t) - nx.pos_at(nx.t)).abs() > 2e-4
                            || c.track != nx.track
                            || (c.rate == 0.0) != (nx.rate == 0.0)
                            // A loop switched on or off while its end was blending.
                            || c.looping != nx.looping && (c.seam(c.pos_at(nx.t)).is_some() || nx.seam(nx.pos_at(nx.t)).is_some());
                        let track = match &dk.loaded { Some(x) if x.id == nx.track => Some(x.clone()), _ => None };
                        let mut new = Voice::new(nx, track);
                        if jump {
                            dk.old = Some(std::mem::replace(&mut dk.cur, new));
                            dk.fade = 0.0;
                        } else { (new.g, new.t) = (dk.cur.g, dk.cur.t); dk.cur = new; }
                    }
                }
                let mut x = Self::voice(&self.sinc, &dk.tape, &mut dk.cur, t, self.sr);
                if dk.fade < 1.0 {
                    if let Some(o) = &mut dk.old {
                        let y = Self::voice(&self.sinc, &dk.tape, o, t, self.sr);
                        // A start from standstill keeps its attack: only the old sound fades.
                        let a = if o.st.rate == 0.0 { (dk.fade * 6.0).min(1.0) as f32 } else { dk.fade as f32 };
                        let b = 1.0 - dk.fade as f32;
                        for c in 0..2 { x[c] = x[c] * a + y[c] * b; }
                    }
                    dk.fade += fstep;
                    if dk.fade >= 1.0 { dk.old = None; }
                }
                let m = &self.mix[d * 6..d * 6 + 6];
                let g = trim_gain(m[0]);
                x = [x[0] * g, x[1] * g];
                x = dk.eq.run(&self.eqc, x, [eq_gain(m[3]), eq_gain(m[2]), eq_gain(m[1])]);
                dk.fk += (if ckind == fx::FILTER { m[4] } else { 0.5 } - dk.fk) * k;
                x = dk.flt.run(x, dk.fk, fg[d]);
                x = dk.color.run(x, ckind, m[4], self.sr / dk.beat.per_s);
                self.peaks[d] = self.peaks[d].max(x[0].abs()).max(x[1].abs());
                let xf = self.mix[XFADER];
                let (l, r, a) = ((2.0 * (1.0 - xf)).min(1.0), (2.0 * xf).min(1.0), self.mix[ASSIGN + d]);
                let xg = if a < 0.5 { l + (1.0 - l) * a * 2.0 } else { 1.0 + (r - 1.0) * (a - 0.5) * 2.0 };
                let fg = m[5] * m[5] * (xg * std::f32::consts::FRAC_PI_2).sin();
                let mut y = [x[0] * fg, x[1] * fg];
                // After the fader, so an echo rings on when you pull it down.
                if fx_on && fch == d { y = self.fx.run(y, &set, fb + n as f64 * dt * fps, self.sr / fps); }
                for c in 0..2 {
                    main[c] += y[c];
                    phones[c] += x[c] * self.loc[d];
                }
            }
            if fx_on && fch == fx::MASTER { main = self.fx.run(main, &set, fb + n as f64 * dt * fps, self.sr / fps); }
            // Recorded as mixed, however loud the speakers are turned.
            if let Some(r) = &mut self.record { let _ = r.push(self.top[2].run(main, self.sr as f32)); }
            let l = &self.loc;
            for c in 0..2 {
                phones[c] = (phones[c] * (1.0 - l[DECKS]) + main[c] * l[DECKS] * l[DECKS + 3]) * l[DECKS + 1];
                main[c] *= l[DECKS + 2];
            }
            // The preview is always audible, wherever the headphone mix stands.
            if let Some(v) = &mut self.preview { let s = v.next(self.sr); for c in 0..2 { phones[c] += s[c] * l[DECKS + 1]; } }
            main = self.top[0].run(main, self.sr as f32);
            phones = self.top[1].run(phones, self.sr as f32);
            for c in 0..2 {
                let m = main[c];
                self.peaks[DECKS] = self.peaks[DECKS].max(m.abs());
                let p = phones[c];
                if c < ch { fr[c] = m; }
                if ch >= 4 { fr[c + 2] = p; }
            }
            for s in fr.iter_mut().skip(4.min(ch)) { *s = 0.0; }
        }
        for d in &mut self.decks {
            for f in &mut d.eq.f { for z in &mut f.z { for v in z { if v.abs() < 1e-20 { *v = 0.0; } } } }
        }
    }

    /// How far the preview has played.
    pub fn previewed(&self) -> Option<f32> { self.preview.as_ref().map(|v| v.pos) }
    /// Whether Master Tempo's fine sound is fully in use on a deck.
    pub fn on_tape(&self, d: usize) -> bool { self.decks[d].cur.t.x >= 1.0 }
    pub fn position(&self, d: usize, t: f64) -> f64 { self.decks[d].cur.st.pos_at(t) }
}

/// Turns the volume down for a moment when the sum gets too loud, instead of
/// bending the waveform, which would sound harsh on every kick. No delay: it
/// reacts at once and recovers within a tenth of a second.
#[derive(Clone, Copy)]
struct Limiter { env: f32 }
impl Default for Limiter { fn default() -> Self { Self { env: 0.0 } } }
impl Limiter {
    const TOP: f32 = 0.98;
    #[inline]
    fn run(&mut self, x: [f32; 2], sr: f32) -> [f32; 2] {
        let p = x[0].abs().max(x[1].abs());
        self.env = if p > self.env { p } else { self.env + (p - self.env) * (1.0 / (0.09 * sr)) };
        if self.env <= Self::TOP { return x; }
        let g = Self::TOP / self.env;
        [x[0] * g, x[1] * g]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    fn sine(hz: f64) -> TrackRef {
        let audio: Vec<f32> = (0..96000).flat_map(|i| { let s = ((i as f64 * hz * std::f64::consts::TAU / 48000.0).sin() * 0.5) as f32; [s, s] }).collect();
        Arc::new(Track { id: 7, meta: Default::default(), rate: 48000.0, audio: audio.into(), wave: Default::default(), wave_off: 0.0, onsets: Default::default(), first_sound: 0.0, fine: Default::default() })
    }
    fn setup(hz: f64) -> Engine {
        let mut e = Engine::new(48000.0);
        e.apply(EngineMsg::Track(0, Some(sine(hz))));
        e.apply(EngineMsg::Mix(mix_id(0, Param::Fader), 1.0));
        e.apply(EngineMsg::Local(Local { master: 1.0, ..Default::default() }));
        e.apply(EngineMsg::Deck(0, DeckState { track: 7, rate: 1.0, playing: true, ..Default::default() }));
        e
    }
    fn rms(b: &[f32]) -> f32 { (b.iter().map(|x| x * x).sum::<f32>() / b.len() as f32).sqrt() }
    #[test]
    fn flat_eq_is_transparent_and_kill_is_silent() {
        for hz in [60.0, 250.0, 1000.0, 2500.0, 8000.0] {
            let mut e = setup(hz);
            let mut b = vec![0f32; 48000];
            e.render(&mut b, 2, 0.0, 1.0 / 48000.0);
            let r = rms(&b[24000..]);
            assert!((r - 0.3535).abs() < 0.015, "{hz} Hz: {r}");
        }
        let mut e = setup(1000.0);
        for p in [Param::Low, Param::Mid, Param::High] { e.apply(EngineMsg::Mix(mix_id(0, p), 0.0)); }
        let mut b = vec![0f32; 96000];
        e.render(&mut b, 2, 0.0, 1.0 / 48000.0);
        assert!(rms(&b[48000..]) < 1e-4);
    }
    #[test]
    fn no_click_on_jump() {
        let mut e = setup(200.0);
        let mut b = vec![0f32; 9600];
        e.render(&mut b, 2, 0.0, 1.0 / 48000.0);
        e.apply(EngineMsg::Deck(0, DeckState { track: 7, rate: 1.0, playing: true, t: 0.11, pos: 0.51234, ..Default::default() }));
        let mut c = vec![0f32; 9600];
        e.render(&mut c, 2, 0.1, 1.0 / 48000.0);
        let step = c.chunks(2).zip(c[2..].chunks(2)).map(|(a, b)| (a[0] - b[0]).abs()).fold(0.0, f32::max);
        assert!(step < 0.035, "{step}");
    }
    #[test]
    fn loops_wrap() {
        let s = DeckState { pos: 1.0, rate: 1.0, looping: Some((1.0, 1.5)), ..Default::default() };
        assert!((s.pos_at(0.7) - 1.2).abs() < 1e-9);
        assert!((s.pos_at(10.2) - 1.2).abs() < 1e-9);
    }
    /// Echoes and filters that die away must not get slower, nor ever go wild.
    #[test]
    fn effects_stay_quick_when_the_music_stops() {
        for safe in [false, true] {
            std::thread::spawn(move || {
                if safe { crate::audio::quick_zeros(); }
                let mut all = 0f64;
                for color in 0..6 { for kind in 0..fx::NAMES.len() {
                    let mut e = Engine::new(44100.0);
                    e.apply(EngineMsg::Mix(CFX, color as f32));
                    e.apply(EngineMsg::Mix(FX_TYPE, kind as f32)); e.apply(EngineMsg::Mix(FX_ON, 1.0)); e.apply(EngineMsg::Mix(FX_LEVEL, 0.8)); e.apply(EngineMsg::Mix(FX_CH, fx::MASTER as f32));
                    for d in 0..DECKS {
                        e.apply(EngineMsg::Mix(d * 6 + 4, if d % 2 == 0 { 0.2 } else { 0.8 }));
                        e.apply(EngineMsg::Track(d, Some(sine(200.0))));
                        // The music ends after two seconds.
                        e.apply(EngineMsg::Deck(d, DeckState { track: 7, rate: 1.0, playing: true, ..Default::default() }));
                    }
                    let mut b = [0f32; 512];
                    let (mut worst, mut loud) = (0f64, 0f32);
                    for k in 0..1400 {
                        let t = std::time::Instant::now();
                        e.render(&mut b, 4, k as f64 * 128.0 / 44100.0, 1.0 / 44100.0);
                        if k > 100 { let us = t.elapsed().as_secs_f64() * 1e6; if k % 8 == 0 { worst = worst.max(us); } }
                        for x in &b { assert!(x.is_finite()); loud = loud.max(x.abs()); }
                    }
                    assert!(loud <= 1.0, "colour {color}, effect {kind}: {loud}");
                    all = all.max(worst);
                } }
                println!("protected: {safe}, slowest block {all:.0} µs of 2902");
            }).join().unwrap();
        }
    }
    #[test]
    fn four_decks_fit_the_smallest_buffer() {
        let mut e = Engine::new(44100.0);
        for d in 0..DECKS {
            e.apply(EngineMsg::Track(d, Some(sine(300.0))));
            e.apply(EngineMsg::Deck(d, DeckState { track: 7, rate: 1.03, playing: true, looping: Some((0.5, 1.5)), ..Default::default() }));
        }
        let mut b = [0f32; 256];
        let n = 4000;
        let t = std::time::Instant::now();
        for k in 0..n { e.render(&mut b, 4, k as f64 * 64.0 / 44100.0, 1.0 / 44100.0); }
        let us = t.elapsed().as_secs_f64() / n as f64 * 1e6;
        println!("four decks: {us:.0} µs per 64-frame block, of {:.0} µs available", 64.0 / 44100.0 * 1e6);
        assert!(us < 725.0, "{us}");
    }
    fn play(t: TrackRef, st: DeckState, secs: f64) -> Vec<f32> {
        let mut e = Engine::new(48000.0);
        e.apply(EngineMsg::Track(0, Some(t)));
        e.apply(EngineMsg::Mix(mix_id(0, Param::Fader), 1.0));
        e.apply(EngineMsg::Local(Local { master: 1.0, ..Default::default() }));
        e.apply(EngineMsg::Deck(0, DeckState { track: 7, playing: true, ..st }));
        let mut b = vec![0f32; (secs * 48000.0) as usize * 2];
        for (k, c) in b.chunks_mut(128).enumerate() { e.render(c, 2, k as f64 * 64.0 / 48000.0, 1.0 / 48000.0); }
        b.chunks(2).map(|c| c[0]).collect()
    }
    fn hz(x: &[f32]) -> f64 {
        let z: Vec<f64> = x.windows(2).enumerate().filter(|(_, w)| w[0] < 0.0 && w[1] >= 0.0).map(|(i, w)| i as f64 + (-w[0] / (w[1] - w[0])) as f64).collect();
        (z.len() - 1) as f64 * 48000.0 / (z[z.len() - 1] - z[0])
    }
    fn long_sine(f: f64) -> TrackRef {
        let audio: Vec<f32> = (0..48000 * 20).flat_map(|i| { let s = ((i as f64 * f * std::f64::consts::TAU / 48000.0).sin() * 0.4) as f32; [s, s] }).collect();
        Arc::new(Track { id: 7, meta: Default::default(), rate: 48000.0, audio: audio.into(), wave: Default::default(), wave_off: 0.0, onsets: Default::default(), first_sound: 0.0, fine: Default::default() })
    }
    #[test]
    fn master_tempo_keeps_the_key() {
        for f in [55.0, 220.0, 1000.0] {
            for rate in [0.94, 1.0, 1.013, 1.06, 1.16] {
                let st = DeckState { rate, tempo: rate, pos: 1.0, ..Default::default() };
                let off = hz(&play(long_sine(f), st, 4.0)[9600..]);
                assert!((off / f - rate).abs() < 0.001, "{off}");
                let x = play(long_sine(f), DeckState { keylock: true, ..st }, 4.0);
                let x = &x[9600..];
                let on = hz(x);
                let level: Vec<f32> = x.chunks(4800).map(rms).collect();
                let (lo, hi) = level.iter().fold((9f32, 0f32), |a, v| (a.0.min(*v), a.1.max(*v)));
                println!("{f} Hz at {rate}: {on:.2} Hz, level varies {:.2} dB", 20.0 * (hi / lo).log10());
                assert!((on / f - 1.0).abs() < 0.004, "{f} at {rate}: {on}");
                assert!(hi / lo < 1.12, "{f} at {rate}: {lo}..{hi}");
            }
            let up = hz(&play(long_sine(f), DeckState { rate: 1.0, key: 3, pos: 1.0, ..Default::default() }, 4.0)[9600..]);
            assert!((up / f / 2f64.powf(0.25) - 1.0).abs() < 0.006, "{up}");
        }
    }
    /// Drum hits over a bass line must stay on the beat to the millisecond.
    #[test]
    fn master_tempo_keeps_the_beat() {
        let mut audio = vec![0f32; 48000 * 30 * 2];
        for i in 0..audio.len() / 2 {
            let t = i as f64 / 48000.0;
            let p = t % 0.48;
            let s = 0.12 * (t * 98.0 * std::f64::consts::TAU).sin() + (-p * 30.0).exp() * 0.7 * (p * 1900.0 * std::f64::consts::TAU).cos();
            audio[2 * i] = s as f32; audio[2 * i + 1] = s as f32;
        }
        let onsets = crate::decode::onsets(&audio, 48000.0);
        assert!((58..=64).contains(&onsets.len()), "{}", onsets.len());
        let t = Arc::new(Track { id: 7, meta: Default::default(), rate: 48000.0, audio: audio.into(), wave: Default::default(), wave_off: 0.0, onsets: onsets.into(), first_sound: 0.0, fine: Default::default() });
        for rate in [0.90, 0.92, 0.95, 0.98, 1.01, 1.03, 1.05, 1.08, 1.10, 1.16] {
            let x = play(t.clone(), DeckState { rate, tempo: rate, keylock: true, pos: 0.1, ..Default::default() }, 20.0);
            let (mut worst, mut n, mut i, mut extra) = (0f64, 0, 0, 0);
            while i < x.len() {
                if x[i].abs() > 0.45 {
                    let at = 0.1 + i as f64 / 48000.0 * rate;
                    let e = (at / 0.48 - (at / 0.48).round()) * 0.48 / rate;
                    if e.abs() > 0.05 { extra += 1; }
                    worst = worst.max(e.abs()); n += 1; i += 9600;
                } else { i += 1; }
            }
            println!("rate {rate}: {n} hits, worst {:.2} ms off", worst * 1000.0);
            assert!(worst < 0.0012 && extra == 0, "{rate}: {worst}");
            assert!((n as f64 - 20.0 * rate / 0.48).abs() < 2.0, "{n} hits");
        }
    }
    #[test]
    fn master_tempo_fits_too() {
        let mut e = Engine::new(44100.0);
        for d in 0..DECKS {
            e.apply(EngineMsg::Track(d, Some(long_sine(87.0))));
            e.apply(EngineMsg::Deck(d, DeckState { track: 7, rate: 1.08, tempo: 1.08, playing: true, keylock: true, ..Default::default() }));
        }
        let mut b = [0f32; 256];
        let (mut worst, mut sum) = (0f64, 0f64);
        for k in 0..10000 {
            let t = std::time::Instant::now();
            e.render(&mut b, 4, k as f64 * 64.0 / 44100.0, 1.0 / 44100.0);
            let us = t.elapsed().as_secs_f64() * 1e6;
            sum += us; if k > 100 { worst = worst.max(us); }
        }
        println!("four decks with Master Tempo: {:.0} µs on average, {worst:.0} µs at worst, of 1451", sum / 10000.0);
        assert!(sum / 10000.0 < 725.0);
    }

    /// The master reaches the headphones only with MASTER CUE on.
    #[test]
    fn headphones_keep_the_master_out() {
        let n = 48000 * 4;
        let audio: Vec<f32> = (0..n).flat_map(|i| [(i as f32 * 0.05).sin() * 0.5; 2]).collect();
        let t = Arc::new(Track { id: 5, meta: Default::default(), rate: 48000.0, audio: audio.into(), wave: Default::default(), wave_off: 0.0, onsets: Default::default(), first_sound: 0.0, fine: Default::default() });
        let level = |l: Local| {
            let mut e = Engine::new(48000.0);
            e.apply(EngineMsg::Track(0, Some(t.clone())));
            e.apply(EngineMsg::Deck(0, DeckState { track: 5, playing: true, rate: 1.0, ..Default::default() }));
            e.apply(EngineMsg::Mix(mix_id(0, Param::Fader), 1.0));
            e.apply(EngineMsg::Local(l));
            let mut b = vec![0f32; 48000 * 4];
            e.render(&mut b, 4, 0.0, 1.0 / 48000.0);
            let top = |c: usize| b[96000..].chunks_exact(4).fold(0f32, |a, f| a.max(f[c].abs()));
            (top(0), top(2))
        };
        for cue_mix in [0.0, 0.5, 1.0] {
            let (m, p) = level(Local { cue_mix, ..Default::default() });
            assert!(m > 0.1 && p < 1e-4, "mix {cue_mix}: master {m}, headphones {p}");
        }
        assert!(level(Local { cue_mix: 0.5, master_cue: true, ..Default::default() }).1 > 0.05);
        assert!(level(Local { pfl: [true, false, false, false], ..Default::default() }).1 > 0.05);
    }

    /// Long effect cycles turn over on the first beat of a bar, also after jumps.
    #[test]
    fn effects_count_from_the_downbeat() {
        let grid = Grid { first: 3, ..Grid::constant(120.0, 0.1, 100.0) };
        let t = Arc::new(Track { id: 5, meta: TrackMeta { grid: grid.clone(), ..Default::default() }, rate: 48000.0, audio: vec![0.0; 48000 * 2 * 60].into(), wave: Default::default(), wave_off: 0.0, onsets: Default::default(), first_sound: 0.0, fine: Default::default() });
        let mut e = Engine::new(48000.0);
        e.apply(EngineMsg::Track(0, Some(t)));
        let mut b = vec![0f32; 480 * 2];
        let mut now = 0.0;
        for (on, pos) in [(0.0, 0.0), (0.0, 13.3), (1.0, 21.6), (1.0, 7.7)] {
            e.apply(EngineMsg::Mix(FX_ON, on));
            e.apply(EngineMsg::Deck(0, DeckState { track: 5, playing: true, rate: 1.0, pos, t: now, ..Default::default() }));
            for _ in 0..80 {
                e.render(&mut b, 2, now, 1.0 / 48000.0);
                now += 0.01;
            }
            let at = grid.beat_at(pos + 0.79);
            let bar = (at + 2.0).rem_euclid(4.0);
            let n = e.decks[0].beat.n.rem_euclid(4.0);
            assert!((n - bar).abs() < 0.03, "effect at {n}, bar at {bar}");
            assert_eq!(grid.is_downbeat(at.floor() as i64), n < 1.0);
        }
    }

    /// Two loud tracks at once must not sound harsh: little is added to the tones.
    #[test]
    fn loud_mixes_stay_clean() {
        let mut l = Limiter::default();
        let sr = 48000.0;
        let n = 48000;
        let (mut top, mut dirt, mut all) = (0f32, 0.0f64, 0.0f64);
        // 60 Hz and 1 kHz at 1.6 together; anything that is neither is distortion.
        let x: Vec<f32> = (0..n).map(|i| { let t = i as f32 / sr; (t * 60.0 * 6.2832).sin() * 0.9 + (t * 1000.0 * 6.2832).sin() * 0.7 }).collect();
        let y: Vec<f32> = x.iter().map(|v| l.run([*v, *v], sr)[0]).collect();
        let (a, b) = (&x[n / 2..], &y[n / 2..]);
        let g = a.iter().zip(b).map(|(a, b)| (a * b) as f64).sum::<f64>() / a.iter().map(|a| (a * a) as f64).sum::<f64>();
        for (a, b) in a.iter().zip(b) { top = top.max(b.abs()); dirt += (*b as f64 - *a as f64 * g).powi(2); all += (*b as f64).powi(2); }
        let part = (dirt / all).sqrt();
        println!("loud mix: peak {top:.3}, added {:.1}%", part * 100.0);
        assert!(top <= 0.981 && part < 0.04);
        // Below the top nothing changes at all.
        let mut l = Limiter::default();
        assert!((0..9999).all(|i| { let v = (i as f32 * 0.1).sin() * 0.97; l.run([v, -v], sr) == [v, -v] }));
    }
    #[test]
    fn a_corrected_grid_is_not_heard() {
        let run = |fix: bool| {
            let mut e = Engine::new(48000.0);
            let t = sine(200.0);
            e.apply(EngineMsg::Track(0, Some(t.clone())));
            e.apply(EngineMsg::Mix(mix_id(0, Param::Fader), 1.0));
            e.apply(EngineMsg::Local(Local { master: 1.0, ..Default::default() }));
            e.apply(EngineMsg::Deck(0, DeckState { track: 7, rate: 1.0, playing: true, ..Default::default() }));
            let mut out = vec![];
            for i in 0..200 {
                if fix && i % 40 == 20 { e.apply(EngineMsg::Track(0, Some(Arc::new(t.regrid(&Slim { bpm: 100.0 + i as f64, at: 0.0, first: 1, beats: vec![] }, None))))); }
                let mut b = [0f32; 256];
                e.render(&mut b, 2, i as f64 * 128.0 / 48000.0, 1.0 / 48000.0);
                out.extend(b);
            }
            out
        };
        assert!(run(true) == run(false));
    }
}
