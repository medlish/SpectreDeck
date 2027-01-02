//! Two DJs with their own physical mixers sharing one virtual one.
use spectredeck::{control::*, model::*};

struct Two([Core; 2], f64);
impl Two {
    fn new() -> Self {
        let mut t = Two([Core::new(1), Core::new(2)], 1.0);
        t.0[0].input(Input::Connected { host: true }, 1.0);
        t.0[1].input(Input::Connected { host: false }, 1.0);
        t.settle(); t
    }
    fn settle(&mut self) {
        for _ in 0..4 { for i in 0..2 {
            self.1 += 0.02;
            self.0[i].tick(self.1);
            let m: Vec<Msg> = self.0[i].drain().filter_map(|o| if let Out::Net(m) = o { Some(m) } else { None }).collect();
            for m in m { self.0[1 - i].input(Input::Remote(m), self.1); }
        } }
    }
    fn hw(&mut self, dj: usize, a: Action, v: f64) { self.1 += 0.01; self.0[dj].input(Input::Hw(a, v), self.1); self.settle(); }
    fn act(&mut self, dj: usize, a: Action, v: f64) { self.1 += 0.01; self.0[dj].input(Input::Act(a, v), self.1); self.settle(); }
    fn mix(&self, i: usize) -> f32 { assert_eq!(self.0[0].mix[i], self.0[1].mix[i]); self.0[0].mix[i].v }
}
const X: Action = Action::Mix(XFADER);

#[test]
fn knob_waits_then_catches() {
    let mut t = Two::new();
    t.hw(0, X, 0.5); t.hw(0, X, 0.9);
    // Ben has never touched his crossfader, which physically stands at 0.1.
    t.hw(1, X, 0.10);
    assert_eq!(t.mix(XFADER), 0.9, "first touch must not make it jump");
    assert!((t.0[1].ghost(X).unwrap() - 0.10).abs() < 1e-9);
    t.hw(1, X, 0.5); assert_eq!(t.mix(XFADER), 0.9);
    // A fast flick that skips over 0.9 still catches.
    t.hw(1, X, 0.97); assert!((t.mix(XFADER) - 0.97).abs() < 1e-6);
    assert!(t.0[1].ghost(X).is_none());
    // Now Ada's knob has let go, and she has to come and get it.
    assert!(t.0[0].ghost(X).is_some());
    t.hw(0, X, 0.6); assert!((t.mix(XFADER) - 0.97).abs() < 1e-6);
}
#[test]
fn both_grab_the_same_fader() {
    let mut t = Two::new();
    t.hw(0, X, 0.5); t.hw(1, X, 0.5);
    let mut last = t.mix(XFADER);
    // Pulling in opposite directions: whoever has it keeps it, without jumps back and forth.
    for i in 1..40 {
        let k = i as f64 * 0.012;
        for (dj, v) in [(0, 0.5 + k), (1, 0.5 - k)] {
            t.hw(dj, X, v);
            let n = t.mix(XFADER);
            assert!((n - last).abs() < 0.045, "jumped {last} -> {n}");
            last = n;
        }
    }
}
fn tr(id: u64, bpm: f64) -> TrackRef { std::sync::Arc::new(Track { id, meta: TrackMeta { bpm, grid: Grid::constant(bpm, 0.0, 300.0), ..Default::default() }, rate: 100.0, audio: vec![0.0; 60000].into(), wave: Default::default(), wave_off: 0.0, onsets: Default::default(), first_sound: 0.0, fine: Default::default() }) }

#[test]
fn taking_over_a_deck() {
    let mut t = Two::new();
    for (d, x) in [(0, tr(1, 128.0)), (1, tr(2, 118.0))] {
        let now = t.1;
        t.0[0].input(Input::Loaded(d, x.clone()), now); t.0[1].input(Input::Arrived(x), now);
        t.settle();
    }
    t.act(0, Action::Play(0), 1.0); t.act(0, Action::Sync(1), 1.0); t.act(0, Action::Play(1), 1.0);
    let s = t.0[1].decks[1];
    assert!((s.tempo - 128.0 / 118.0).abs() < 1e-9);
    assert!((s.tempo - 1.0) <= s.range, "the fader must be able to reach the synced tempo");
    // While it follows the master, no fader changes it, and sync stays on.
    t.hw(0, Action::Tempo(1), 0.3); t.act(1, Action::Tempo(1), -0.5);
    assert_eq!((t.0[0].decks[1].tempo, t.0[0].decks[1].synced), (s.tempo, true));
    t.act(1, Action::Sync(1), 1.0);
    assert_eq!((t.0[0].decks[1].tempo, t.0[0].decks[1].synced), (s.tempo, false), "sync off keeps the tempo");
    // Ben takes over deck 2. Buttons work at once...
    let before = t.0[1].decks[1].pos_at(t.1);
    t.act(1, Action::BeatJump(1, 4.0), 1.0);
    assert!(t.0[0].decks[1].pos_at(t.1) - before > 1.9);
    // ...and his tempo fader changes nothing until it reaches the current tempo.
    t.hw(1, Action::Tempo(1), -0.8);
    assert_eq!(t.0[0].decks[1].tempo, s.tempo);
    // Ada pressing buttons on that deck must not make Ben's fader let go again.
    t.hw(1, Action::Tempo(1), 0.95);
    let mine = t.0[1].decks[1].tempo;
    assert!(mine > s.tempo);
    t.act(0, Action::BeatJump(1, -4.0), 1.0);
    t.hw(1, Action::Tempo(1), 0.90);
    assert!(t.0[0].decks[1].tempo < mine);
}
#[test]
fn held_cue_does_not_stop_a_deck_the_other_dj_started() {
    let mut t = Two::new();
    let x = tr(3, 124.0); let now = t.1;
    t.0[0].input(Input::Loaded(0, x.clone()), now); t.0[1].input(Input::Arrived(x), now); t.settle();
    t.act(0, Action::Cue(0), 1.0);
    t.act(1, Action::Play(0), 1.0); t.act(1, Action::Play(0), 1.0);
    t.act(0, Action::Cue(0), 0.0);
    assert!(t.0[0].decks[0].playing && t.0[1].decks[0].playing);
}
#[test]
fn four_decks_follow_one_leader() {
    let mut t = Two::new();
    for (d, bpm) in [128.0, 126.0, 120.0, 131.0].into_iter().enumerate() {
        let (x, now) = (tr(10 + d as u64, bpm), t.1);
        t.0[0].input(Input::Loaded(d, x.clone()), now); t.0[1].input(Input::Arrived(x), now); t.settle();
    }
    t.act(1, Action::Play(2), 1.0);
    assert_eq!(t.0[0].leader(), 2, "the first running deck leads, on both computers");
    for d in [0, 1, 3] { let dj = d % 2; t.act(dj, Action::Sync(d), 1.0); t.act(dj, Action::Play(d), 1.0); }
    let together = |t: &Two| for c in &t.0 {
        let now = t.1 + 1.0;
        let beat = |d: usize| c.tracks[d].as_ref().unwrap().meta.grid.beat_at(c.decks[d].pos_at(now)).rem_euclid(1.0);
        for d in [0, 1, 3] {
            let x = (beat(d) - beat(2)).abs();
            assert!(x.min(1.0 - x) < 1e-6, "deck {d} is {x} beats off");
            assert!((c.bpm(d, now).unwrap() - c.bpm(2, now).unwrap()).abs() < 1e-6);
        }
    };
    together(&t);
    // Either DJ moves the leader's tempo; all four stay together.
    t.act(0, Action::Tempo(2), 0.7); together(&t);
    t.act(1, Action::Tempo(2), -0.4); together(&t);
    // The leader stops: a running deck takes over.
    t.act(0, Action::Play(2), 1.0);
    assert!(t.0[1].decks[t.0[1].leader()].playing && t.0[0].leader() == t.0[1].leader());
}
#[test]
fn deck_select_makes_the_shared_fader_catch() {
    let mut t = Two::new();
    for d in [0, 2] { let (x, now) = (tr(20 + d as u64, 124.0), t.1); t.0[0].input(Input::Loaded(d, x.clone()), now); t.0[1].input(Input::Arrived(x), now); t.settle(); }
    t.hw(0, Action::Tempo(0), 0.0); t.hw(0, Action::Tempo(0), 0.8);
    t.act(0, Action::Layer(2), 1.0);
    t.hw(0, Action::Tempo(2), 0.75);
    assert_eq!(t.0[0].decks[2].tempo, 1.0, "deck 3 must not jump to deck 1's fader");
    t.hw(0, Action::Tempo(2), -0.1);
    assert!((t.0[1].decks[2].tempo - (1.0 - 0.1 * 0.06)).abs() < 1e-9);
}

fn four() -> Two {
    let mut t = Two::new();
    for (d, bpm) in [128.0, 126.0, 120.0, 131.0].into_iter().enumerate() {
        let (x, now) = (tr(30 + d as u64, bpm), t.1);
        t.0[0].input(Input::Loaded(d, x.clone()), now); t.0[1].input(Input::Arrived(x), now); t.settle();
    }
    t
}
const fn vol(d: usize) -> Action { Action::Mix(mix_id(d, Param::Fader)) }

#[test]
fn master_moves_on_when_its_fader_is_closed() {
    let mut t = four();
    for d in 0..3 { t.act(0, Action::Sync(d), 1.0); }
    t.act(0, Action::Play(0), 1.0); t.act(0, vol(0), 1.0);
    t.act(1, Action::Play(1), 1.0);
    // Deck 2 plays but is not heard yet: closing nothing, the master stays.
    assert_eq!(t.0[0].leader(), 0);
    t.act(1, vol(1), 0.8);
    assert_eq!(t.0[0].leader(), 0);
    let bpm = t.0[0].bpm(1, t.1).unwrap();
    t.act(0, vol(0), 0.3); assert_eq!(t.0[1].leader(), 0);
    t.act(0, vol(0), 0.0);
    assert_eq!((t.0[0].leader(), t.0[1].leader()), (1, 1));
    // Nobody's sync button changed, and nothing the crowd hears jumped.
    for d in 0..3 { assert!(t.0[1].decks[d].synced); }
    assert!((t.0[0].bpm(1, t.1).unwrap() - bpm).abs() < 1e-9);
    // The new master sets the tempo; the old one now follows.
    t.act(1, Action::Tempo(1), 0.5);
    assert!((t.0[0].bpm(0, t.1).unwrap() - t.0[0].bpm(1, t.1).unwrap()).abs() < 1e-6);
}
#[test]
fn sync_stays_on() {
    let mut t = four();
    t.act(0, Action::Play(0), 1.0); t.act(0, Action::Sync(1), 1.0);
    t.act(0, Action::Sync(0), 1.0); t.act(0, Action::Leader(1), 1.0); t.act(0, Action::Leader(0), 1.0);
    let (x, now) = (tr(50, 124.0), t.1);
    t.0[0].input(Input::Loaded(1, x.clone()), now); t.0[1].input(Input::Arrived(x), now); t.settle();
    t.act(0, Action::JogBend(1), 20.0);
    assert!(t.0[1].decks[0].synced && t.0[1].decks[1].synced);
    assert!((t.0[0].bpm(1, t.1).unwrap() - 128.0).abs() < 1e-6, "a newly loaded track takes the master's tempo");
    t.act(0, Action::Sync(1), 1.0);
    assert!(!t.0[1].decks[1].synced);
}
#[test]
fn ring_nudges_gently() {
    let mut t = four();
    t.act(0, Action::Play(0), 1.0);
    let s = t.0[0].decks[0]; let mut now = t.1;
    let mut top: f64 = 0.0;
    // A quarter turn in a quarter of a second.
    for i in 0..500 {
        now += 0.002;
        if i < 125 && i % 5 == 0 { t.0[0].input(Input::Act(Action::JogBend(0), 7.2), now); }
        t.0[0].tick(now);
        top = top.max((t.0[0].decks[0].rate - 1.0).abs());
    }
    let moved = (t.0[0].decks[0].pos_at(now) - s.pos_at(now)) * 1e3;
    println!("quarter turn: {moved:.1} ms, at most {:.1}% faster", top * 100.0);
    assert!((3.5..7.0).contains(&moved) && top < 0.04);
}
#[test]
fn quantize_and_master_tempo_belong_to_a_deck() {
    let mut t = four();
    t.act(0, Action::Quantize(1), 1.0);
    t.act(1, Action::KeyLock(0), 1.0);
    for c in &t.0 {
        assert_eq!(c.decks.map(|d| d.quantize), [true, false, true, true]);
        assert_eq!(c.decks.map(|d| d.keylock), [true, false, false, false]);
    }
    // Off the beat: deck 1 snaps its hot cue to the grid, deck 2 does not.
    for d in 0..2 { t.act(0, Action::ClearHotCue(d, 5), 1.0); t.0[0].input(Input::Seek(d, 10.1), t.1); t.settle(); t.act(0, Action::HotCue(d, 5), 1.0); }
    let at = |d: usize| t.0[0].hot_of(d)[5].unwrap().start;
    let beat = |d: usize| { let g = &t.0[0].tracks[d].as_ref().unwrap().meta.grid; let b = g.beat_at(at(d)); (b - b.round()).abs() };
    assert!(beat(0) < 1e-6 && (at(1) - 10.1).abs() < 1e-6 && beat(1) > 0.01, "{} {}", at(0), at(1));
    // Both stay when the next track is loaded; a key shift does not.
    t.act(0, Action::KeyShift(0, 3), 1.0);
    assert_eq!(t.0[1].decks[0].key, 3);
    t.0[0].input(Input::Loaded(0, tr(77, 128.0)), t.1); t.settle();
    let s = t.0[1].decks[0];
    assert!(s.keylock && s.quantize && s.key == 0);
}
#[test]
fn gate_and_key_sync() {
    let mut t = four();
    for d in 0..2 { t.act(0, Action::HotCue(d, 12), 1.0); }
    assert!(t.0[1].hot_of(0)[12].is_some(), "hot cue M reaches the other DJ");
    t.act(0, Action::HotCue(0, 12), 1.0); assert!(t.0[1].decks[0].playing);
    t.act(0, Action::HotCue(0, 12), 0.0); assert!(!t.0[1].decks[0].playing, "gate: stops when let go");
    t.0[0].gate = false;
    t.act(0, Action::HotCue(0, 12), 1.0); t.act(0, Action::HotCue(0, 12), 0.0);
    assert!(t.0[1].decks[0].playing, "without gate it plays on");
    // Master in A minor (8A), the other in B flat minor (3A): one semitone down fits.
    let with = |id, key: &str| { let t = tr(id, 128.0); let mut m = t.meta.clone(); m.key = key.into(); std::sync::Arc::new(Track { id, meta: m, rate: t.rate, audio: t.audio.clone(), wave: Default::default(), wave_off: 0.0, onsets: Default::default(), first_sound: 0.0, fine: Default::default() }) };
    for (d, id, k) in [(0, 91, "8A"), (1, 92, "3A")] { t.0[0].input(Input::Loaded(d, with(id, k)), t.1); t.settle(); }
    t.act(0, Action::Leader(0), 1.0);
    t.act(0, Action::KeySync(1), 1.0);
    let s = t.0[1].decks[1];
    assert!(s.key == -1 && s.keylock, "{}", s.key);
    t.act(0, Action::KeySync(1), 1.0); assert_eq!(t.0[1].decks[1].key, 0);
}
#[test]
fn effects_are_shared() {
    let mut t = four();
    t.act(0, Action::FxType(5), 1.0); t.act(1, Action::FxCh(1), 1.0); t.act(0, Action::FxBeat(-1), 1.0); t.act(1, Action::FxOn, 1.0);
    t.act(0, Action::ColorFx(2), 1.0);
    assert_eq!((pick(t.mix(FX_TYPE), 16.0), pick(t.mix(FX_CH), 8.0), pick(t.mix(FX_BEAT + 5), 32.0), pick(t.mix(CFX), 8.0)), (5, 1, 3, 2));
    assert!(t.mix(FX_ON) > 0.5);
    t.act(1, Action::ColorFx(2), 1.0); assert_eq!(pick(t.mix(CFX), 8.0), spectredeck::fx::NONE);
    // The unit reports its own switch, then the press: one change, not two.
    t.0[0].input(Input::Act(Action::FxState, 0.0), t.1); t.0[0].input(Input::Act(Action::FxOn, 1.0), t.1); t.settle();
    assert!(t.mix(FX_ON) < 0.5);
}
#[test]
fn jumping_back_before_the_start_keeps_the_phrase() {
    let mut t = four();
    t.0[0].input(Input::Seek(0, 2.0), t.1); t.settle();
    let g = t.0[0].tracks[0].as_ref().unwrap().meta.grid.clone();
    let before = g.beat_at(t.0[0].decks[0].pos);
    t.act(0, Action::BeatJump(0, -16.0), 1.0);
    let p = t.0[1].decks[0].pos;
    assert!(p < 0.0 && (g.beat_at(p) - (before - 16.0)).abs() < 1e-6, "{p}");
    t.act(0, Action::BeatJump(0, 16.0), 1.0);
    assert!((t.0[0].decks[0].pos - 2.0).abs() < 1e-6 || (g.beat_at(t.0[0].decks[0].pos) - before).abs() < 1e-6);
}
#[test]
fn three_syncs_in_a_row() {
    let mut t = four();
    let was = t.0[0].decks[1].synced;
    let mut eggs = 0;
    for _ in 0..3 { t.1 += 0.2; t.0[0].input(Input::Act(Action::Sync(1), 1.0), t.1); eggs += t.0[0].drain().filter(|o| matches!(o, Out::Egg(1, _))).count(); }
    assert!(eggs == 1 && t.0[0].decks[1].synced != was, "a wink, and Sync itself works as always");
}
#[test]
fn a_held_platter_stays_put() {
    let mut t = four();
    t.0[0].gate = false;
    for (i, p) in [(0, 40.0), (1, 80.0)] { t.0[0].input(Input::Seek(0, p), t.1); t.settle(); t.act(0, Action::HotCue(0, i), 1.0); }
    let cue = t.0[0].hot_of(0)[0].unwrap().start;
    t.0[0].input(Input::Seek(0, 100.0), t.1); t.settle();
    // Hand on the platter, hot cue, CUE button: a gate cue by hand.
    let still = |t: &mut Two, what: &str| for _ in 0..50 {
        t.settle();
        let s = t.0[1].decks[0];
        assert!((s.pos_at(t.1) - cue).abs() < 1e-6 && s.rate == 0.0, "{what}: {} instead of {cue}", s.pos_at(t.1));
    };
    t.act(0, Action::JogTouch(0), 1.0);
    t.act(0, Action::HotCue(0, 0), 1.0); t.act(0, Action::HotCue(0, 0), 0.0);
    still(&mut t, "hot cue");
    t.act(0, Action::Cue(0), 1.0); t.act(0, Action::Cue(0), 0.0);
    still(&mut t, "CUE");
    t.act(0, Action::JogTouch(0), 0.0);
    still(&mut t, "let go");
    assert!(!t.0[0].decks[0].playing);
    // Let go right after the hot cue instead: it plays from there.
    t.act(0, Action::JogTouch(0), 1.0); t.act(0, Action::HotCue(0, 0), 1.0); t.act(0, Action::Sync(0), 1.0); t.act(0, Action::Sync(0), 1.0);
    still(&mut t, "with other buttons");
    t.act(0, Action::JogTouch(0), 0.0);
    let s = t.0[0].decks[0];
    assert!(s.playing && s.rate == s.tempo && (s.pos - cue).abs() < 1e-6);
    // Scratching still follows the hand, also after a jump under it.
    t.act(0, Action::JogTouch(0), 1.0); t.act(0, Action::HotCue(0, 1), 1.0);
    let from = t.0[0].decks[0].pos;
    t.0[0].input(Input::Act(Action::JogScratch(0), 72.0), t.1);
    for _ in 0..60 { t.1 += 0.002; t.0[0].tick(t.1); }
    assert!((t.0[0].decks[0].pos_at(t.1) - from - 0.18).abs() < 1e-3);
}
#[test]
fn loop_and_memory_buttons() {
    let mut t = four();
    t.0[0].input(Input::Seek(0, 20.0), t.1); t.settle();
    t.act(0, Action::Play(0), 1.0);
    t.act(0, Action::BeatLoop(0, 4.0), 1.0);
    let len = |t: &Two| { let c = &t.0[1]; let (a, b) = c.decks[0].looping.unwrap(); (b - a) * 128.0 / 60.0 };
    assert!((len(&t) - 4.0).abs() < 1e-6);
    // LOOP IN and LOOP OUT of the FLX10 halve and double while a loop runs.
    t.act(0, Action::LoopInHalf(0), 1.0); assert!((len(&t) - 2.0).abs() < 1e-6);
    t.act(0, Action::LoopOutDouble(0), 1.0); t.act(0, Action::LoopOutDouble(0), 1.0); assert!((len(&t) - 8.0).abs() < 1e-6);
    let was = t.0[0].decks[0].looping;
    t.act(0, Action::MemSet(0), 1.0);
    t.act(0, Action::LoopExit(0), 1.0); assert!(t.0[1].decks[0].looping.is_none());
    t.act(0, Action::Reloop(0), 1.0); assert_eq!(t.0[1].decks[0].looping, was);
    t.act(0, Action::LoopExit(0), 1.0); t.act(0, Action::Play(0), 1.0);
    // Two plain memory cues around the loop, set by both DJs.
    for (dj, p) in [(0, 10.0), (1, 60.0)] { t.0[dj].input(Input::Seek(0, p), t.1); t.settle(); t.act(dj, Action::MemSet(0), 1.0); }
    for c in &t.0 { assert_eq!(c.mem_of(0).iter().map(|m| m.end.is_some()).collect::<Vec<_>>(), [false, true, false]); }
    t.act(0, Action::Play(0), 1.0);
    // While it plays, a stray press must not stop the deck (unless you want that).
    t.act(0, Action::MemCall(0, -1), 1.0); assert!(t.0[1].decks[0].playing);
    t.0[0].mem_lock = false;
    // First back to the cue just passed, then to the loop.
    t.act(0, Action::MemCall(0, -1), 1.0); assert!((t.0[1].decks[0].pos - 60.0).abs() < 1e-6);
    t.act(0, Action::MemCall(0, -1), 1.0);
    let s = t.0[1].decks[0];
    assert!(!s.playing && s.looping == was && s.pos == was.unwrap().0 && s.cue == s.pos, "calls up the loop and waits");
    t.act(1, Action::MemCall(0, -1), 1.0);
    let s = t.0[0].decks[0];
    assert!(s.pos == 10.0 && s.looping.is_none());
    t.act(0, Action::MemDelete(0), 1.0);
    assert_eq!(t.0[1].mem_of(0).len(), 2);
}

#[test]
fn the_other_dj_is_visible() {
    use spectredeck::partner::{Look, What};
    let mut t = Two::new();
    let x = tr(1, 128.0);
    let now = t.1;
    t.0[0].input(Input::Loaded(0, x.clone()), now); t.0[1].input(Input::Arrived(x), now); t.settle();
    let last = |t: &Two| t.0[1].seen.last[0].text();
    assert_eq!(last(&t), "Deck 1 new track");
    t.act(0, Action::Play(0), 1.0); assert_eq!(last(&t), "Deck 1 play");
    t.act(0, Action::BeatLoop(0, 4.0), 1.0); assert_eq!(last(&t), "Deck 1 loop 4 beats");
    t.act(0, Action::LoopExit(0), 1.0); assert_eq!(last(&t), "Deck 1 loop off");
    t.act(0, Action::HotCue(0, 1), 1.0); t.1 += 3.0; t.settle();
    t.act(0, Action::HotCue(0, 1), 1.0); assert_eq!(last(&t), "Deck 1 hot cue B");
    t.act(0, Action::JogTouch(0), 1.0); t.settle(); assert_eq!(last(&t), "Deck 1 hand on the platter");
    t.act(0, Action::JogTouch(0), 0.0);
    // Nudges tell their direction, and keep one start while they go on.
    for (ticks, want) in [(8.0, "Deck 1 nudge faster"), (-8.0, "Deck 1 nudge slower")] {
        for _ in 0..4 { t.act(0, Action::JogBend(0), ticks); }
        assert_eq!(last(&t), want);
        let l = *t.0[1].seen.on(0).unwrap();
        assert!(l.t - l.since > 0.1, "{l:?}");
        t.1 += 5.0; t.settle();
    }
    // Turning one knob is one line that keeps changing, and so are two at once.
    for i in 0..10 { t.act(0, Action::Mix(mix_id(0, Param::Low)), 0.5 - i as f64 * 0.05); t.act(0, X, 0.5 + i as f64 * 0.05); }
    let s = &t.0[1].seen;
    assert_eq!((s.last[0].text(), s.last[1].text()), ("Crossfader 90 right".into(), "Deck 1 low −90".into()));
    assert!(t.1 - s.moved[XFADER] < 0.3 && s.last.len() <= 8 && !matches!(s.last[2].what, What::Mix(..)));
    // Your own moves are not news, and neither is what the sync does by itself.
    let n = t.0[1].seen.last.len();
    t.act(1, Action::Mix(mix_id(1, Param::High)), 0.1);
    assert_eq!(t.0[1].seen.last.len(), n);
    assert!(t.0[0].seen.last.iter().any(|l| l.text() == "Deck 2 high −80"));
    // Browsing arrives cleaned up; leaving clears everything.
    let (now, l) = (t.1, Look { title: "A\nB".into(), artist: "x".repeat(900), pfl: [false, true, false, false], color: [1, 2, 3] });
    t.0[0].input(Input::Look(l), now); t.settle();
    let l = t.0[1].seen.look.clone();
    assert!(l.title == "AB" && l.artist.len() == 200 && l.pfl[1] && l.color == [1, 2, 3]);
    let now = t.1; t.0[1].input(Input::Disconnected, now);
    assert!(t.0[1].seen.last.is_empty() && t.0[1].seen.look.title.is_empty());
}

#[test]
fn a_tempo_beyond_the_range_is_caught_at_the_end() {
    let mut t = Two::new();
    let tempo = |t: &Two| t.0[0].decks[0].tempo;
    for _ in 0..4 { if (t.0[0].decks[0].range - 0.10).abs() > 0.001 { t.act(0, Action::TempoRange(0), 1.0); } }
    for v in [0.0, 0.4, 0.8] { t.hw(0, Action::Tempo(0), v); }
    assert!((tempo(&t) - 1.08).abs() < 1e-9);
    // Round to the smaller range: +8 % lies outside of it.
    for _ in 0..3 { t.act(0, Action::TempoRange(0), 1.0); }
    assert!((t.0[0].decks[0].range - 0.06).abs() < 0.001 && (tempo(&t) - 1.08).abs() < 1e-9);
    t.hw(0, Action::Tempo(0), 0.9); assert!((tempo(&t) - 1.08).abs() < 1e-9, "not there yet");
    assert!(t.0[0].miss.map_or(true, |m| m.goal <= 1.0));
    // The end catches, without a jump, and gives way smoothly to the slider.
    t.hw(0, Action::Tempo(0), 1.0); assert!((tempo(&t) - 1.08).abs() < 1e-9);
    let mut last = tempo(&t);
    for i in 1..=40 {
        t.hw(0, Action::Tempo(0), 1.0 - i as f64 * 0.01);
        let now = tempo(&t);
        assert!(now <= last + 1e-9 && last - now < 0.004, "step {i}: {last} to {now}");
        last = now;
    }
    assert!((last - 1.036).abs() < 1e-9, "and is the slider's own again: {last}");
    t.hw(0, Action::Tempo(0), 1.0); assert!((tempo(&t) - 1.06).abs() < 1e-9, "the end is the end of the range now");
    // The wrong end does not catch, and the lower one works alike.
    let mut t = Two::new();
    for _ in 0..4 { if (t.0[0].decks[0].range - 0.16).abs() > 0.001 { t.act(0, Action::TempoRange(0), 1.0); } }
    for v in [0.0, -0.5, -0.75] { t.hw(0, Action::Tempo(0), v); }
    for _ in 0..2 { t.act(0, Action::TempoRange(0), 1.0); }
    assert!((t.0[0].decks[0].range - 0.06).abs() < 0.001);
    t.hw(0, Action::Tempo(0), 1.0); assert!((tempo(&t) - 0.88).abs() < 1e-9);
    // Straight over to the lower end, as fast as a slider goes.
    t.hw(0, Action::Tempo(0), -1.0); assert!((tempo(&t) - 0.88).abs() < 1e-9);
    t.hw(0, Action::Tempo(0), 0.0); assert!((tempo(&t) - 1.0).abs() < 1e-9);
}

#[test]
fn a_tempo_let_go_on_its_way_back_does_not_jump() {
    let mut t = Two::new();
    for d in [0, 2] { let (x, now) = (tr(30 + d as u64, 124.0), t.1); t.0[0].input(Input::Loaded(d, x.clone()), now); t.0[1].input(Input::Arrived(x), now); t.settle(); }
    for _ in 0..4 { if (t.0[0].decks[0].range - 0.10).abs() > 0.001 { t.act(0, Action::TempoRange(0), 1.0); } }
    for v in [0.0, 0.4, 0.8] { t.hw(0, Action::Tempo(0), v); }
    for _ in 0..3 { t.act(0, Action::TempoRange(0), 1.0); }
    // Caught at the end and most of the way back, then a look at deck 3 and over again.
    for v in [1.0, 0.9, 0.83] { t.hw(0, Action::Tempo(0), v); }
    let before = t.0[0].decks[0].tempo;
    t.act(0, Action::Layer(2), 1.0);
    t.act(0, Action::Layer(0), 1.0);
    // A quick push through the value that plays: from here on it is the slider's own.
    t.hw(0, Action::Tempo(0), 0.9);
    let now = t.0[0].decks[0].tempo;
    assert!((now - 1.054).abs() < 1e-9, "{before} to {now}");
    // The same if the slider was brought to that place on the other deck.
    for d in [2, 0] { t.act(0, Action::Layer(d), 1.0); if d == 2 { t.hw(0, Action::Tempo(2), 0.9); } }
    t.hw(0, Action::Tempo(0), 0.91);
    assert!((t.0[0].decks[0].tempo - 1.0546).abs() < 1e-9);
}

#[test]
fn color_fx_off_with_the_second_press() {
    let on = |t: &Two| pick(t.0[0].mix[CFX].v, 8.0);
    // An ordinary button, or the one on screen.
    let mut t = Two::new();
    for _ in 0..2 { t.act(0, Action::ColorFx(2), 1.0); t.act(0, Action::ColorFx(2), 0.0); assert_eq!(on(&t), 2); t.act(0, Action::ColorFx(2), 1.0); t.act(0, Action::ColorFx(2), 0.0); assert_eq!(on(&t), 7); }
    // The DDJ-FLX10's tell their state, and once more what our lights changed.
    t.act(0, Action::ColorState(5), 1.0); assert_eq!(on(&t), 5);
    t.act(0, Action::ColorState(5), 1.0); assert_eq!(on(&t), 5, "our own light coming back");
    t.act(0, Action::ColorState(1), 1.0); t.act(0, Action::ColorState(5), 0.0); assert_eq!(on(&t), 1, "changing over");
    t.act(0, Action::ColorState(1), 0.0); assert_eq!(on(&t), 7);
}

#[test]
fn shift_cue_goes_back_to_the_start() {
    let mut t = four();
    t.0[0].input(Input::Seek(0, 50.0), t.1); t.settle();
    let cue = t.0[0].decks[0].cue;
    t.act(0, Action::ToStart(0), 1.0); t.act(0, Action::ToStart(0), 0.0);
    let s = t.0[1].decks[0];
    assert!(!s.playing && s.pos == 0.0 && s.cue == cue);
    // A running deck keeps running, out of its loop.
    t.0[0].input(Input::Seek(0, 50.0), t.1); t.act(0, Action::Play(0), 1.0); t.act(0, Action::BeatLoop(0, 4.0), 1.0);
    t.act(0, Action::ToStart(0), 1.0);
    let s = t.0[1].decks[0];
    assert!(s.playing && s.looping.is_none() && s.pos_at(t.1).abs() < 0.6, "{}", s.pos_at(t.1));
}

#[test]
fn headphone_knobs_never_wait() {
    let mut t = Two::new();
    for a in [Action::CueMix, Action::Phones, Action::Master] {
        t.hw(0, a, 0.2); t.act(0, a, 0.9); t.hw(0, a, 0.3);
        assert!(t.0[0].ghost(a).is_none());
    }
    let l = t.0[0].local;
    assert!([l.cue_mix, l.phones, l.master].iter().all(|v| (v - 0.3).abs() < 1e-6));
}

#[test]
fn the_loop_button_has_a_length() {
    let mut t = four();
    t.act(0, Action::Play(0), 1.0);
    for beats in [4.0f32, 8.0, 1.0] {
        t.0[0].auto_loop = beats;
        t.act(0, Action::LoopToggle(0), 1.0);
        let (a, b) = t.0[1].decks[0].looping.unwrap();
        assert!(((b - a) * 128.0 / 60.0 - beats as f64).abs() < 1e-6);
        t.act(0, Action::LoopToggle(0), 1.0);
        assert!(t.0[1].decks[0].looping.is_none());
    }
}

#[test]
fn a_back_spin_runs_until_the_wheel_slows_down() {
    let mut t = four();
    t.0[0].input(Input::Seek(0, 60.0), t.1); t.settle();
    t.act(0, Action::Play(0), 1.0);
    let turn = |t: &mut Two, held: bool, speed: f64, secs: f64| { for _ in 0..(secs / 0.002).round() as usize { t.1 += 0.002; let now = t.1; t.0[0].input(Input::Act(if held { Action::JogScratch(0) } else { Action::JogBend(0) }, speed * 0.002 / 1.8 * 720.0), now); t.0[0].tick(now); } };
    let now = t.1; t.0[0].input(Input::Act(Action::JogTouch(0), 1.0), now);
    let from = t.0[0].decks[0].pos_at(now);
    // Pulled back hard and let go; the wheel runs out over half a second.
    turn(&mut t, true, -5.0, 0.15);
    let now = t.1; t.0[0].input(Input::Act(Action::JogTouch(0), 0.0), now);
    for i in 0..10 { turn(&mut t, false, -5.0 * 0.75f64.powi(i), 0.05); if i < 7 { assert!(t.0[0].decks[0].rate < -0.5, "still spinning at step {i}: {}", t.0[0].decks[0].rate); } }
    let now = t.1; let s = t.0[0].decks[0];
    let back = from - s.pos_at(now);
    assert!((1.4..1.9).contains(&back), "went back {back} s");
    // It ends by itself, and the deck plays on.
    for _ in 0..100 { t.1 += 0.002; let now = t.1; t.0[0].tick(now); }
    let s = t.0[0].decks[0];
    assert!(s.playing && s.rate == s.tempo);
    // Holding the wheel during the spin stops it at once.
    let now = t.1; t.0[0].input(Input::Act(Action::JogTouch(0), 1.0), now); turn(&mut t, true, -5.0, 0.1);
    let now = t.1; t.0[0].input(Input::Act(Action::JogTouch(0), 0.0), now); turn(&mut t, false, -4.0, 0.05);
    let now = t.1; t.0[0].input(Input::Act(Action::JogTouch(0), 1.0), now);
    for _ in 0..200 { t.1 += 0.002; let now = t.1; t.0[0].tick(now); }
    assert_eq!(t.0[0].decks[0].rate, 0.0);
    // A slow release starts the deck right away.
    let now = t.1; t.0[0].input(Input::Act(Action::JogTouch(0), 0.0), now);
    assert_eq!(t.0[0].decks[0].rate, t.0[0].decks[0].tempo);
}
#[test]
fn a_knob_that_has_to_catch_says_so() {
    let mut t = Two::new();
    let low = Action::Mix(mix_id(1, Param::Low));
    t.hw(0, low, 0.5); assert!(t.0[0].miss.is_none());
    t.act(1, low, 0.2);
    t.hw(0, low, 0.505); assert!(t.0[0].miss.is_none(), "only trembling");
    t.hw(0, low, 0.55);
    let m = t.0[0].miss.unwrap();
    assert!(m.what == low && !m.caught && m.goal < m.own);
    t.hw(0, low, 0.3); assert!(!t.0[0].miss.unwrap().caught);
    t.hw(0, low, 0.19); assert!(t.0[0].miss.unwrap().caught);
    let m = t.0[0].miss; t.hw(0, low, 0.1); assert_eq!(t.0[0].miss, m, "nothing more to say");
}

#[test]
fn which_deck_you_look_at_is_your_own_business() {
    let mut t = four();
    let before = (t.0[1].decks, t.0[1].mix);
    for d in [2, 0, 3, 1] {
        t.0[0].input(Input::Act(Action::Layer(d), 1.0), t.1);
        let out: Vec<Out> = t.0[0].drain().collect();
        assert!(out.iter().any(|o| matches!(o, Out::Layer(x) if *x == d)) && !out.iter().any(|o| matches!(o, Out::Net(_))));
    }
    t.settle();
    assert_eq!((t.0[1].decks, t.0[1].mix), before);
}

#[test]
fn a_loop_shows_from_in_until_out() {
    let mut t = Two::new();
    t.0[0].input(Input::Loaded(0, tr(5, 120.0)), t.1); t.settle();
    let from = |t: &Two| t.0[0].loop_from(0);
    t.act(0, Action::Play(0), 1.0);
    assert_eq!(from(&t), None);
    t.act(0, Action::LoopInHalf(0), 1.0);
    let a = from(&t).expect("begins with IN");
    for _ in 0..30 { t.settle(); }
    assert_eq!(from(&t), Some(a), "stays while it plays on");
    t.act(0, Action::LoopOutDouble(0), 1.0);
    assert_eq!(from(&t), None);
    assert_eq!(t.0[0].decks[0].looping.unwrap().0, a);
    // Left again: no new one is begun by that. EXIT calls off a begun one.
    t.act(0, Action::LoopExit(0), 1.0); assert_eq!(from(&t), None);
    t.act(0, Action::LoopIn(0), 1.0); assert!(from(&t).is_some());
    t.act(0, Action::LoopExit(0), 1.0); assert_eq!(from(&t), None);
    assert!(t.0[0].decks[0].looping.is_none());
    // A beat loop takes its place.
    t.act(0, Action::LoopIn(0), 1.0); t.act(0, Action::BeatLoop(0, 4.0), 1.0); assert_eq!(from(&t), None);
}

#[test]
fn instant_doubles_run_on_the_same_groove() {
    let mut t = Two::new();
    for (d, id) in [(0, 5), (1, 6)] { let x = tr(id, 120.0 + id as f64); t.0[0].input(Input::Loaded(d, x.clone()), t.1); t.0[1].input(Input::Arrived(x), t.1); }
    t.settle();
    let double = |t: &mut Two, d, from| { t.1 += 0.01; t.0[0].input(Input::Double(d, from), t.1); t.settle(); };
    let same = |t: &Two, i: usize| { let (a, b) = (t.0[i].decks[0], t.0[i].decks[1]); (0..200).all(|k| { let x = t.1 + 0.1 + k as f64 * 0.05; (a.pos_at(x) - b.pos_at(x)).abs() < 1e-9 }) };
    t.act(0, Action::Tempo(0), 1.031); t.act(0, Action::Play(0), 1.0);
    for _ in 0..20 { t.settle(); }
    double(&mut t, 1, 0);
    for i in 0..2 {
        assert_eq!(t.0[i].decks[1].track, 5); assert!(t.0[i].tracks[1].is_some());
        assert!(t.0[i].decks[1].playing && same(&t, i), "for DJ {i}");
    }
    // A playing deck is never replaced.
    let x = tr(9, 100.0); t.0[0].input(Input::Loaded(2, x), t.1);
    double(&mut t, 0, 2); assert_eq!(t.0[0].decks[0].track, 5);
    // A loop comes along, and a resting deck is doubled at rest.
    t.act(0, Action::Play(1), 1.0); t.act(0, Action::BeatLoop(0, 1.0), 1.0);
    double(&mut t, 1, 0); assert_eq!(t.0[1].decks[1].looping, t.0[1].decks[0].looping); assert!(same(&t, 1));
    t.act(0, Action::Play(0), 1.0); t.act(0, Action::Play(1), 1.0);
    double(&mut t, 1, 0); assert!(!t.0[0].decks[1].playing && same(&t, 0));
}

#[test]
fn a_players_wheel_speed_moves_the_record() {
    let mut t = Two::new();
    t.0[0].input(Input::Loaded(0, tr(5, 120.0)), t.1); t.settle();
    let run = |t: &mut Two, secs: f64, say: Option<(Action, f64)>| { for i in 0..(secs / 0.002) as usize { t.1 += 0.002; if let (Some((a, v)), 0) = (say, i % 5) { t.0[0].input(Input::Act(a, v), t.1); } t.0[0].tick(t.1); t.0[0].drain(); } };
    let pos = |t: &Two| t.0[0].decks[0].pos_at(t.1);
    t.act(0, Action::Play(0), 1.0); run(&mut t, 5.0, None);
    // Held: it stands. Turned at half speed for a second: half a second further.
    t.act(0, Action::JogTouch(0), 1.0); run(&mut t, 0.5, Some((Action::TopSpeed(0), 0.0)));
    let a = pos(&t); run(&mut t, 0.5, Some((Action::TopSpeed(0), 0.0))); assert!((pos(&t) - a).abs() < 0.001);
    run(&mut t, 1.0, Some((Action::TopSpeed(0), 0.5))); run(&mut t, 0.2, Some((Action::TopSpeed(0), 0.0)));
    assert!((pos(&t) - a - 0.5).abs() < 0.03, "{}", pos(&t) - a);
    let a = pos(&t); run(&mut t, 0.6, Some((Action::TopSpeed(0), -1.0))); run(&mut t, 0.2, Some((Action::TopSpeed(0), 0.0)));
    assert!((pos(&t) - a + 0.6).abs() < 0.03, "{}", pos(&t) - a);
    // Let go: it plays on, at its tempo.
    t.act(0, Action::JogTouch(0), 0.0); run(&mut t, 0.5, None); let a = pos(&t); run(&mut t, 1.0, None); assert!((pos(&t) - a - 1.0).abs() < 1e-6);
    // The ring only pushes, and it ends by itself if the last message got lost.
    let a = pos(&t); run(&mut t, 0.5, Some((Action::RingSpeed(0), 1.0))); run(&mut t, 1.5, None);
    let push = pos(&t) - a - 2.0; assert!(push > 0.002 && push < 0.08, "{push}");
    let a = pos(&t); run(&mut t, 1.0, None); assert!((pos(&t) - a - 1.0).abs() < 1e-6);
    // SEARCH runs while held; the needle moves only a resting deck.
    let a = pos(&t); t.act(0, Action::Search(0, 1), 1.0); run(&mut t, 1.0, None); t.act(0, Action::Search(0, 1), 0.0); assert!(pos(&t) - a > 10.0);
    let a = (pos(&t), t.1); t.act(0, Action::Needle(0), 0.01); assert!((pos(&t) - a.0 - (t.1 - a.1)).abs() < 1e-6, "not while playing");
    t.act(0, Action::Play(0), 1.0); t.act(0, Action::Needle(0), 0.5);
    let len = t.0[0].tracks[0].as_ref().unwrap().len_s(); assert!((pos(&t) - len * 0.5).abs() < 0.6, "{} of {len}", pos(&t));
}

// --- Correcting beat grids by hand.
fn grid(c: &Core, d: usize) -> &Grid { &c.tracks[d].as_ref().unwrap().meta.grid }
/// Both of them have track `id` at `bpm` on deck `d`, as after a transfer.
fn give(t: &mut Two, d: usize, id: u64, bpm: f64) {
    t.1 += 0.01;
    t.0[0].input(Input::Loaded(d, tr(id, bpm)), t.1); t.settle();
    if t.0[1].tracks[d].is_none() { t.0[1].input(Input::Arrived(tr(id, bpm)), t.1); }
    t.settle();
}
fn edit(t: &mut Two, dj: usize, d: usize, e: Edit) { t.1 += 0.01; let id = t.0[dj].decks[d].track; t.0[dj].input(Input::Grid(d, id, e), t.1); t.settle(); }

#[test]
fn a_corrected_grid_is_the_same_for_both() {
    let mut t = Two::new();
    give(&mut t, 0, 5, 128.0);
    edit(&mut t, 0, 0, Edit::Move(0.010));
    edit(&mut t, 1, 0, Edit::Half);
    edit(&mut t, 1, 0, Edit::Bpm(127.5));
    assert_eq!(grid(&t.0[0], 0), grid(&t.0[1], 0));
    assert!((grid(&t.0[0], 0).bpm_at(9.0) - 127.5).abs() < 1e-6);
    // Either of them can put it back.
    edit(&mut t, 0, 0, Edit::Reset);
    for c in &t.0 { assert!((grid(c, 0).bpm_at(9.0) - 128.0).abs() < 1e-6 && (grid(c, 0).time_of(0.0)).abs() < 1e-6); assert!(c.tracks[0].as_ref().unwrap().meta.base.is_none()); }
    // Corrected while the file is still on its way.
    t.1 += 0.01;
    t.0[0].input(Input::Loaded(1, tr(6, 100.0)), t.1); t.settle();
    edit(&mut t, 0, 1, Edit::Double);
    t.0[1].input(Input::Arrived(tr(6, 100.0)), t.1); t.settle();
    assert_eq!(grid(&t.0[0], 1), grid(&t.0[1], 1));
    assert!((grid(&t.0[1], 1).bpm_at(9.0) - 200.0).abs() < 1e-6);
}
#[test]
fn a_track_known_from_before_gets_the_grid_of_the_session() {
    // Ben has the track on his computer from playing alone, with a grid of his own.
    let mut t = Two([Core::new(1), Core::new(2)], 1.0);
    t.0[1].input(Input::Loaded(0, tr(5, 128.0)), 1.0);
    for _ in 0..9 { t.0[1].input(Input::Grid(0, 5, Edit::Move(0.02)), 1.0); }
    t.0[0].input(Input::Loaded(0, tr(5, 130.0)), 1.0);
    t.0[0].input(Input::Connected { host: true }, 1.0);
    t.0[1].input(Input::Connected { host: false }, 1.0);
    t.settle();
    assert_eq!(grid(&t.0[0], 0), grid(&t.0[1], 0));
    assert!((grid(&t.0[1], 0).bpm_at(1.0) - 130.0).abs() < 1e-6);
    // And the other way round, later in the session.
    t.0[0].input(Input::Loaded(1, tr(7, 90.0)), t.1); t.0[1].input(Input::Arrived(tr(7, 90.0)), t.1); t.settle();
    t.1 += 0.01; t.0[1].input(Input::Loaded(2, tr(7, 91.0)), t.1); t.settle();
    for c in &t.0 { for d in [1, 2] { assert!((grid(c, d).bpm_at(1.0) - 91.0).abs() < 1e-6); } }
    // The deck that had it before keeps its own copy of the sound, or it would be heard.
    assert!(!std::sync::Arc::ptr_eq(&t.0[1].tracks[1].as_ref().unwrap().audio, &t.0[1].tracks[2].as_ref().unwrap().audio));
}
#[test]
fn correcting_never_makes_the_crowd_hear_a_jump() {
    let mut t = Two::new();
    give(&mut t, 0, 5, 128.0); give(&mut t, 1, 6, 126.0);
    t.act(0, Action::Play(0), 1.0);
    t.act(0, Action::Leader(0), 1.0);
    t.act(0, Action::Sync(1), 1.0);
    t.act(0, Action::Play(1), 1.0);
    let off = |t: &Two| { let c = &t.0[0]; let b = |d: usize| grid(c, d).beat_at(c.decks[d].pos_at(t.1)); let x = (b(1) - b(0)).rem_euclid(1.0); x.min(1.0 - x) };
    assert!(off(&t) < 0.01);
    // Both faders up: sound, tempo and place stay exactly as they were.
    for d in 0..2 { t.act(0, Action::Mix(mix_id(d, Param::Fader)), 1.0); }
    let before = t.0[0].decks;
    for e in [Edit::Half, Edit::Move(0.03), Edit::Double] { for d in [1, 0] { edit(&mut t, 0, d, e.clone()); } }
    edit(&mut t, 0, 1, Edit::Move(0.05));
    for d in 0..2 { let (a, b) = (before[d], t.0[0].decks[d]); assert_eq!((a.ver, a.pos, a.rate), (b.ver, b.pos, b.rate), "deck {d}"); }
    assert!(off(&t) > 0.05);
    // Fader down, still in the headphones: it goes along at once.
    t.act(0, Action::Mix(mix_id(1, Param::Fader)), 0.0);
    edit(&mut t, 0, 1, Edit::Move(0.02));
    assert!(off(&t) < 0.01, "{}", off(&t));
    assert_eq!(t.0[0].decks[1], t.0[1].decks[1]);
}
#[test]
fn every_correction_does_what_it_says() {
    let len = 300.0;
    let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
    let on = |g: &Grid, t: f64| { let b = g.beat_at(t); near(b, b.round()) };
    let one = |g: &Grid, t: f64| on(g, t) && g.is_downbeat(g.beat_at(t).round() as i64);
    let steady = Grid { first: 3, ..Grid::constant(120.0, 0.2, len) };
    // A drummer: a little faster and slower.
    let mut b = vec![0.3]; for i in 0..500 { b.push(b[i] + 0.5 + 0.02 * (i as f64 / 9.0).sin()); }
    let live = Grid::new(b.clone(), 2);
    assert!(steady.line.is_some() && live.line.is_none());
    for g in [&steady, &live] {
        let e = |e: Edit, here: f64| { let s = g.edited(&e, here, None).unwrap(); let n = s.grid(len); assert_eq!(Slim::of(&n).beats.is_empty(), s.beats.is_empty()); n };
        // Through our own short form and back, nothing moves.
        let same = Slim::of(g).grid(len);
        for t in [1.0, 77.7, 200.0] { assert!(near((same.beat_at(t) - g.beat_at(t)).fract(), 0.0) || near((same.beat_at(t) - g.beat_at(t)).fract().abs(), 1.0)); }
        let k = g.beat_at(100.0).round();
        let (t0, mid) = (g.time_of(k), g.time_of(k + 0.5));
        assert!(on(&e(Edit::Move(0.007), 9.0), t0 + 0.007));
        assert!(on(&e(Edit::Beat, t0 + 0.06), t0 + 0.06) && on(&e(Edit::Beat, t0 - 0.06), t0 - 0.06));
        for i in 0..4 { let t = g.time_of(k + i as f64); let n = e(Edit::One, t + 0.05); assert!(one(&n, t) && !one(&n, g.time_of(k + i as f64 + 1.0))); }
        let half = e(Edit::Half, t0); let x = half.beat_at(mid); assert!((x - x.round()).abs() < 0.03);
        let two = e(Edit::Double, t0); assert!(on(&two, t0) && on(&two, mid));
        let slow = e(Edit::Halve, t0);
        assert!((two.bpm_at(100.0) / g.bpm_at(100.0) - 2.0).abs() < 0.05 && (slow.bpm_at(100.0) / g.bpm_at(100.0) - 0.5).abs() < 0.05);
        // The one stays a one.
        let o = (0..4).map(|i| g.time_of(k - i as f64)).find(|t| one(g, *t)).unwrap();
        assert!(one(&two, o) && one(&slow, o));
    }
    // Beats stay in the bar where they were, and the held one stays in place.
    let n = steady.edited(&Edit::Bpm(121.0), 50.0, None).unwrap().grid(len);
    assert!(on(&n, 0.2) && near(n.bpm_at(9.0), 121.0) && n.is_downbeat(n.beat_at(0.2).round() as i64) == steady.is_downbeat(0));
    let n = steady.edited(&Edit::Bpm(121.0), 50.0, Some(100.2)).unwrap().grid(len);
    assert!(on(&n, 100.2));
    // The track is really at 120.3, and its first beat is right.
    let real = |i: f64| 0.2 + i * 60.0 / 120.3;
    let n = steady.edited(&Edit::Fit, real(80.0), Some(0.2)).unwrap().grid(len);
    assert!(near(n.bpm_at(1.0), 120.3) && on(&n, real(400.0)));
    assert!(steady.edited(&Edit::Fit, 1.0, Some(0.2)).is_err(), "too close to tell");
    // From nothing: a tempo is enough.
    let none = Grid::default();
    assert!(none.edited(&Edit::Half, 0.0, None).is_err());
    let n = none.edited(&Edit::Bpm(140.0), 7.3, None).unwrap().grid(len);
    assert!(one(&n, 7.3) && near(n.bpm_at(0.0), 140.0));
    // Nothing impossible comes out.
    for b in [0.0, -5.0, 1e9, f64::NAN] { assert!(steady.edited(&Edit::Bpm(b), 0.0, None).is_err()); }
    assert!(Grid::constant(250.0, 0.0, len).edited(&Edit::Double, 0.0, None).is_err());
}

#[test]
fn an_uneven_grid_becomes_steady() {
    let len = 200.0;
    let own = Grid { first: 2, ..Grid::constant(130.0, 0.1, len) };
    let k = 60.0 / 130.0;
    let is = |g: &Slim, at: f64, one: i64| { let n = g.grid(len); let b = n.beat_at(at); assert!((n.bpm_at(9.0) - 130.0).abs() < 1e-6 && (b - b.round()).abs() < 1e-3 && n.is_downbeat(b.round() as i64 + one), "{g:?}"); };
    let bent = |at: f64, by: f64, first: u8| Grid::new((0..400).map(|i| at + k * i as f64 + by * (i as f64 * 0.7).sin()).collect(), first);
    // Nearly right, so the exact place is ours and the bar is the library's.
    let old = bent(0.112, 0.012, 1);
    assert!(old.line.is_none());
    is(&Slim::steady(&old, &own), 0.1, 0);
    // On the other half of the beat: the library says so clearly.
    is(&Slim::steady(&bent(0.1 + k / 2.0, 0.012, 3), &own), 0.1 + k / 2.0, 2);
    // At a tempo of its own, it has nothing to say about beats or bars.
    let wild = Grid::new((0..300).map(|i| 0.2 + 0.52 * i as f64 + 0.03 * (i as f64).sin()).collect(), 1);
    assert_eq!(Slim::steady(&wild, &own), Slim::of(&own));
}
#[test]
fn a_resting_deck_follows_the_mouse() {
    let mut t = Two::new();
    give(&mut t, 0, 5, 128.0);
    let v = t.0[0].decks[0].ver;
    for i in 0..50 { t.1 += 0.016; t.0[0].input(Input::Seek(0, 10.0 + i as f64), t.1); }
    t.settle();
    for c in &t.0 { assert!(!c.decks[0].playing && (c.decks[0].pos - 59.0).abs() < 1e-9); }
    assert!(t.0[0].decks[0].ver > v);
}
#[test]
fn a_deck_is_unloaded_for_both() {
    let mut t = four();
    let go = |t: &mut Two, dj: usize| { t.1 += 0.01; let now = t.1; t.0[dj].input(Input::Unload(1), now); t.settle(); };
    t.act(0, Action::Play(1), 1.0);
    let id = t.0[0].decks[1].track;
    go(&mut t, 1);
    assert!(t.0[0].decks[1].playing && t.0[0].decks[1].track == id, "what plays stays");
    t.act(0, Action::Play(1), 1.0);
    let before = t.0[0].decks[1];
    go(&mut t, 1);
    for c in &t.0 {
        let d = c.decks[1];
        assert!(d.track == 0 && c.tracks[1].is_none() && !d.playing && d.looping.is_none());
        assert_eq!((d.tempo, d.range, d.synced, d.quantize), (before.tempo, before.range, before.synced, before.quantize));
    }
    // Twice does nothing, and the other decks are as they were.
    go(&mut t, 0);
    assert!(t.0[1].tracks[0].is_some() && t.0[1].decks[0].track != 0);
}
#[test]
fn going_back_to_the_library_is_heard_by_nobody() {
    let mut t = four();
    t.act(0, Action::Play(0), 1.0);
    t.1 += 5.0;
    t.act(0, Action::HotCue(0, 3), 1.0);
    let (id, old) = { let o = t.0[0].tracks[0].clone().unwrap(); (o.id, o) };
    assert!(t.0[1].hot_of(0)[3].is_some());
    let mut meta = old.meta.clone();
    meta.hot[0] = Some(HotCue { start: 2.0, end: None, rgb: [1; 3], spot: None });
    meta.memory = vec![Mem { start: 4.0, end: None, name: "In".into() }];
    meta.grid = Grid::constant(64.0, 0.25, 300.0);
    let was = t.0[0].decks[0];
    let now = t.1;
    t.0[0].input(Input::Fresh(std::sync::Arc::new(Track { id, meta, rate: 100.0, audio: vec![0.0; 2].into(), wave: Default::default(), wave_off: 0.0, onsets: Default::default(), first_sound: 0.0, fine: Default::default() })), now);
    t.settle();
    for c in &t.0 {
        assert!(c.hot_of(0)[0].is_some() && c.hot_of(0)[3].is_none() && c.mem_of(0).len() == 1);
        assert!((c.tracks[0].as_ref().unwrap().meta.grid.bpm_at(10.0) - 64.0).abs() < 1e-6);
        assert!(c.decks[0].playing && (c.decks[0].pos_at(now) - was.pos_at(now)).abs() < 1e-9 && c.decks[0].rate == was.rate);
    }
    // The sound itself is the one that was there.
    assert!(std::sync::Arc::ptr_eq(&t.0[0].tracks[0].as_ref().unwrap().audio, &old.audio));
}
