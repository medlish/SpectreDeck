//! Master Tempo and key shift, made with the Rubber Band library's fine engine.
//!
//! One calculation can take longer than a whole sound buffer, so each deck has
//! its own thread that works about 45 ms ahead. The track is in memory and the
//! deck's course is known, so this adds no delay: every finished frame carries
//! the track position it belongs to, and the sound engine picks the frame for
//! the position it needs. After a jump or a start a simpler method in the
//! engine bridges the moment until this has caught up.
//!
//! The track is read at the deck's speed, which moves the pitch, and Rubber
//! Band then only puts the pitch right. As many frames come out as go in, so
//! nothing can drift, however the tempo moves.
use crate::engine::{pitch, EngineMsg, Frame, Sinc};
use crate::model::*;
use crossbeam_channel::{unbounded, RecvTimeoutError, Sender};
use std::collections::VecDeque;
use std::ffi::{c_double, c_int, c_uint, c_void};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Duration;

extern "C" {
    fn rubberband_new(rate: c_uint, channels: c_uint, options: c_int, time: c_double, pitch: c_double) -> *mut c_void;
    fn rubberband_delete(s: *mut c_void);
    fn rubberband_reset(s: *mut c_void);
    fn rubberband_set_pitch_scale(s: *mut c_void, p: c_double);
    fn rubberband_get_start_delay(s: *mut c_void) -> c_uint;
    fn rubberband_get_samples_required(s: *mut c_void) -> c_uint;
    fn rubberband_set_max_process_size(s: *mut c_void, n: c_uint);
    fn rubberband_process(s: *mut c_void, input: *const *const f32, n: c_uint, last: c_int);
    fn rubberband_available(s: *mut c_void) -> c_int;
    fn rubberband_retrieve(s: *mut c_void, out: *const *mut f32, n: c_uint) -> c_uint;
}
/// Real time, fine engine, no threads of its own, stereo kept together, smooth pitch changes.
const OPTIONS: c_int = 0x0000_0001 | 0x2000_0000 | 0x0001_0000 | 0x1000_0000 | 0x0400_0000;
const MAX: usize = 512;
/// Seconds of sound kept ready.
const AHEAD: f64 = 0.045;

struct Band { s: *mut c_void, rate: u32, /** Frames of delay at the original pitch. */ delay: f64 }
unsafe impl Send for Band {}
impl Band {
    fn new(rate: u32) -> Option<Self> {
        // SAFETY: plain C interface; the pointer is checked and freed once, in drop.
        unsafe {
            let s = rubberband_new(rate, 2, OPTIONS, 1.0, 1.0);
            if s.is_null() { return None; }
            rubberband_set_max_process_size(s, MAX as c_uint);
            Some(Self { s, rate, delay: rubberband_get_start_delay(s) as f64 })
        }
    }
}
impl Drop for Band { fn drop(&mut self) { unsafe { rubberband_delete(self.s) } } }

/// Makes the sound for one deck. Has no thread or clock, so it can be tested.
pub struct Maker {
    band: Option<Band>, sinc: Arc<Sinc>, track: Option<TrackRef>, st: DeckState,
    out: Option<rtrb::Producer<Frame>>, lost: Arc<AtomicU32>, lost_seen: u32,
    active: bool, run: u32, begun: f64,
    /// Next position to read, positions read so far, and frames in and out.
    feed: f64, fed: VecDeque<f64>, dropped: u64, got: u64,
    /// Nothing before this position is handed over.
    first: Option<f64>, last: f64, x: [Vec<f32>; 2], seed: u32, shift: f64,
}
impl Maker {
    pub fn new(sinc: Arc<Sinc>) -> Self {
        Self { band: None, sinc, track: None, st: DeckState::default(), out: None, lost: Default::default(), lost_seen: 0, active: false, run: 0, begun: 0.0, feed: 0.0, fed: VecDeque::new(), dropped: 0, got: 0, first: None, last: 0.0, x: [vec![0.0; 8192], vec![0.0; 8192]], seed: 0x9E37_79B9, shift: 0.0 }
    }
    /// A fresh connection to the sound engine: this returns the engine's end.
    pub fn connect(&mut self, d: usize) -> EngineMsg {
        let (p, c) = rtrb::RingBuffer::new(1 << 14);
        self.out = Some(p);
        self.lost = Default::default();
        self.lost_seen = 0;
        self.active = false;
        EngineMsg::Tape(d, c, self.lost.clone())
    }
    pub fn track(&mut self, t: Option<TrackRef>) {
        // With only its beat grid corrected, the sound stays the same.
        if !matches!((&t, &self.track), (Some(a), Some(b)) if std::sync::Arc::ptr_eq(&a.audio, &b.audio)) { self.active = false; }
        self.track = t;
    }
    pub fn state(&mut self, s: DeckState) {
        let o = std::mem::replace(&mut self.st, s);
        if !self.active { return; }
        let jump = o.track != s.track || (o.pos_at(s.t) - s.pos_at(s.t)).abs() > 0.004;
        // A changed loop matters if sound beyond the point of change is already made.
        let turned = o.looping != s.looping && (s.looping.map_or(false, |(_, b)| self.feed > b) || o.looping.is_some() && self.feed < s.pos_at(s.t));
        if jump || turned { self.active = false; }
    }

    fn restart(&mut self, p: f64, now: f64) {
        let Some(b) = &self.band else { return };
        unsafe { rubberband_reset(b.s) };
        self.run = self.run.wrapping_add(1);
        self.active = true;
        self.begun = now;
        // A run-up from the real sound before this point, so it is settled when it counts.
        self.feed = p - (b.delay * 1.6 + 1024.0) * self.st.rate / b.rate as f64;
        self.fed.clear();
        (self.dropped, self.got) = (0, 0);
        (self.first, self.last) = (Some(p), p);
        self.lost_seen = self.lost.load(Relaxed);
    }

    /// Does one piece of work if any is due. True if there is more to do now.
    pub fn step(&mut self, now: f64, rate: u32) -> bool {
        let (Some(k), Some(tr)) = (pitch(&self.st), self.track.clone()) else { self.active = false; return false };
        if self.out.is_none() || rate == 0 || tr.id != self.st.track { return false; }
        if self.band.as_ref().map_or(true, |b| b.rate != rate) { self.band = Band::new(rate); self.active = false; }
        let want = self.st.pos_at(now);
        if self.active && self.lost.load(Relaxed) != self.lost_seen && now - self.begun > 0.06 { self.active = false; }
        if !self.active { self.restart(want, now); }
        let Some(b) = &self.band else { return false };
        let s = &self.st;
        let mut ahead = self.last - want;
        if let Some((a, e)) = s.looping { if ahead < 0.0 && self.last >= a && want < e { ahead += e - a; } }
        if self.first.is_none() && ahead / s.rate > AHEAD { return false; }
        // Read the track at the deck's speed.
        let ratio = (k / s.rate).clamp(0.2, 5.0);
        let n = unsafe { rubberband_set_pitch_scale(b.s, ratio); (rubberband_get_samples_required(b.s) as usize).clamp(1, MAX) };
        let step = s.rate / rate as f64;
        // The run-up before a start beyond the loop's end does not turn back.
        let turns = |first: Option<f64>| s.looping.map_or(false, |(_, e)| first.map_or(true, |f| f < e));
        for i in 0..n {
            let y = if turns(self.first) { self.sinc.looped(&tr, self.feed, s) } else { self.sinc.read(&tr, self.feed) };
            // As quiet as the noise of a CD. The library misjudges sound without any noise.
            self.seed ^= self.seed << 13; self.seed ^= self.seed >> 17; self.seed ^= self.seed << 5;
            let hiss = (self.seed as f32 / u32::MAX as f32 - 0.5) * 3e-5;
            (self.x[0][i], self.x[1][i]) = (y[0] + hiss, y[1] + hiss);
            self.fed.push_back(self.feed);
            self.feed += step;
            if let Some((a, e)) = s.looping { if self.feed >= e && self.feed - step < e && self.first.map_or(true, |f| f < e) { self.feed = a + (self.feed - e); } }
        }
        unsafe {
            rubberband_process(b.s, [self.x[0].as_ptr(), self.x[1].as_ptr()].as_ptr(), n as c_uint, 0);
            loop {
                let m = (rubberband_available(b.s).max(0) as usize).min(8192);
                if m == 0 { break; }
                let m = rubberband_retrieve(b.s, [self.x[0].as_mut_ptr(), self.x[1].as_mut_ptr()].as_ptr(), m as c_uint) as usize;
                if m == 0 { break; }
                // Output frame g belongs to this input frame.
                let shift = b.delay * (1.0 - 1.0 / ratio);
                if self.got == 0 { self.shift = shift; }
                for i in 0..m {
                    // A new tempo changes the delay. The labels glide there: a step in
                    // them would tear the engine off the tape.
                    self.shift += (shift - self.shift).clamp(-0.02, 0.02);
                    let at = self.got as f64 + self.shift - self.dropped as f64;
                    self.got += 1;
                    if at < 0.0 { continue; }
                    let j = at as usize;
                    let Some(&p) = self.fed.get(j) else { continue };
                    let pos = p + (at - j as f64) * step;
                    if let Some(f) = self.first { if pos < f || pos > f + 0.05 { continue; } self.first = None; }
                    self.last = pos;
                    if let Some(o) = &mut self.out { let _ = o.push(Frame { pos, run: self.run, s: [self.x[0][i], self.x[1][i]] }); }
                }
            }
        }
        while self.fed.len() > 3 * 8192 { self.fed.pop_front(); self.dropped += 1; }
        true
    }
}

pub enum Msg { Track(Option<TrackRef>), State(DeckState), Connect }

/// One thread per deck.
pub struct Stretch { tx: Vec<Sender<Msg>>, tapes: Vec<crossbeam_channel::Receiver<EngineMsg>> }
impl Stretch {
    pub fn start(clock: Arc<crate::audio::Clock>, rate: Arc<crate::audio::Meters>) -> Self {
        let sinc = Arc::new(Sinc::new());
        let (mut tx, mut tapes) = (vec![], vec![]);
        for d in 0..DECKS {
            let (a, rx) = unbounded::<Msg>();
            let (tape, c) = unbounded();
            let (sinc, clock, rate) = (sinc.clone(), clock.clone(), rate.clone());
            let _ = std::thread::Builder::new().name(format!("master tempo {}", d + 1)).spawn(move || {
                #[cfg(windows)]
                unsafe { use windows_sys::Win32::System::Threading::*; SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST); }
                let mut m = Maker::new(sinc);
                let mut wait = Duration::from_millis(50);
                loop {
                    match rx.recv_timeout(wait) {
                        Ok(Msg::Track(t)) => m.track(t),
                        Ok(Msg::State(s)) => m.state(s),
                        Ok(Msg::Connect) => { let _ = tape.send(m.connect(d)); }
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(_) => return,
                    }
                    if !rx.is_empty() { wait = Duration::ZERO; continue; }
                    let more = m.step(clock.session(), rate.rate.load(Relaxed));
                    wait = if more { Duration::ZERO } else if m.active { Duration::from_millis(3) } else { Duration::from_millis(50) };
                }
            });
            tx.push(a); tapes.push(c);
        }
        Self { tx, tapes }
    }
    /// Pass on what concerns this module.
    pub fn tell(&self, m: &EngineMsg) {
        let (d, m) = match m { EngineMsg::Deck(d, s) => (*d, Msg::State(*s)), EngineMsg::Track(d, t) => (*d, Msg::Track(t.clone())), _ => return };
        let _ = self.tx[d].send(m);
    }
    /// New connections for a new sound engine.
    pub fn connect(&self) -> Vec<EngineMsg> {
        (0..DECKS).filter_map(|d| { self.tx[d].send(Msg::Connect).ok()?; self.tapes[d].recv_timeout(Duration::from_millis(500)).ok() }).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Engine;
    const SR: f64 = 44100.0;
    struct Booth { e: Engine, m: Maker, now: f64, out: Vec<f32>, st: DeckState }
    impl Booth {
        fn new(audio: Vec<f32>, st: DeckState) -> Self {
            let onsets = crate::decode::onsets(&audio, SR);
            let t = Arc::new(Track { id: 7, meta: Default::default(), rate: SR, audio: audio.into(), wave: Default::default(), wave_off: 0.0, onsets: onsets.into(), first_sound: 0.0, fine: Default::default() });
            let (mut e, mut m) = (Engine::new(SR), Maker::new(Arc::new(Sinc::new())));
            e.apply(m.connect(0));
            e.apply(EngineMsg::Track(0, Some(t.clone()))); m.track(Some(t));
            e.apply(EngineMsg::Mix(mix_id(0, Param::Fader), 1.0));
            e.apply(EngineMsg::Local(Local { master: 1.0, ..Default::default() }));
            let mut b = Booth { e, m, now: 0.0, out: vec![], st };
            b.set(DeckState { track: 7, playing: true, keylock: true, ..st });
            b
        }
        fn set(&mut self, s: DeckState) { self.st = s; self.e.apply(EngineMsg::Deck(0, s)); self.m.state(s); }
        /// The maker gets time for a few pieces of work per block, as on a real computer.
        fn run(&mut self, secs: f64, mut each: impl FnMut(&mut Self)) {
            let end = self.now + secs;
            while self.now < end {
                each(self);
                for _ in 0..3 { if !self.m.step(self.now, SR as u32) { break; } }
                let mut b = [0f32; 128];
                self.e.render(&mut b, 2, self.now, 1.0 / SR);
                self.out.extend(b.iter().step_by(2));
                self.now += 64.0 / SR;
            }
        }
    }
    fn beat(secs: usize) -> Vec<f32> {
        (0..44100 * secs).flat_map(|i| { let t = i as f64 / SR; let p = t % 0.48; let s = (0.12 * (t * 98.0 * std::f64::consts::TAU).sin() + (-p * 30.0).exp() * 0.7 * (p * 1900.0 * std::f64::consts::TAU).cos()) as f32; [s, s] }).collect()
    }
    /// Times of drum hits against where the deck says they are, in ms.
    fn hits(out: &[f32], pos: impl Fn(f64) -> f64) -> Vec<f64> {
        let (mut i, mut v) = (0, vec![]);
        while i < out.len() { if out[i].abs() > 0.33 { let p = pos(i as f64 / SR); v.push((p - (p / 0.48).round() * 0.48) * 1000.0); i += 9000; } else { i += 1; } }
        v
    }
    #[test]
    fn stays_on_the_beat() {
        for rate in [0.84, 0.94, 0.99, 1.02, 1.06, 1.16] {
            let st = DeckState { rate, tempo: rate, pos: 0.1, ..Default::default() };
            let mut b = Booth::new(beat(30), st);
            b.run(20.0, |_| {});
            let h = hits(&b.out, |t| 0.1 + t * rate);
            let worst = h.iter().fold(0f64, |a, x| a.max(x.abs()));
            println!("rate {rate}: {} hits, worst {worst:.2} ms", h.len());
            assert!(worst < 1.6 && (h.len() as f64 - 20.0 * rate / 0.48).abs() < 2.0, "{h:.2?}");
        }
    }
    #[test]
    fn moving_the_fader_and_jumping() {
        let mut b = Booth::new(beat(60), DeckState { rate: 1.0, tempo: 1.0, pos: 0.1, ..Default::default() });
        let mut line = vec![(0.0, b.st)];
        let mut k = 0;
        b.run(30.0, |b| {
            k += 1;
            let mut s = b.st;
            s.pos = s.pos_at(b.now); s.t = b.now;
            if k % 3 == 0 && k < 14000 { s.tempo = 1.0 + 0.05 * (b.now * 1.3).sin(); s.rate = s.tempo; }
            // Back by eight beats, now and then.
            else if k % 2000 == 1000 { s.pos = (s.pos - 8.0 * 0.48).max(0.0); } else { return; }
            line.push((b.now, s)); b.set(s);
        });
        let h = hits(&b.out, |t| line[line.partition_point(|l| l.0 <= t) - 1].1.pos_at(t));
        let worst = h.iter().fold(0f64, |a, x| a.max(x.abs()));
        println!("fader in motion, jumps: {} hits, worst {worst:.2} ms, {} runs", h.len(), b.m.run);
        assert!(worst < 2.5 && h.len() > 55, "{h:.2?}");
        assert!(b.m.run < 14, "{} runs", b.m.run);
    }
    #[test]
    fn loops_run_on_the_tape() {
        let st = DeckState { rate: 1.05, tempo: 1.05, pos: 4.8, looping: Some((4.8, 4.8 + 0.96)), ..Default::default() };
        let mut b = Booth::new(beat(30), st);
        b.run(12.0, |_| {});
        let s = b.st;
        // (The channel fader is still opening at the very first hit.)
        let h = hits(&b.out, |t| s.pos_at(t))[1..].to_vec();
        let worst = h.iter().fold(0f64, |a, x| a.max(x.abs()));
        println!("loop: {} hits, worst {worst:.2} ms, {} runs, lost {}", h.len(), b.m.run, b.m.lost.load(Relaxed));
        assert!(worst < 2.0 && (h.len() as i32 - 25).abs() < 2 && b.m.run <= 2, "{h:.2?}");
    }
    /// A chord under the old and the new method: how much sound lies beside the notes.
    #[test]
    fn a_chord_stays_clean() {
        let f = [110.0, 138.6, 164.8, 220.0, 329.6, 440.0, 554.4, 659.3, 1318.5];
        let audio: Vec<f32> = (0..44100 * 14).flat_map(|i| { let t = i as f64 / SR; let s = f.iter().enumerate().map(|(k, f)| (t * f * std::f64::consts::TAU + k as f64 * 1.7).sin()).sum::<f64>() as f32 * 0.05; [s, s] }).collect();
        for rate in [0.94, 1.06, 1.12] {
            let st = DeckState { rate, tempo: rate, pos: 0.5, ..Default::default() };
            let noise = |x: &[f32]| {
                // Remove each note exactly (projection with a window), and see what is left.
                let n = x.len();
                let w: Vec<f64> = (0..n).map(|i| 0.5 - 0.5 * (i as f64 / n as f64 * std::f64::consts::TAU).cos()).collect();
                let mut y: Vec<f64> = x.iter().map(|v| *v as f64).collect();
                let all: f64 = y.iter().zip(&w).map(|(v, w)| v * v * w).sum();
                for _ in 0..3 { for f in f {
                    let (mut a, mut b, mut c) = (0.0, 0.0, 0.0);
                    for i in 0..n { let (s, k) = (i as f64 / SR * f * std::f64::consts::TAU).sin_cos(); a += y[i] * s * w[i]; b += y[i] * k * w[i]; c += w[i] * 0.5; }
                    for i in 0..n { let (s, k) = (i as f64 / SR * f * std::f64::consts::TAU).sin_cos(); y[i] -= a / c * s + b / c * k; }
                } }
                10.0 * (y.iter().zip(&w).map(|(v, w)| v * v * w).sum::<f64>() / all).log10()
            };
            let mut new = Booth::new(audio.clone(), st);
            new.run(8.0, |_| {});
            let mut old = Booth::new(audio.clone(), st);
            old.m.out = None;
            old.run(8.0, |_| {});
            let r = 3 * 44100..5 * 44100;
            let short = |o: &[f32]| { let v: Vec<f64> = o[r.clone()].chunks_exact(11025).map(noise).collect(); (v.iter().sum::<f64>() / v.len() as f64, v.iter().fold(-99f64, |a, x| a.max(*x))) };
            let ((a, aw), (b, bw)) = (short(&old.out), short(&new.out));
            println!("rate {rate}: beside the notes {a:.1} dB before (worst {aw:.1}), {b:.1} dB now (worst {bw:.1})");
            assert!(b < -25.0 && bw < -24.0 && b < a - 10.0);
        }
    }
    /// The same chord while the tempo fader moves: the notes must stay clean and free of pops.
    #[test]
    fn a_moving_fader_does_not_pop() {
        let f = [110.0, 138.6, 164.8, 220.0, 329.6, 440.0, 554.4, 659.3, 1318.5];
        let audio: Vec<f32> = (0..44100 * 24).flat_map(|i| { let t = i as f64 / SR; let s = f.iter().enumerate().map(|(k, f)| (t * f * std::f64::consts::TAU + k as f64 * 1.7).sin()).sum::<f64>() as f32 * 0.05; [s, s] }).collect();
        let mut bad = false;
        for speed in [0.3, 1.0, 3.0] {
            let mut b = Booth::new(audio.clone(), DeckState { rate: 1.0, tempo: 1.0, pos: 0.5, ..Default::default() });
            let (mut k, mut off, mut last) = (0, 0, 1.0f64);
            b.run(12.0, |b| {
                k += 1;
                if b.now > 1.0 && !b.e.on_tape(0) { off += 1; }
                // A fader reports every few milliseconds, in small steps.
                if k % 4 != 0 || b.now < 1.0 { return; }
                let tempo = ((1.03 + 0.05 * (b.now * speed).sin()) * 8000.0).round() / 8000.0;
                if tempo == last { return; }
                last = tempo;
                let mut s = b.st;
                s.pos = s.pos_at(b.now); s.t = b.now; s.tempo = tempo; s.rate = tempo;
                b.set(s);
            });
            // A pop is wide-band: the notes end at 1.3 kHz, so anything far above that is one.
            let mut hp = [0f32; 6];
            let hi: Vec<f32> = b.out.iter().map(|x| { let mut y = *x; for c in 0..3 { let z = y - hp[2 * c] + 0.55 * hp[2 * c + 1]; hp[2 * c] = y; hp[2 * c + 1] = z; y = z; } y }).collect();
            let peaks: Vec<f32> = hi[88200..].chunks(441).map(|c| c.iter().fold(0f32, |a, x| a.max(x.abs()))).collect();
            let mut sorted = peaks.clone(); sorted.sort_by(f32::total_cmp);
            let (mid, top) = (sorted[sorted.len() / 2], sorted[sorted.len() - 1]);
            let pops = peaks.iter().filter(|p| **p > mid * 4.0).count();
            println!("fader at speed {speed}: {pops} pops, loudest {:.1}x, {} runs, off the tape {off} blocks", top / mid, b.m.run);
            bad |= pops > 0 || b.m.run > 1 || off > 12; // (12: until it first takes over)
        }
        assert!(!bad);
    }
    /// A held chord in loops that do not fit it, with and without Master Tempo.
    #[test]
    fn loops_do_not_pop() {
        let f = [110.0, 138.6, 164.8, 220.0, 329.6, 440.0, 554.4, 659.3, 1318.5];
        let audio: Vec<f32> = (0..44100 * 24).flat_map(|i| { let t = i as f64 / SR; let s = f.iter().enumerate().map(|(k, f)| (t * f * std::f64::consts::TAU + k as f64 * 1.7).sin()).sum::<f64>() as f32 * 0.05; [s, s] }).collect();
        let mut bad = vec![];
        for (rate, keylock, key) in [(1.0, false, 0), (1.04, false, 0), (1.0, true, 0), (1.04, true, 0), (0.95, true, 0), (1.0, true, 3)] { for len in [0.2137, 0.4371, 1.713] {
            let st = DeckState { rate, tempo: rate, key, pos: 0.5, ..Default::default() };
            let mut b = Booth::new(audio.clone(), st);
            b.set(DeckState { keylock, ..b.st });
            let mut step = 0;
            b.run(12.0, |b| {
                // In at 3 s; every two seconds after 6 s out of it and back in.
                let due = b.now > 3.0 && step == 0 || b.now > 6.0 + (step as f64 - 1.0) && step > 0;
                if !due { return; }
                let mut s = b.st;
                s.pos = s.pos_at(b.now); s.t = b.now;
                s.looping = if step % 2 == 0 { Some((s.pos - 0.05, s.pos - 0.05 + len)) } else { None };
                step += 1;
                b.set(s);
            });
            let mut hp = [0f32; 6];
            let hi: Vec<f32> = b.out.iter().map(|x| { let mut y = *x; for c in 0..3 { let z = y - hp[2 * c] + 0.55 * hp[2 * c + 1]; hp[2 * c] = y; hp[2 * c + 1] = z; y = z; } y }).collect();
            let top = |a: f64, z: f64| hi[(a * SR) as usize..(z * SR) as usize].iter().fold(0f32, |a, x| a.max(x.abs()));
            // Against the same chord before the loop.
            let k = top(3.2, 12.0) / top(1.5, 2.9);
            println!("rate {rate} master tempo {keylock} key {key} loop {len}: {k:.1}x, {} runs", b.m.run);
            if k > 2.0 { bad.push((rate, keylock, key, len, k)); }
        } }
        assert!(bad.is_empty(), "{bad:.1?}");
    }
    /// The real threads against the real clock, four decks at once, with jumps.
    #[test]
    fn keeps_up_in_real_time() {
        let clock = Arc::new(crate::audio::Clock::new());
        let meters = Arc::new(crate::audio::Meters::default());
        meters.rate.store(SR as u32, Relaxed);
        let st = Stretch::start(clock.clone(), meters);
        let mut e = Engine::new(SR);
        for m in st.connect() { e.apply(m); }
        let audio: Vec<f32> = beat(30);
        let t = Arc::new(Track { id: 7, meta: Default::default(), rate: SR, onsets: crate::decode::onsets(&audio, SR).into(), audio: audio.into(), wave: Default::default(), wave_off: 0.0, first_sound: 0.0, fine: Default::default() });
        for d in 0..DECKS { let m = EngineMsg::Track(d, Some(t.clone())); st.tell(&m); e.apply(m); }
        let (mut on, mut all, mut next, mut worst) = (0u32, 0u32, 0.0, 0f64);
        let begin = clock.session();
        let mut b = [0f32; 128];
        let mut at = begin;
        while at < begin + 6.0 {
            while clock.session() < at { std::thread::sleep(Duration::from_micros(200)); }
            if at >= next {
                next = at + 1.5;
                for d in 0..DECKS { let m = EngineMsg::Deck(d, DeckState { track: 7, playing: true, keylock: true, rate: 1.04, tempo: 1.04, t: at, pos: 1.0 + d as f64 + (at - begin), ..Default::default() }); st.tell(&m); e.apply(m); }
            }
            let w = std::time::Instant::now();
            e.render(&mut b, 2, at, 1.0 / SR);
            worst = worst.max(w.elapsed().as_secs_f64() * 1000.0);
            for d in 0..DECKS { all += 1; on += e.on_tape(d) as u32; }
            at += 64.0 / SR;
        }
        println!("on the tape {:.1}% of the time with a jump every 1.5 s; slowest block {worst:.2} ms", on as f64 / all as f64 * 100.0);
        assert!(on as f64 / all as f64 > 0.85);
    }
}
