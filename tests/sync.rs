//! Two DJs, two engines and a deliberately terrible internet connection.
use spectredeck::{control::*, engine::*, model::*};
use std::sync::Arc;

struct Rng(u64);
impl Rng { fn f(&mut self) -> f64 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; (self.0 >> 11) as f64 / (1u64 << 53) as f64 } }

fn track(id: u64, bpm: f64) -> TrackRef {
    let mut r = Rng(id * 7919 + 1);
    let mut lp = 0.0f32;
    let audio: Vec<f32> = (0..44100 * 240).flat_map(|_| { lp += ((r.f() as f32 - 0.5) - lp) * 0.2; [lp, lp] }).collect();
    let hot = std::array::from_fn(|i| Some(HotCue { start: 20.0 + i as f64 * 15.0, end: None, rgb: [0; 3], spot: None }));
    Arc::new(Track { id, meta: TrackMeta { bpm, grid: Grid::constant(bpm, 0.123, 240.0), hot, ..Default::default() }, rate: 44100.0, audio: audio.into(), wave: Default::default(), wave_off: 0.0, onsets: Default::default(), first_sound: 0.0, fine: Default::default() })
}

struct Dj { core: Core, eng: Engine, clock_err: f64, drift: f64, audio: Vec<f32>, block: usize }
impl Dj {
    fn new(p: u8, err: f64, drift: f64, block: usize) -> Self { Self { core: Core::new(p), eng: Engine::new(48000.0), clock_err: err, drift, audio: vec![], block } }
    fn clock(&self, t: f64) -> f64 { t + self.clock_err + self.drift * t }
}

fn run(seed: u64, latency: f64, jitter: f64, loss: f64) {
    let mut r = Rng(seed);
    let tr = [track(1, 128.0), track(2, 125.5), track(3, 131.0), track(4, 122.0)];
    // The guest's clock is 12 ms wrong and runs 40 ppm fast.
    let mut dj = [Dj::new(1, 0.0, 0.0, 128), Dj::new(2, 0.012, 40e-6, 144)];
    dj[0].core.input(Input::Connected { host: true }, 0.0);
    dj[1].core.input(Input::Connected { host: false }, 0.0);
    for d in 0..DECKS {
        dj[0].core.input(Input::Loaded(d, tr[d].clone()), 0.0);
        dj[1].core.input(Input::Arrived(tr[d].clone()), 0.0);
    }
    for d in 0..DECKS { dj[0].core.input(Input::Act(Action::Mix(mix_id(d, Param::Fader)), 1.0), 0.0); }
    let mut wire: Vec<(f64, usize, Msg)> = vec![];
    let step = 0.001;
    let mut next = [0.0f64; 2];
    let mut n_actions = 0;
    let total = 30.0;
    for k in 0..(total / step) as usize {
        let t = k as f64 * step;
        for i in 0..2 {
            let now = dj[i].clock(t);
            // Both hammer the controls at once until t = 27 s.
            if t > 0.5 && t < 27.0 && r.f() < 0.02 {
                n_actions += 1;
                let d = (r.f() * DECKS as f64) as usize;
                let (a, v) = match (r.f() * 12.0) as usize {
                    0 => (Action::Play(d), 1.0),
                    1 => (Action::HotCue(d, (r.f() * 8.0) as usize), 1.0),
                    2 => (Action::Sync(d), 1.0),
                    3 => (Action::BeatLoop(d, 4.0), 1.0),
                    4 => (Action::BeatJump(d, 8.0), 1.0),
                    5 => (Action::Tempo(d), r.f() * 2.0 - 1.0),
                    6 | 7 => (Action::JogBend(d), r.f() * 20.0 - 10.0),
                    8 => (Action::JogTouch(d), (r.f() < 0.4) as u8 as f64),
                    9 => (Action::JogScratch(d), r.f() * 60.0 - 30.0),
                    10 => (Action::Mix((r.f() * ASSIGN as f64) as usize), 0.3 + r.f() * 0.7),
                    _ => (Action::LoopExit(d), 1.0),
                };
                dj[i].core.input(Input::Act(a, v), now);
            }
            // Finish with both decks running.
            if (27.0..27.0 + step).contains(&t) {
                for d in 0..DECKS { dj[i].core.input(Input::Act(Action::JogTouch(d), 0.0), now); }
            }
            if i == 0 && (27.5..27.5 + step).contains(&t) {
                for d in 0..DECKS {
                    dj[0].core.input(Input::Act(Action::LoopExit(d), 1.0), now);
                    if !dj[0].core.decks[d].playing { dj[0].core.input(Input::Act(Action::Play(d), 1.0), now); }
                    dj[0].core.input(Input::Seek(d, 30.0), now);
                }
            }
            dj[i].core.tick(now);
            let outs: Vec<Out> = dj[i].core.drain().collect();
            for o in outs {
                match o {
                    Out::Engine(m) => { dj[i].eng.apply(m); }
                    Out::Net(m) => {
                        // Sent twice, as in the app: fast copy (may be lost) and reliable copy.
                        if r.f() >= loss { wire.push((t + latency + r.f() * jitter, 1 - i, m.clone())); }
                        let resend = if r.f() < loss { latency * 2.0 + 0.02 } else { 0.0 };
                        wire.push((t + latency + r.f() * jitter + resend, 1 - i, m));
                    }
                    _ => {}
                }
            }
        }
        // Deliver in whatever order things arrive.
        let mut j = 0;
        while j < wire.len() {
            if wire[j].0 <= t { let (_, to, m) = wire.swap_remove(j); let now = dj[to].clock(t); dj[to].core.input(Input::Remote(m), now); } else { j += 1; }
        }
        // Sound cards with different block sizes.
        for i in 0..2 {
            let b = dj[i].block as f64 / 48000.0;
            while next[i] <= t {
                let s = dj[i].clock(next[i]);
                let dt = b * (1.0 + dj[i].drift) / dj[i].block as f64;
                let outs: Vec<Out> = dj[i].core.drain().collect();
                for o in outs { if let Out::Engine(m) = o { dj[i].eng.apply(m); } }
                let mut buf = vec![0f32; dj[i].block * 2];
                dj[i].eng.render(&mut buf, 2, s, dt);
                if next[i] > 28.5 { dj[i].audio.extend(buf.chunks(2).map(|c| c[0])); }
                next[i] += b;
            }
        }
    }
    for d in 0..DECKS { assert_eq!(dj[0].core.decks[d], dj[1].core.decks[d], "deck {d} differs, seed {seed}"); }
    for i in 0..MIX_COUNT { assert_eq!(dj[0].core.mix[i], dj[1].core.mix[i]); }
    // What each DJ hears: distance between the two decks at the same point of the
    // session. (Each computer reaches that point a clock error apart, which nobody
    // can hear, because both decks shift together.)
    let gap = |x: &Dj, d| x.eng.position(0, 29.5) - x.eng.position(d, 29.5);
    let err = (1..DECKS).map(|d| (gap(&dj[0], d) - gap(&dj[1], d)).abs() * 1e6).fold(0.0, f64::max);
    // And the finished mix itself, lined up by correlation.
    let (a, b) = (&dj[0].audio, &dj[1].audio);
    let win = 12000;
    let mut best = (0.0f32, 0);
    let e = |x: &[f32]| x.iter().map(|v| v * v).sum::<f32>().sqrt();
    for lag in 0..2400 {
        let (x, y) = (&a[2400..2400 + win], &b[lag + 1200..lag + 1200 + win]);
        let c = x.iter().zip(y).map(|(p, q)| p * q).sum::<f32>() / (e(x) * e(y)).max(1e-9);
        if c > best.0 { best = (c, lag); }
    }
    println!("seed {seed}: {:.0} ms ±{:.0}, {:.0}% loss, {n_actions} actions -> beat offset between computers {err:.2} µs, mix similarity {:.4}", latency * 1e3, jitter * 1e3, loss * 100.0, best.0);
    assert!(err < 100.0, "{err} µs");
    assert!(best.0 > 0.97, "mix differs: {}", best.0);
}

#[test] fn good_line() { for s in 1..4 { run(s * 101, 0.012, 0.004, 0.0); } }
#[test] fn bad_line() { for s in 1..4 { run(s * 577, 0.045, 0.030, 0.05); } }
#[test] fn terrible_line() { for s in 1..4 { run(s * 7001, 0.150, 0.120, 0.20); } }
