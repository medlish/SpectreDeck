//! Decks that a DJ syncs must stay on the beat for both, however they are started
//! and also with uneven beat grids.
use spectredeck::{control::*, model::*};
struct Two([Core; 2], f64);
impl Two {
    fn run(&mut self, secs: f64) { let n = (secs / 0.002) as usize; for _ in 0..n { self.1 += 0.002; for i in 0..2 { self.0[i].tick(self.1); self.pass(i); } } }
    fn pass(&mut self, i: usize) { let m: Vec<Msg> = self.0[i].drain().filter_map(|o| if let Out::Net(m) = o { Some(m) } else { None }).collect(); for m in m { self.0[1 - i].input(Input::Remote(m), self.1); } }
    fn act(&mut self, dj: usize, a: Action, v: f64) { self.0[dj].input(Input::Act(a, v), self.1); self.pass(dj); }
}
fn tr(id: u64, g: Grid) -> TrackRef { std::sync::Arc::new(Track { id, meta: TrackMeta { bpm: 128.0, grid: g, ..Default::default() }, rate: 100.0, audio: vec![0.0; 100000].into(), wave: Default::default(), wave_off: 0.0, onsets: Default::default(), first_sound: 0.0, fine: Default::default() }) }
fn ms(k: f64, off: f64, wob: f64) -> Grid { let mut t = off; Grid::new((0..1000).map(|i| { t += k * (1.0 + wob * (i as f64 * 0.05).sin()); (t * 1000.0).round() / 1000.0 }).collect(), 1) }
fn err(c: &Core, now: f64) -> f64 { let b = |d: usize| c.tracks[d].as_ref().unwrap().meta.grid.beat_at(c.decks[d].pos_at(now)); let mut e = (b(1) - b(0)).rem_euclid(1.0); if e > 0.5 { e -= 1.0; } e * 469.0 }
#[test]
fn synced_decks_stay_together() {
    for (name, wob) in [("steady", 0.0), ("live drummer", 0.01)] {
        for (what, acts) in [("play", vec![(Action::Play(1), 1.0)]), ("hot cue from pause, gate off", vec![(Action::HotCue(1, 0), 1.0), (Action::HotCue(1, 0), 0.0)]), ("cue hold + play", vec![(Action::Cue(1), 1.0), (Action::Play(1), 1.0), (Action::Cue(1), 0.0)]), ("play then sync", vec![])] {
            let mut t = Two([Core::new(1), Core::new(2)], 1.0);
            for c in &mut t.0 { c.gate = false; }
            t.0[0].input(Input::Connected { host: true }, 1.0); t.0[1].input(Input::Connected { host: false }, 1.0); t.pass(0); t.pass(1);
            for (dj, d, x) in [(0, 0, tr(1, ms(60.0 / 128.0, 0.1, wob))), (1, 1, tr(2, ms(60.0 / 124.0, 0.23, wob)))] { let now = t.1; t.0[dj].input(Input::Loaded(d, x.clone()), now); t.pass(dj); t.0[1 - dj].input(Input::Arrived(x), now); t.pass(1 - dj); }
            t.act(1, Action::HotCue(1, 0), 1.0); t.act(1, Action::HotCue(1, 0), 0.0);
            t.act(0, Action::Play(0), 1.0); t.run(3.17);
            if what == "play then sync" { t.act(1, Action::Play(1), 1.0); t.run(1.3); t.act(1, Action::Sync(1), 1.0); } else { t.act(1, Action::Sync(1), 1.0); t.run(0.4); for (a, v) in acts { t.act(1, a, v); t.run(0.15); } }
            t.run(0.2); let a = (err(&t.0[0], t.1), err(&t.0[1], t.1)); t.run(60.0); let b = (err(&t.0[0], t.1), err(&t.0[1], t.1));
            // Partner (leader's owner) moves the tempo, for 30 s
            for i in 0..50 { t.act(0, Action::Tempo(0), i as f64 * 0.01); t.run(0.02); } t.run(30.0); let c = (err(&t.0[0], t.1), err(&t.0[1], t.1));
            for x in [a, b, c] { assert!(x.0.abs() < 3.0 && (x.0 - x.1).abs() < 0.5, "{name}, {what}: {a:?} {b:?} {c:?}"); }
            println!("{name:13} {what:30} start {:6.1}/{:6.1} ms, after a minute {:6.1}/{:6.1}, after a tempo move {:6.1}/{:6.1}", a.0, a.1, b.0, b.1, c.0, c.1);
        }
    }
}

#[test]
fn a_nudge_made_by_hand_stays() {
    let mut t = Two([Core::new(1), Core::new(2)], 1.0);
    t.0[0].input(Input::Connected { host: true }, 1.0); t.0[1].input(Input::Connected { host: false }, 1.0); t.pass(0); t.pass(1);
    for (d, x) in [(0, tr(1, ms(60.0 / 128.0, 0.1, 0.01))), (1, tr(2, ms(60.0 / 124.0, 0.23, 0.01)))] { let now = t.1; t.0[1].input(Input::Loaded(d, x.clone()), now); t.pass(1); t.0[0].input(Input::Arrived(x), now); }
    t.act(1, Action::Play(0), 1.0); t.run(2.0); t.act(1, Action::Sync(1), 1.0); t.act(1, Action::Play(1), 1.0); t.run(5.0);
    for _ in 0..40 { t.act(1, Action::JogBend(1), 3.0); t.run(0.01); }
    t.run(1.0);
    let a = err(&t.0[0], t.1);
    // Small, but meant.
    assert!(a.abs() > 3.0 && a.abs() < 12.0, "{a} ms");
    t.run(40.0);
    let b = err(&t.0[0], t.1);
    assert!((a - b).abs() < 1.0, "{a} ms, later {b} ms");
    // Corrections are not shown as something the other DJ did.
    assert!(!t.0[0].seen.last.iter().any(|l| t.1 - l.t < 30.0), "{:?}", t.0[0].seen.last);
    // The one who made it leaves: the other computer keeps the decks together.
    let now = t.1; t.0[0].input(Input::Disconnected, now); t.run(60.0);
    assert!((err(&t.0[0], t.1) - b).abs() < 1.5);
}
fn four_decks(seed: u32, wob: f64, steps: usize) -> Result<(), String> {
    let mut x = seed.wrapping_mul(2_654_435_761) | 1;
    let mut rnd = move |n: u32| { x ^= x << 13; x ^= x >> 17; x ^= x << 5; x % n };
    let mut t = Two([Core::new(1), Core::new(2)], 1.0);
    t.0[0].input(Input::Connected { host: true }, 1.0); t.0[1].input(Input::Connected { host: false }, 1.0); t.pass(0); t.pass(1);
    for (d, bpm) in [128.0, 124.0, 131.0, 126.5].into_iter().enumerate() {
        let x = tr(d as u64 + 1, ms(60.0 / bpm, 0.1 + d as f64 * 0.11, wob));
        let (dj, now) = (d % 2, t.1);
        t.0[dj].input(Input::Loaded(d, x.clone()), now); t.pass(dj); t.0[1 - dj].input(Input::Arrived(x), now); t.pass(1 - dj);
        for (i, p) in [(0, 7.03), (1, 61.4)] { t.0[dj].input(Input::Seek(d, p), now); t.pass(dj); t.act(dj, Action::HotCue(d, i), 1.0); t.act(dj, Action::HotCue(d, i), 0.0); }
        t.act(dj, Action::Mix(mix_id(d, Param::Fader)), 0.8);
        t.act(dj, Action::Sync(d), 1.0);
    }
    t.0[0].gate = false; t.0[1].gate = false;
    let mut log = vec![];
    for step in 0..steps {
        let (dj, d) = (rnd(2) as usize, rnd(4) as usize);
        let a = match rnd(16) { 0..=3 => Action::Play(d), 4 | 5 => Action::HotCue(d, rnd(2) as usize), 6 => Action::Leader(d), 7 => Action::Sync(d), 8 => Action::BeatJump(d, [-4.0, 4.0, 1.0, -1.0, 16.0][rnd(5) as usize]), 9 => Action::BeatLoop(d, [1.0, 2.0, 4.0, 8.0][rnd(4) as usize]), 10 => Action::LoopExit(d), 11 | 12 => Action::Mix(mix_id(d, Param::Fader)), 13 | 14 => Action::Tempo(d), _ => Action::Cue(d) };
        let v = match a { Action::Mix(_) => if rnd(2) == 0 { 0.0 } else { 0.9 }, Action::Tempo(_) => (rnd(100) as f64 / 50.0 - 1.0) * 0.06 / t.0[dj].decks[d].range, _ => 1.0 };
        t.act(dj, a, v); t.act(dj, a, if matches!(a, Action::Mix(_) | Action::Tempo(_)) { v } else { 0.0 });
        t.run(0.25 + rnd(30) as f64 * 0.05);
        let c = &t.0[0];
        log.push(format!("{step}: DJ {dj} {a:?} {v:.2}; master {}, {}", c.leader(), (0..4).map(|d| format!("{}{}{}", if c.decks[d].playing { "P" } else { "-" }, if c.decks[d].synced { "S" } else { "-" }, if c.decks[d].looping.is_some() { "L" } else { "" })).collect::<Vec<_>>().join(" ")));
        for d in 0..4 { if (t.0[0].decks[d], t.0[0].leader()) != (t.0[1].decks[d], t.0[1].leader()) { return Err(format!("the DJs differ on deck {d}\n{}", log[log.len().saturating_sub(6)..].join("\n"))); } }
        let m = c.leader();
        if !c.decks[m].playing { if let Some(p) = (0..4).find(|d| c.decks[*d].playing && c.mix[mix_id(*d, Param::Fader)].v > 0.1) { return Err(format!("deck {p} is heard but {m}, which rests, is the master\n{}", log[log.len().saturating_sub(6)..].join("\n"))); } continue; }
        for d in 0..4 {
            if d == m || !c.decks[d].playing || !c.decks[d].synced { continue; }
            let b = |d: usize| c.tracks[d].as_ref().unwrap().meta.grid.beat_at(c.decks[d].pos_at(t.1));
            let mut e = (b(d) - b(m)).rem_euclid(1.0); if e > 0.5 { e -= 1.0; }
            if e.abs() * 469.0 > if wob > 0.0 { 16.0 } else { 5.0 } { return Err(format!("deck {d} is {:.0} ms off the master {m}\n{}", e * 469.0, log[log.len().saturating_sub(6)..].join("\n"))); }
        }
    }
    Ok(())
}
#[test]
fn four_decks_and_two_djs_at_random() {
    let mut bad = std::collections::BTreeMap::<String, (usize, String)>::new();
    let mut n = 0;
    for (wob, runs) in [(0.0, 600), (0.004, 300)] { for seed in 0..runs { n += 1; if let Err(e) = four_decks(seed, wob, 60) {
        let last = e.lines().last().unwrap().split_whitespace().nth(3).unwrap().split('(').next().unwrap().to_string();
        let k = format!("{} after {last}", if e.contains("off the") { "off beat" } else { e.lines().next().unwrap().split(" deck").next().unwrap() });
        let x = bad.entry(k).or_insert((0, e)); x.0 += 1;
    } } }
    for (k, (c, e)) in &bad { println!("== {c} of {n}: {k}\n{e}"); }
    assert!(bad.is_empty());
}
