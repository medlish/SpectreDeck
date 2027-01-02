//! The brain. Turns button presses and network messages into deck states.
//! It has no threads and no clock of its own (`now` is passed in), so the
//! tests can run two of them against a simulated bad connection.
use crate::engine::EngineMsg;
use crate::eggs::Egg;
use crate::fx;
use crate::model::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Action {
    Play(usize), Cue(usize), HotCue(usize, usize), ClearHotCue(usize, usize),
    Sync(usize), LoopIn(usize), LoopOut(usize), LoopExit(usize), BeatLoop(usize, f32),
    /// Leaves the loop, or starts a 4-beat one.
    LoopToggle(usize),
    /// Halves or doubles the loop.
    LoopScale(usize, f32),
    /// LOOP IN and LOOP OUT of units where they halve and double a running loop.
    LoopInHalf(usize), LoopOutDouble(usize),
    /// Back into the loop left last.
    Reloop(usize),
    /// One button for both: out of the loop, or back into it.
    ReloopExit(usize),
    /// Memory cues: call the next (1) or previous (-1) one, save, delete.
    MemCall(usize, i8), MemSet(usize), MemDelete(usize),
    /// Units with one pair of buttons for both: loop length in a loop, memory cues otherwise.
    CallOrScale(usize, i8),
    BeatJump(usize, f32), TempoRange(usize), TempoReset(usize), Quantize(usize),
    /// Sound Color FX for all channels; the same one again switches it off.
    ColorFx(u8),
    /// Beat FX: choose, step through, channel, on/off, the unit's own switch, BEAT buttons.
    FxType(u8), FxNext(i8), FxCh(u8), FxOn, FxState, FxBeat(i8),
    /// Master Tempo: keep the key when the tempo changes.
    KeyLock(usize),
    /// Shifts the key to this many semitones from the original.
    KeyShift(usize, i8),
    /// One semitone up or down.
    KeyStep(usize, i8),
    /// Shifts the key to the nearest one that goes with the master's, or back.
    KeySync(usize),
    /// Back to the beginning of the track.
    ToStart(usize),
    JogTouch(usize), Pfl(usize), /** The master in your headphones. */ MasterCue, LoadSelected(usize),
    /// Make this deck the one the others sync to.
    Leader(usize),
    /// The controller now drives this deck (deck select button).
    Layer(usize),
    /// Crossfader side: 0 left, 0.5 none, 1 right.
    Assign(usize, f32),
    /// Turning controls, value in -1..1 (tempo) or 0..1.
    Tempo(usize), Mix(usize), CueMix, Phones, Master,
    /// Relative controls, value in ticks.
    JogScratch(usize), JogBend(usize), JogSearch(usize), Browse,
    /// Players tell the wheel's speed instead of its steps (1 = a record at normal
    /// speed): with a hand on the top, and of the outer ring.
    TopSpeed(usize), RingSpeed(usize),
    /// Runs through the track while held, backwards or forwards.
    Search(usize, i8),
    /// Needle search: a place in the track, 0..1. Only while the deck rests.
    Needle(usize),
    /// Zooms the waveforms, value in steps.
    Zoom,
    /// Browser: press on the selector, back, and larger track list.
    Enter, Back, View,
    /// One track up or down.
    BrowseStep(i8),
    /// Listen to the selected track in the headphones, or stop; jump ahead in it.
    Preview, PreviewSkip,
    /// A control that was switched off.
    Nothing,
    /// The DDJ-FLX10's Color FX buttons: they remember by themselves whether they are
    /// on, and tell every change, also one that our lights made.
    ColorState(u8),
}

#[derive(Clone)]
pub enum Input {
    /// A button (1.0 down, 0.0 up), ticks, or a position set on screen.
    Act(Action, f64),
    /// A position reported by a physical knob or fader: needs pick-up.
    Hw(Action, f64),
    Seek(usize, f64),
    Loaded(usize, TrackRef),
    LoadFailed(usize),
    /// Corrects the beat grid of this deck's track, if it is still this one.
    Grid(usize, u64, Edit),
    /// All hot cues of this deck's track at once, if it is still this one.
    HotCues(usize, u64, [Option<HotCue>; HOTS]),
    /// This track's cues and grid as they are saved now, wherever it is loaded.
    Fresh(TrackRef),
    /// Takes the track off a deck that stands still.
    Unload(usize),
    /// Instant doubles: the first deck gets the second one's track, at the same place.
    Double(usize, usize),
    /// A track that arrived from the other DJ.
    Arrived(TrackRef),
    Remote(Msg),
    /// What you browse and listen to, for the other DJ to see.
    Look(crate::partner::Look),
    Connected { host: bool },
    Disconnected,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Msg {
    Deck(u8, DeckState),
    Mix(u8, Reg),
    Memory { track: u64, list: Vec<Mem> },
    Hot { track: u64, cues: [Option<HotCue>; HOTS] },
    Snapshot { decks: [DeckState; DECKS], mix: Vec<Reg> },
    /// What the sender browses and listens to.
    Look(crate::partner::Look),
    /// The beat grid of a track, so that both of you have the same one.
    Grid { track: u64, now: Regrid },
}

/// A track's beat grid as of a version. As with decks, the highest (version, author) wins.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Regrid {
    pub ver: u64, pub peer: u8, pub grid: Slim,
    /// The grid the track came with, if `grid` was corrected by hand.
    pub base: Option<Slim>,
    /// Corrected just now, so worth remembering.
    pub fresh: bool,
}

pub enum Out {
    Engine(EngineMsg),
    Net(Msg),
    NeedTrack(u64),
    Browse(i32),
    Zoom(i32),
    LoadSelected(usize),
    Layer(usize),
    /// Preview: play or stop, or (true) jump ahead.
    Preview(bool),
    Enter, Back, View,
    Notice(String),
    Egg(usize, Egg),
    /// A beat grid was corrected by hand (or, without one, put back).
    Fixed(TrackRef),
    /// You changed the cues of this track.
    Cues(TrackRef, [Option<HotCue>; HOTS], std::sync::Arc<Vec<Mem>>),
}

#[derive(Clone, Copy, Default)]
struct Jog { /** The wheel's own speed (1 = a record at 33 rpm) as of `ticked`. */ speed: f64, ticked: f64, /** Let go while spinning: it runs on until the wheel has slowed down. */ spin: bool, touched: bool, target: f64, bend: f64, dirty: bool, sent: f64, /** Speeds told by a player, top and ring, and when each was last heard. */ told: [(f64, f64); 2], /** SEARCH is held: direction. */ search: i8 }


/// Over how long the wheel's speed is measured, in seconds.
const SPEED_TAU: f64 = 0.030;
impl Jog {
    fn turned(&mut self, ticks: f64, now: f64) {
        self.speed = self.speed_at(now) + ticks / TICKS_PER_REV * SEC_PER_REV / SPEED_TAU;
        self.ticked = now;
    }
    fn speed_at(&self, now: f64) -> f64 { self.speed * (-(now - self.ticked).max(0.0) / SPEED_TAU).exp() }
}

/// Your own knob or fader, moved while it does not hold its value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Miss { pub what: Action, /** Where yours stands and where it has to go, 0..1. */ pub own: f64, pub goal: f64, pub t: f64, /** It has just got there. */ pub caught: bool }

#[derive(Clone, Copy)]
struct Pick { last: Option<f64>, engaged: bool }
/// How close to its end a tempo slider counts as there, and over how much of its way
/// back a tempo beyond the range gives way to the slider's own.
const EDGE: f64 = 0.97;
const EASE: f64 = 0.15;

pub struct Core {
    pub peer: u8,
    pub connected: bool,
    /// How strongly the outer jog ring bends the tempo, 1.0 = normal.
    pub ring: f64,
    /// Hot cues pressed on a paused deck play only while held.
    pub gate: bool,
    /// Memory cues can't be called while the deck plays.
    pub mem_lock: bool,
    /// Beats of the loop that the 4 BEAT button makes.
    pub auto_loop: f32,
    /// When Sync was last pressed on each deck, and how often in a row.
    taps: [(f64, u8); DECKS],
    /// Your own last start: deck and time.
    started: Option<(usize, f64)>,
    /// Per deck: a tempo beyond the slider's range, caught at the slider's end.
    beyond: [Option<f64>; DECKS],
    /// When the unit last reported its effect switch.
    fx_state: f64,
    /// How far ahead local presses take effect. One audio block: starts are then
    /// sample-exact with a constant delay, instead of an early start losing its attack.
    pub lead: f64,
    pub decks: [DeckState; DECKS],
    pub tracks: [Option<TrackRef>; DECKS],
    pub mix: [Reg; MIX_COUNT],
    pub local: Local,
    /// What the other DJ did lately.
    pub seen: crate::partner::Seen,
    /// The deck in front on each side of your controller. Never shared.
    pub front: [usize; 2],
    /// For the warning on screen.
    pub miss: Option<Miss>,
    /// Where each control last lay still, so that a trembling one sets off no warning.
    still: HashMap<u32, f64>,
    pub hot: HashMap<u64, [Option<HotCue>; HOTS]>,
    /// Memory cues by track, as they are now.
    mem: HashMap<u64, std::sync::Arc<Vec<Mem>>>,
    /// Beat grids as they are now, by track.
    grids: HashMap<u64, Regrid>,
    /// The beat last put in place by hand, by deck.
    placed: [Option<f64>; DECKS],
    last_loop: [Option<(f64, f64)>; DECKS],
    /// For `hold_sync`: the offset to keep, and the states it was measured with.
    lock: [Option<(f64, u64, u64)>; DECKS], held_at: f64, ticked: f64,
    /// The offset was made with the wheel since the deck was last put on the beat.
    by_hand: [bool; DECKS],
    cache: Vec<TrackRef>,
    lamport: u64,
    jog: [Jog; DECKS],
    cue_held: [bool; DECKS],
    hot_held: [Option<usize>; DECKS],
    loop_in: [Option<f64>; DECKS],
    /// IN was pressed, and OUT is still to come.
    begun: [bool; DECKS],
    pick: HashMap<u32, Pick>,
    out: Vec<Out>,
}

/// Seconds of silence a deck can stand before the start of a track, so a jump
/// back keeps the phrases aligned.
const LEAD_IN: f64 = 300.0;
const TICKS_PER_REV: f64 = 720.0;
const SEC_PER_REV: f64 = 1.8;
/// Wheel steps for this many seconds of a record at normal speed.
pub fn ticks(secs: f64) -> f64 { secs / SEC_PER_REV * TICKS_PER_REV } // 33⅓ rpm
const SCRATCH_TAU: f64 = 0.010;
const NET_MIN: f64 = 0.008;
/// How many times faster than normal SEARCH runs.
const SEARCH: f64 = 12.0;

fn pick_key(a: Action) -> u32 {
    match a {
        Action::Tempo(d) => d as u32,
        Action::Mix(i) => 10 + i as u32,
        Action::CueMix => 100, Action::Phones => 101, _ => 102,
    }
}

impl Core {
    pub fn new(peer: u8) -> Self {
        let mut mix = [Reg { v: 0.5, ver: 0, peer: 0 }; MIX_COUNT];
        for (i, m) in mix.iter_mut().enumerate() { m.v = mix_default(i); }
        Self {
            peer, connected: false, ring: 1.0, gate: true, mem_lock: true, auto_loop: 4.0, taps: [(-9.0, 0); DECKS], started: None, fx_state: -1.0, beyond: [None; DECKS], lead: 0.003, decks: Default::default(), tracks: Default::default(), mix,
            local: Local::default(), seen: Default::default(), front: [0, 1], miss: None, still: HashMap::new(), lock: [None; DECKS], held_at: f64::NEG_INFINITY, ticked: f64::NEG_INFINITY, by_hand: [false; DECKS], hot: HashMap::new(), mem: HashMap::new(), grids: HashMap::new(), placed: [None; DECKS], last_loop: [None; DECKS], cache: vec![], lamport: 0, jog: Default::default(),
            cue_held: [false; DECKS], hot_held: [None; DECKS], loop_in: [None; DECKS], begun: [false; DECKS], pick: HashMap::new(), out: vec![],
        }
    }
    pub fn drain(&mut self) -> std::vec::Drain<'_, Out> { self.out.drain(..) }

    fn next_ver(&mut self) -> u64 { self.lamport += 1; self.lamport }

    /// Publish a new state for deck `d`, authored here.
    fn commit(&mut self, d: usize, mut s: DeckState, urgent: bool, now: f64) {
        if self.jog[d].touched {
            // A hand on the platter holds the record, whatever is pressed meanwhile.
            // After a jump it holds the new place, not the one it came from.
            let old = self.decks[d];
            if (s.pos - old.pos_at(s.t)).abs() > 1e-6 { self.jog[d].target = s.pos; s.rate = 0.0; } else if s.rate != old.rate { s.rate = 0.0; }
        }
        self.publish(d, s, urgent, now);
    }
    fn publish(&mut self, d: usize, mut s: DeckState, urgent: bool, now: f64) {
        s.ver = self.next_ver();
        s.peer = self.peer;
        self.decks[d] = s;
        self.out.push(Out::Engine(EngineMsg::Deck(d, s)));
        if self.connected {
            if urgent {
                self.jog[d].dirty = false;
                self.jog[d].sent = now;
                self.out.push(Out::Net(Msg::Deck(d as u8, s)));
            } else { self.jog[d].dirty = true; }
        }
    }
    /// The current state re-anchored to the moment a press takes effect.
    fn at(&self, d: usize, now: f64) -> DeckState {
        let mut s = self.decks[d];
        // An unfinished earlier change keeps its later start time.
        let t = (now + self.lead).max(if s.peer == self.peer { s.t } else { 0.0 });
        s.pos = s.pos_at(t);
        s.t = t;
        s
    }
    fn grid(&self, d: usize) -> Option<&Grid> {
        self.tracks[d].as_ref().map(|t| &t.meta.grid).filter(|g| !g.is_empty())
    }
    pub fn bpm(&self, d: usize, now: f64) -> Option<f64> {
        let s = &self.decks[d];
        if let Some(g) = self.grid(d) { return Some(g.bpm_at(s.pos_at(now)) * s.tempo); }
        self.tracks[d].as_ref().map(|t| t.meta.bpm * s.tempo).filter(|b| *b > 0.0)
    }
    pub fn hot_of(&self, d: usize) -> [Option<HotCue>; HOTS] {
        let Some(t) = &self.tracks[d] else { return Default::default() };
        self.hot.get(&t.id).copied().unwrap_or(t.meta.hot)
    }
    /// Other hot cues for the track on this deck: for the other DJ as well, and to be kept.
    fn set_hot(&mut self, d: usize, hot: [Option<HotCue>; HOTS]) {
        let Some(track) = self.tracks[d].as_ref().map(|t| t.id) else { return };
        self.hot.insert(track, hot);
        if self.connected { self.out.push(Out::Net(Msg::Hot { track, cues: hot })); }
        self.keep_cues(d);
    }
    fn keep_cues(&mut self, d: usize) { if let Some(t) = self.tracks[d].clone() { let c = (self.hot_of(d), self.mem_of(d)); self.out.push(Out::Cues(t, c.0, c.1)); } }
    pub fn mem_of(&self, d: usize) -> std::sync::Arc<Vec<Mem>> { self.tracks[d].as_ref().and_then(|t| self.mem.get(&t.id)).cloned().unwrap_or_default() }
    fn set_mem(&mut self, track: u64, mut list: Vec<Mem>) {
        list.sort_by(|a, b| a.start.total_cmp(&b.start));
        if self.connected { self.out.push(Out::Net(Msg::Memory { track, list: list.clone() })); }
        self.mem.insert(track, std::sync::Arc::new(list));
    }
    pub fn leader(&self) -> usize { ((self.mix[LEADER].v * 8.0).round() as usize).min(DECKS - 1) }
    /// Heard by the crowd: running, with its channel fader up.
    fn on_air(&self, d: usize) -> bool { self.decks[d].playing && self.mix[mix_id(d, Param::Fader)].v > 0.005 }
    /// The master passes on when it stops or its fader is pulled down: to the
    /// next deck the crowd hears, or, if it stopped, to any running deck.
    fn hand_over(&mut self, now: f64) {
        let m = self.leader();
        if self.on_air(m) { return; }
        let order = || (1..DECKS).map(move |k| (m + k) % DECKS);
        let next = order().find(|d| self.on_air(*d) && self.decks[*d].synced)
            .or_else(|| order().find(|d| self.on_air(*d)))
            .or_else(|| order().find(|d| !self.decks[m].playing && self.decks[*d].playing));
        if let Some(n) = next { self.lead_with(n); self.follow(n, now); self.gather(now); }
    }
    /// A new master: synced decks that are off its beat come over to it. (Those
    /// that were together with the old one usually are already.)
    fn gather(&mut self, now: f64) {
        for d in 0..DECKS {
            if d == self.leader() || !self.decks[d].synced || !self.decks[d].playing || self.by_hand[d] || self.jog[d].touched { continue; }
            let mut s = self.at(d, now);
            let before = s.pos;
            if self.align(d, &mut s) && (s.pos - before).abs() > 0.004 { self.commit(d, s, true, now); }
        }
    }
    fn lead_with(&mut self, d: usize) { if self.leader() != d { self.put(LEADER, d as f32 / 8.0); } }
    /// The deck that `d` syncs to: the leader, or else another playing or loaded deck.
    fn reference(&self, d: usize) -> Option<usize> {
        let ok = |o: &usize| *o != d && self.tracks[*o].is_some();
        let m = self.leader();
        let others = || (0..DECKS).filter(ok);
        Some(m).filter(ok).filter(|m| self.decks[*m].playing).or_else(|| others().find(|o| self.decks[*o].playing)).or_else(|| Some(m).filter(ok)).or_else(|| others().next())
    }
    /// A deck that starts or jumps with Sync on lands on the master's beat.
    fn align(&mut self, d: usize, s: &mut DeckState) -> bool {
        if !s.synced || !s.playing || d == self.leader() { return false; }
        let Some(o) = self.reference(d) else { return false };
        if !self.match_tempo(d, o, s) { return false; }
        let Some(x) = self.phase_shift(d, o, s) else { return false };
        s.pos += x;
        self.by_hand[d] = false;
        true
    }
    /// Keeps synced decks together where a beat grid is not perfectly even. Only
    /// the DJ who touched the deck last does this. An offset made by hand, with
    /// the wheel, stays.
    fn hold_sync(&mut self, now: f64) {
        let m = self.leader();
        for d in 0..DECKS {
            let s = self.decks[d];
            let ms = self.decks[m];
            let still = self.jog[d].touched || self.jog[d].bend != 0.0 || self.jog[m].touched || self.jog[m].bend != 0.0;
            if self.jog[d].touched || self.jog[d].bend != 0.0 { self.by_hand[d] = true; }
            if d == m || !s.synced || !s.playing || !ms.playing || still || s.peer != self.peer || now < s.t || now < ms.t { self.lock[d] = None; continue; }
            let (Some(g), Some(mg), Some(mb)) = (self.grid(d), self.grid(m), self.bpm(m, now)) else { continue };
            // Even grids never drift.
            if g.line.is_some() && mg.line.is_some() { continue; }
            let own = g.bpm_at(s.pos_at(now));
            // Half or double tempo: how many beats of this deck pass for one of the master's.
            let mut r = mb / own;
            let mut f = 1.0;
            while r > 1.42 { r /= 2.0; f /= 2.0; }
            while r < 0.71 { r *= 2.0; f *= 2.0; }
            let unit = f64::min(f, 1.0);
            let wrap = |x: f64| { let y = x.rem_euclid(unit); if y > unit / 2.0 { y - unit } else { y } };
            let off = wrap(mg.beat_at(ms.pos_at(now)) * f - g.beat_at(s.pos_at(now)));
            let want = match self.lock[d] {
                Some((w, a, b)) if (a, b) == (s.ver, ms.ver) => w,
                // Within 12 ms it was meant to be together, unless a hand was at it.
                _ => if !self.by_hand[d] && off.abs() * 60.0 / own < 0.012 { 0.0 } else { off },
            };
            let pull = (wrap(off - want) * 0.12).clamp(-0.005, 0.005);
            let rate = r * (1.0 + pull);
            if (rate - s.rate).abs() > 3e-5 {
                let mut n = self.at(d, now);
                (n.tempo, n.rate) = (r, rate);
                self.commit(d, n, false, now);
            }
            self.lock[d] = Some((want, self.decks[d].ver, ms.ver));
        }
    }
    /// How far deck `d` is off the beat of deck `o`, in seconds of track time.
    fn phase_shift(&self, d: usize, o: usize, s: &DeckState) -> Option<f64> {
        let os = &self.decks[o];
        if !os.playing { return None; }
        let (g, og) = (self.grid(d)?, self.grid(o)?);
        let me = g.beat_at(s.pos);
        let mut diff = (og.beat_at(os.pos_at(s.t)) - me).rem_euclid(1.0);
        if diff > 0.5 { diff -= 1.0; }
        Some(g.time_of(me + diff) - s.pos)
    }
    fn match_tempo(&mut self, d: usize, o: usize, s: &mut DeckState) -> bool {
        let (Some(g), Some(ob)) = (self.grid(d), self.bpm(o, s.t)) else { return false };
        let own = g.bpm_at(s.pos);
        let mut r = ob / own;
        while r > 1.42 { r /= 2.0; }
        while r < 0.71 { r *= 2.0; }
        if s.tempo != r { self.unpick(Action::Tempo(d)); }
        s.tempo = r;
        // Widen the fader's range if needed, or the fader could never catch this tempo.
        for x in [0.06, 0.10, 0.16, 1.0] { if s.range < x && (r - 1.0).abs() > s.range { s.range = x; } }
        if s.playing { s.rate = r; }
        true
    }
    /// The leader's tempo changed: every synced deck goes along.
    fn follow(&mut self, leader: usize, now: f64) {
        if leader != self.leader() { return; }
        for d in 0..DECKS {
            if d == leader || !self.decks[d].synced || self.jog[d].touched { continue; }
            // Same instant as the leader's change, so the beats never separate.
            let mut s = self.decks[d];
            // (Not in the past: a new leader may have started long ago.)
            let t = self.decks[leader].t.max(s.t).max(now);
            s.pos = s.pos_at(t);
            s.t = t;
            let before = s.tempo;
            if self.match_tempo(d, leader, &mut s) && s.tempo != before { self.commit(d, s, true, now); }
        }
    }
    fn put(&mut self, i: usize, v: f32) {
        let r = Reg { v: v.clamp(0.0, 1.0), ver: self.next_ver(), peer: self.peer };
        self.mix[i] = r;
        self.out.push(Out::Engine(EngineMsg::Mix(i, r.v)));
        if self.connected { self.out.push(Out::Net(Msg::Mix(i as u8, r))); }
    }

    pub fn input(&mut self, i: Input, now: f64) {
        match i {
            Input::Act(a, v) => {
                self.act(a, v, now);
                // Whatever stopped or started a deck: a resting deck leads nobody.
                if !self.decks[self.leader()].playing { self.hand_over(now); }
            }
            Input::Hw(a, v) => self.hw(a, v, now),
            Input::Seek(d, p) => {
                let mut s = self.at(d, now);
                let len = self.tracks[d].as_ref().map_or(0.0, |t| t.len_s());
                s.pos = p.clamp(-LEAD_IN, len);
                s.looping = None;
                self.quantized(d, &mut s, now);
                self.commit(d, s, true, now);
            }
            Input::Loaded(d, t) => {
                // Freshly loaded, it has your saved cues. In a session, those that both of
                // you have now stay.
                if !self.connected { self.hot.remove(&t.id); self.mem.remove(&t.id); }
                self.remember(t.clone());
                // The other DJ may still have it from before, with another grid.
                let g = Regrid { ver: self.next_ver(), peer: self.peer, grid: Slim::of(&t.meta.grid), base: t.meta.base.clone(), fresh: false };
                if self.connected { self.out.push(Out::Net(Msg::Grid { track: t.id, now: g.clone() })); }
                self.regrid(t.id, g);
                self.placed[d] = None;
                let mut s = DeckState { track: t.id, t: now + self.lead, range: self.decks[d].range, tempo: self.decks[d].tempo, ..Default::default() };
                (s.synced, s.quantize, s.keylock) = (self.decks[d].synced, self.decks[d].quantize, self.decks[d].keylock);
                s.cue = t.meta.memory.first().map_or(t.first_sound, |m| m.start);
                self.last_loop[d] = None;
                s.pos = s.cue;
                self.set_track(d, Some(t));
                self.jog[d] = Jog::default();
                self.by_hand[d] = false;
                self.loop_in[d] = None;
                self.begun[d] = false;
                if self.follows(d) { let m = self.leader(); self.match_tempo(d, m, &mut s); }
                self.commit(d, s, true, now);
            }
            Input::Fresh(t) => {
                // The sound on the decks stays; only what is known about it is new.
                let new = Regrid { ver: self.next_ver(), peer: self.peer, grid: Slim::of(&t.meta.grid), base: t.meta.base.clone(), fresh: true };
                let with = |o: &TrackRef| { let mut n = o.regrid(&new.grid, new.base.clone()); (n.meta.hot, n.meta.names, n.meta.memory) = (t.meta.hot, t.meta.names.clone(), t.meta.memory.clone()); std::sync::Arc::new(n) };
                for o in &mut self.cache { if o.id == t.id { *o = with(o); } }
                let on: Vec<usize> = (0..DECKS).filter(|d| self.tracks[*d].as_ref().map_or(false, |o| o.id == t.id)).collect();
                if on.is_empty() { return; }
                for d in &on { let n = self.tracks[*d].as_ref().map(with); self.set_track(*d, n); }
                self.hot.insert(t.id, t.meta.hot);
                if self.connected { self.out.push(Out::Net(Msg::Hot { track: t.id, cues: t.meta.hot })); }
                self.set_mem(t.id, t.meta.memory.clone());
                self.regrid(t.id, new.clone());
                if self.connected { self.out.push(Out::Net(Msg::Grid { track: t.id, now: new })); }
                for d in on { self.placed[d] = None; }
                self.regridded(t.id, now);
            }
            Input::Unload(d) => {
                if d >= DECKS || self.decks[d].track == 0 { return; }
                if self.decks[d].playing { return self.out.push(Out::Notice(format!("Deck {} is playing. Stop it before unloading its track.", d + 1))); }
                // What you set on the deck itself stays for the next track.
                let old = self.decks[d];
                let s = DeckState { t: now, range: old.range, tempo: old.tempo, synced: old.synced, quantize: old.quantize, keylock: old.keylock, ..Default::default() };
                self.set_track(d, None);
                (self.placed[d], self.last_loop[d], self.loop_in[d], self.hot_held[d]) = (None, None, None, None);
                (self.by_hand[d], self.begun[d], self.cue_held[d]) = (false, false, false);
                self.jog[d] = Jog::default();
                self.commit(d, s, true, now);
                self.hand_over(now);
            }
            Input::Double(d, from) => {
                if d == from || self.decks[d].playing { return; }
                let Some(t) = self.tracks[from].clone() else { return };
                // Same moment, same place, same speed, loop included; SYNC stays this deck's own.
                let mut s = DeckState { synced: self.decks[d].synced, ..self.at(from, now) };
                if s.playing { s.rate = s.tempo; }
                self.last_loop[d] = self.last_loop[from];
                self.set_track(d, Some(t));
                self.jog[d] = Jog::default();
                self.by_hand[d] = self.by_hand[from];
                self.loop_in[d] = None;
                self.begun[d] = false;
                if s.tempo != self.decks[d].tempo { self.unpick(Action::Tempo(d)); }
                self.commit(d, s, true, now);
            }
            Input::HotCues(d, track, hot) => if d < DECKS && self.tracks[d].as_ref().map_or(false, |t| t.id == track) { self.set_hot(d, hot); },
            Input::Grid(d, track, e) => if d < DECKS && self.decks[d].track == track { self.correct(d, e, now); },
            Input::Arrived(t) => {
                // Corrected while it was on its way.
                let t = match self.grids.get(&t.id) { Some(g) => std::sync::Arc::new(t.regrid(&g.grid, g.base.clone())), None => t };
                self.remember(t.clone());
                for d in 0..DECKS { if self.decks[d].track == t.id { self.set_track(d, Some(t.clone())); } }
            }
            Input::Remote(m) => self.remote(m, now),
            Input::Look(l) => if self.connected { self.out.push(Out::Net(Msg::Look(l))); },
            Input::Connected { host } => {
                self.connected = true;
                self.seen = Default::default();
                self.peer = if host { 1 } else { 2 };
                // What each of you did alone is older than anything in the session.
                for g in self.grids.values_mut() { (g.ver, g.peer) = (host as u64, host as u8); }
                if host {
                    for d in &mut self.decks { d.ver = d.ver.max(1); }
                    for m in &mut self.mix { m.ver = m.ver.max(1); }
                    self.lamport = self.lamport.max(1);
                    let m = Msg::Snapshot { decks: self.decks, mix: self.mix.to_vec() };
                    self.out.push(Out::Net(m));
                    for d in 0..DECKS {
                        if let Some(g) = self.grids.get(&self.decks[d].track) { self.out.push(Out::Net(Msg::Grid { track: self.decks[d].track, now: Regrid { fresh: false, ..g.clone() } })); }
                        if let Some(m) = self.mem.get(&self.decks[d].track) { self.out.push(Out::Net(Msg::Memory { track: self.decks[d].track, list: m.to_vec() })); }
                        if let Some(h) = self.hot.get(&self.decks[d].track) {
                            self.out.push(Out::Net(Msg::Hot { track: self.decks[d].track, cues: *h }));
                        }
                    }
                } else {
                    // The guest takes over the host's booth exactly as it is.
                    for d in &mut self.decks { d.ver = 0; d.peer = 0; }
                    for m in &mut self.mix { m.ver = 0; m.peer = 0; }
                    self.lamport = 0;
                }
            }
            Input::LoadFailed(_) => {}
            Input::Disconnected => {
                // Alone again: what the other DJ had in hand is yours to look after.
                for d in &mut self.decks { d.peer = self.peer; }
                self.connected = false; self.seen = Default::default(); }
        }
    }

    fn remember(&mut self, t: TrackRef) {
        self.mem.entry(t.id).or_insert_with(|| { let mut m = t.meta.memory.clone(); m.sort_by(|a, b| a.start.total_cmp(&b.start)); std::sync::Arc::new(m) });
        self.cache.retain(|x| x.id != t.id);
        self.cache.push(t);
        let used = self.decks.map(|d| d.track);
        while self.cache.len() > DECKS + 1 {
            let Some(i) = self.cache[..self.cache.len() - 1].iter().position(|x| !used.contains(&x.id)) else { break };
            self.cache.remove(i);
        }
    }
    fn set_track(&mut self, d: usize, t: Option<TrackRef>) {
        self.tracks[d] = t.clone();
        self.out.push(Out::Engine(EngineMsg::Track(d, t)));
    }

    fn remote(&mut self, m: Msg, now: f64) {
        match m {
            Msg::Deck(d, s) => {
                let d = d as usize;
                if d >= DECKS { return; }
                let (old, hot) = (self.decks[d], self.hot_of(d));
                self.accept_deck(d, s);
                if self.decks[d] == old { return; }
                let mut seen = std::mem::take(&mut self.seen);
                seen.change(d, &old, &self.decks[d], &hot, self.grid(d), self.follows(d), now);
                self.seen = seen;
            }
            Msg::Mix(i, r) => {
                let i = i as usize;
                if i >= MIX_COUNT { return; }
                let old = self.mix[i];
                self.accept_mix(i, r);
                if self.mix[i].v != old.v { self.seen.mix(i, self.mix[i].v, now); }
            }
            Msg::Look(mut l) => {
                for s in [&mut l.title, &mut l.artist] { *s = s.chars().filter(|c| !c.is_control()).take(200).collect(); }
                self.seen.look = std::sync::Arc::new(l);
            }
            Msg::Snapshot { decks, mix } => {
                for (d, s) in decks.into_iter().enumerate() {
                    self.accept_deck(d, s);
                }
                for (i, r) in mix.into_iter().enumerate().take(MIX_COUNT) {
                    self.accept_mix(i, r);
                }
            }
            Msg::Memory { track, list } => {
                if self.mem.len() < 10_000 && list.len() <= MEMS && list.iter().all(|m| m.start.is_finite() && m.name.len() < 1000 && m.end.map_or(true, |e| e.is_finite() && e > m.start)) { self.mem.insert(track, std::sync::Arc::new(list)); }
            }
            Msg::Grid { track, now: g } => {
                self.lamport = self.lamport.max(g.ver);
                let old = self.grids.get(&track).map_or((0, 0), |o| (o.ver, o.peer));
                if self.grids.len() < 10_000 && g.grid.is_sane() && g.base.as_ref().map_or(true, |b| b.is_sane()) && (g.ver, g.peer) > old { self.regrid(track, g); }
            }
            Msg::Hot { track, cues } => {
                if self.hot.len() < 10_000 && cues.iter().flatten().all(|c| c.start.is_finite() && c.end.map_or(true, |e| e.is_finite() && e > c.start)) { self.hot.insert(track, cues); }
            }
        }
    }
    /// Puts a beat grid in place wherever this track is.
    fn regrid(&mut self, track: u64, g: Regrid) {
        // Each deck keeps the sound it has, so that nothing is heard of it.
        let new = |t: &TrackRef| std::sync::Arc::new(t.regrid(&g.grid, g.base.clone()));
        for t in &mut self.cache { if t.id == track { *t = new(t); } }
        for d in 0..DECKS { if let Some(t) = self.tracks[d].as_ref().filter(|t| t.id == track).map(new) { self.set_track(d, Some(t)); } }
        if let Some(t) = self.cache.iter().find(|t| t.id == track).filter(|_| g.fresh) { self.out.push(Out::Fixed(t.clone())); }
        // Offsets kept by `hold_sync` were counted on the old grid.
        self.lock = [None; DECKS];
        self.grids.insert(track, g);
    }
    /// A correction by hand. Nothing the crowd hears jumps because of it: a synced
    /// deck only goes along while its fader is down, and else when Sync is pressed
    /// or it jumps to another place.
    fn correct(&mut self, d: usize, e: Edit, now: f64) {
        let Some(t) = self.tracks[d].clone() else { return };
        let here = self.decks[d].pos_at(now);
        let base = Some(t.meta.base.clone().unwrap_or_else(|| Slim::of(&t.meta.grid)));
        let (grid, base) = match &e {
            Edit::Reset => match &t.meta.base { Some(b) => (b.clone(), None), None => return },
            _ => match t.meta.grid.edited(&e, here, self.placed[d]) { Ok(g) => (g, base), Err(s) => return self.out.push(Out::Notice(s.into())) },
        };
        match &e {
            Edit::Beat | Edit::One => self.placed[d] = Some(here),
            Edit::Move(x) => if let Some(p) = &mut self.placed[d] { *p += x; },
            Edit::Half | Edit::Set(_) | Edit::Reset => self.placed[d] = None,
            _ => {}
        }
        let g = Regrid { ver: self.next_ver(), peer: self.peer, grid, base, fresh: true };
        if self.connected { self.out.push(Out::Net(Msg::Grid { track: t.id, now: g.clone() })); }
        self.regrid(t.id, g);
        self.regridded(t.id, now);
    }
    fn regridded(&mut self, track: u64, now: f64) {
        let m = self.leader();
        let led = self.decks[m].track == track;
        for x in 0..DECKS {
            if x == m || !self.decks[x].synced || !(led || self.decks[x].track == track) || self.jog[x].touched { continue; }
            if self.on_air(x) { self.by_hand[x] = true; continue; }
            let mut s = self.at(x, now);
            if s.playing { self.by_hand[x] = false; if self.align(x, &mut s) { self.commit(x, s, true, now); } }
            else if self.match_tempo(x, m, &mut s) { self.commit(x, s, true, now); }
        }
    }
    fn accept_deck(&mut self, d: usize, s: DeckState) {
        if d >= DECKS || !s.is_sane() { return; }
        self.lamport = self.lamport.max(s.ver);
        if (s.ver, s.peer) <= (self.decks[d].ver, self.decks[d].peer) { return; }
        if let (true, Some((o, t))) = (s.playing && !self.decks[d].playing, self.started) {
            // Both of you pressed Play in the same moment.
            if o != d && (s.t - t).abs() < 0.2 { self.started = None; for x in [o, d] { self.out.push(Out::Egg(x, Egg::HighFive)); } }
        }
        let new_track = s.track != self.decks[d].track;
        let tempo_moved = (s.tempo, s.range) != (self.decks[d].tempo, self.decks[d].range);
        self.decks[d] = s;
        self.jog[d] = Jog::default();
        // The other DJ took this deck: letting go of a held cue here must not stop it.
        self.cue_held[d] = false;
        self.hot_held[d] = None;
        if new_track {
            let t = self.cache.iter().find(|t| t.id == s.track).cloned();
            if t.is_none() && s.track != 0 { self.out.push(Out::NeedTrack(s.track)); }
            self.set_track(d, t);
        }
        if tempo_moved { self.unpick(Action::Tempo(d)); }
        self.out.push(Out::Engine(EngineMsg::Deck(d, s)));
    }
    fn accept_mix(&mut self, i: usize, r: Reg) {
        if i >= MIX_COUNT || !r.v.is_finite() { return; }
        self.lamport = self.lamport.max(r.ver);
        if (r.ver, r.peer) <= (self.mix[i].ver, self.mix[i].peer) { return; }
        self.mix[i] = Reg { v: r.v.clamp(0.0, 1.0), ..r };
        self.unpick(Action::Mix(i));
        self.out.push(Out::Engine(EngineMsg::Mix(i, self.mix[i].v)));
    }

    // --- Catching. Two DJs share one mixer but each has their own knobs, and a
    // knob cannot move by itself. So whenever someone else changes a value,
    // your knob lets go of it, and takes hold again once you turn it through
    // the value the crowd currently hears. Nothing ever jumps.
    fn unpick(&mut self, a: Action) {
        if let Action::Tempo(d) = a { self.beyond[d] = None; }
        self.pick.entry(pick_key(a)).or_insert(Pick { last: None, engaged: false }).engaged = false;
    }
    fn value_of(&self, a: Action) -> f64 {
        match a {
            Action::Tempo(d) => (self.decks[d].tempo - 1.0) / self.decks[d].range,
            Action::Mix(i) => self.mix[i].v as f64,
            Action::CueMix => self.local.cue_mix as f64,
            Action::Phones => self.local.phones as f64,
            _ => self.local.master as f64,
        }
    }
    fn hw(&mut self, a: Action, v: f64, now: f64) {
        // Your own headphones and master level: nobody else moves them, so nothing to catch.
        if let Action::CueMix | Action::Phones | Action::Master = a { self.pick.remove(&pick_key(a)); return self.set(a, v, now); }
        if let Action::Tempo(d) = a {
            if self.follows(d) { self.pick.insert(pick_key(a), Pick { last: Some(v), engaged: false }); return; }
        }
        let cur = self.value_of(a);
        let near = if matches!(a, Action::Tempo(_)) { 0.01 } else { 0.02 };
        let p = self.pick.entry(pick_key(a)).or_insert(Pick { last: None, engaged: true });
        // Compare with the last position too: a fast sweep may skip right past the value.
        let crossed = p.last.map_or(false, |l| (l - cur) * (v - cur) <= 0.0);
        p.last = Some(v);
        let waited = !p.engaged;
        // Sometimes the tempo lies outside the range, after choosing a smaller one. The
        // slider can't get there, so its end on that side is where it catches.
        let mut beyond = false;
        if !p.engaged {
            if crossed || (v - cur).abs() < near { p.engaged = true; }
            else if matches!(a, Action::Tempo(_)) && cur.abs() > 1.0 && v * cur.signum() >= EDGE { p.engaged = true; beyond = true; }
        }
        let engaged = p.engaged;
        if let Action::Tempo(d) = a {
            // Every new catch starts afresh, however an earlier one ended.
            if waited { self.beyond[d] = beyond.then_some(self.decks[d].tempo); }
        }
        let moved = (v - *self.still.entry(pick_key(a)).or_insert(v)).abs() > 0.012;
        if moved || !waited { self.still.insert(pick_key(a), v); }
        if waited {
            let part = |x: f64| if let Action::Tempo(_) = a { (x + 1.0) / 2.0 } else { x };
            // Caught without anyone noticing that it had to be: nothing to say.
            if !p.engaged && moved || self.miss.map_or(false, |m| m.what == a && now - m.t < 1.5) { self.miss = Some(Miss { what: a, own: part(v), goal: part(cur).clamp(0.0, 1.0), t: now, caught: engaged }); }
        }
        if !engaged { return; }
        // Held at the end, and from there without a jump over to what the slider says.
        if let Action::Tempo(d) = a {
            if let Some(held) = self.beyond[d] {
                let way = (EDGE - v * (held - 1.0).signum()) / EASE;
                if way < 1.0 {
                    let own = 1.0 + v.clamp(-1.0, 1.0) * self.decks[d].range;
                    return self.set_tempo(d, held + (own - held) * way.max(0.0), now);
                }
                self.beyond[d] = None;
            }
        }
        self.set(a, v, now);
    }
    /// Where the physical control stands, if it is still waiting to catch.
    pub fn ghost(&self, a: Action) -> Option<f64> { self.pick.get(&pick_key(a)).filter(|p| !p.engaged).and_then(|p| p.last) }

    /// A synced deck takes its tempo from the master; its own fader rests.
    fn follows(&self, d: usize) -> bool { self.decks[d].synced && self.leader() != d && self.tracks[self.leader()].is_some() }

    fn set_tempo(&mut self, d: usize, tempo: f64, now: f64) {
        let mut s = self.at(d, now);
        s.tempo = tempo;
        if s.playing && !self.jog[d].touched { s.rate = s.tempo; }
        self.commit(d, s, false, now);
        self.follow(d, now);
    }
    fn set(&mut self, a: Action, v: f64, now: f64) {
        match a {
            Action::Tempo(d) => {
                if !self.follows(d) { self.set_tempo(d, 1.0 + v.clamp(-1.0, 1.0) * self.decks[d].range, now); }
            }
            Action::Mix(i) => if i < MIX_COUNT {
                self.put(i, v as f32);
                if i < XFADER && i % 6 == Param::Fader as usize { self.hand_over(now); }
            },
            Action::CueMix | Action::Phones | Action::Master => {
                let v = v.clamp(0.0, 1.0) as f32;
                match a { Action::CueMix => self.local.cue_mix = v, Action::Phones => self.local.phones = v, _ => self.local.master = v }
                self.out.push(Out::Engine(EngineMsg::Local(self.local)));
            }
            _ => {}
        }
    }

    /// While playing with quantize on, shift a jump so the beat carries on.
    fn quantized(&mut self, d: usize, s: &mut DeckState, _now: f64) {
        if !s.quantize || !s.playing || self.jog[d].touched { return; }
        if self.align(d, s) { return; }
        let Some(g) = self.grid(d) else { return };
        let old = g.beat_at(self.decks[d].pos_at(s.t));
        let new = g.beat_at(s.pos);
        let mut diff = (old - new).rem_euclid(1.0);
        if diff > 0.5 { diff -= 1.0; }
        s.pos = g.time_of(new + diff);
    }

    fn act(&mut self, a: Action, v: f64, now: f64) {
        let down = v > 0.0;
        match a {
            Action::Tempo(_) | Action::Mix(_) | Action::CueMix | Action::Phones | Action::Master => {
                self.unpick(a);
                return self.set(a, v, now);
            }
            Action::Pfl(d) => {
                if down && d < DECKS { self.local.pfl[d] = !self.local.pfl[d]; self.out.push(Out::Engine(EngineMsg::Local(self.local))); }
                return;
            }
            Action::MasterCue => {
                if down { self.local.master_cue = !self.local.master_cue; self.out.push(Out::Engine(EngineMsg::Local(self.local))); }
                return;
            }
            // These belong to the deck, whatever is loaded.
            Action::Quantize(d) | Action::KeyLock(d) => {
                if !down || d >= DECKS { return; }
                let mut s = self.at(d, now);
                if let Action::Quantize(_) = a { s.quantize = !s.quantize; } else { s.keylock = !s.keylock; }
                return self.commit(d, s, true, now);
            }
            Action::TempoRange(d) => {
                if !down || d >= DECKS { return; }
                let mut s = self.at(d, now);
                s.range = match s.range { r if r < 0.07 => 0.10, r if r < 0.11 => 0.16, r if r < 0.17 => 1.0, _ => 0.06 };
                self.unpick(Action::Tempo(d));
                return self.commit(d, s, true, now);
            }
            Action::ColorFx(k) => { if down && k < 6 { let is = pick(self.mix[CFX].v, 8.0); self.put(CFX, if is == k as usize { fx::NONE } else { k as usize } as f32 / 8.0); } return; }
            Action::ColorState(k) => {
                let is = pick(self.mix[CFX].v, 8.0);
                if down && k < 6 && is != k as usize { self.put(CFX, k as f32 / 8.0); }
                if !down && is == k as usize { self.put(CFX, fx::NONE as f32 / 8.0); }
                return;
            }
            Action::FxType(k) => { if down { self.put(FX_TYPE, (k as usize).min(fx::NAMES.len() - 1) as f32 / 16.0); } return; }
            Action::FxNext(n) => { if down { let k = pick(self.mix[FX_TYPE].v, 16.0) as i32 + n as i32; self.put(FX_TYPE, k.rem_euclid(fx::NAMES.len() as i32) as f32 / 16.0); } return; }
            Action::FxCh(c) => { if down { self.put(FX_CH, c.min(7) as f32 / 8.0); } return; }
            // The DDJ-FLX10 reports its own switch; some units report the press as well.
            Action::FxOn => { if down && now - self.fx_state > 0.15 { let on = self.mix[FX_ON].v > 0.5; self.put(FX_ON, !on as u8 as f32); } return; }
            Action::FxState => { self.fx_state = now; if (self.mix[FX_ON].v > 0.5) != down { self.put(FX_ON, down as u8 as f32); } return; }
            Action::FxBeat(n) => {
                if down {
                    let k = pick(self.mix[FX_TYPE].v, 16.0).min(fx::NAMES.len() - 1);
                    let i = (pick(self.mix[FX_BEAT + k].v, 32.0) as i32 + n as i32).clamp(0, fx::beats(k).len() as i32 - 1);
                    self.put(FX_BEAT + k, i as f32 / 32.0);
                }
                return;
            }
            Action::Browse => return self.out.push(Out::Browse(v as i32)),
            Action::Nothing => return,
            Action::BrowseStep(n) => { if down { self.out.push(Out::Browse(n as i32)); } return; }
            Action::Preview | Action::PreviewSkip => { if down { self.out.push(Out::Preview(a == Action::PreviewSkip)); } return; }
            Action::Zoom => return self.out.push(Out::Zoom(v as i32)),
            Action::Enter | Action::Back | Action::View => {
                if down { self.out.push(match a { Action::Enter => Out::Enter, Action::Back => Out::Back, _ => Out::View }); }
                return;
            }
            Action::Assign(d, side) => { if down && d < DECKS { self.put(ASSIGN + d, side); } return; }
            Action::Layer(d) => {
                if down && d < DECKS {
                    // Two decks share one physical fader and wheel. The fader stands wherever
                    // the previous deck left it, so it has to catch this deck's tempo first.
                    let before = d ^ 2;
                    self.out.push(Out::Layer(d));
                    if std::mem::replace(&mut self.front[d % 2], d) == d { return; }
                    let last = self.pick.get(&pick_key(Action::Tempo(before))).and_then(|p| p.last);
                    let near = last.map_or(false, |l| (l - self.value_of(Action::Tempo(d))).abs() < 0.01);
                    self.pick.insert(pick_key(Action::Tempo(d)), Pick { last, engaged: near });
                    self.beyond[d] = None;
                    if self.jog[before].touched { self.act(Action::JogTouch(before), 0.0, now); }
                }
                return;
            }
            Action::LoadSelected(d) => {
                if down && d < DECKS { self.out.push(Out::LoadSelected(d)); }
                return;
            }
            _ => {}
        }
        let d = match a {
            Action::Play(d) | Action::Cue(d) | Action::HotCue(d, _) | Action::ClearHotCue(d, _) | Action::Sync(d) | Action::LoopIn(d) | Action::LoopOut(d)
            | Action::LoopExit(d) | Action::LoopToggle(d) | Action::LoopScale(d, _) | Action::BeatLoop(d, _) | Action::BeatJump(d, _) | Action::TempoReset(d) | Action::Leader(d) | Action::JogTouch(d) | Action::KeyShift(d, _) | Action::KeyStep(d, _) | Action::KeySync(d) | Action::LoopInHalf(d) | Action::LoopOutDouble(d) | Action::Reloop(d) | Action::MemCall(d, _) | Action::ToStart(d) | Action::MemSet(d) | Action::MemDelete(d) | Action::CallOrScale(d, _)
            | Action::JogScratch(d) | Action::JogBend(d) | Action::JogSearch(d) | Action::ReloopExit(d) | Action::TopSpeed(d) | Action::RingSpeed(d) | Action::Search(d, _) | Action::Needle(d) => d,
            _ => return,
        };
        if d >= DECKS || self.decks[d].track == 0 { return; }
        if let Action::LoopToggle(_) = a {
            let next = if self.decks[d].looping.is_some() { Action::LoopExit(d) } else { Action::BeatLoop(d, self.auto_loop) };
            return self.act(next, v, now);
        }
        let looping = self.decks[d].looping.is_some();
        match a {
            Action::ReloopExit(_) => return self.act(if looping || self.begun[d] { Action::LoopExit(d) } else { Action::Reloop(d) }, v, now),
            Action::LoopInHalf(_) => return self.act(if looping { Action::LoopScale(d, 0.5) } else { Action::LoopIn(d) }, v, now),
            Action::LoopOutDouble(_) => return self.act(if looping { Action::LoopScale(d, 2.0) } else { Action::LoopOut(d) }, v, now),
            Action::CallOrScale(_, n) => return self.act(if looping { Action::LoopScale(d, if n < 0 { 0.5 } else { 2.0 }) } else { Action::MemCall(d, n) }, v, now),
            _ => {}
        }
        if let Action::ToStart(_) = a {
            if down { self.input(Input::Seek(d, 0.0), now); }
            return;
        }
        let mut s = self.at(d, now);
        match a {
            Action::Play(_) => {
                if !down { return; }
                if self.cue_held[d] || self.hot_held[d].is_some() {
                    // Play while previewing a cue: keep running after release.
                    self.cue_held[d] = false;
                    self.hot_held[d] = None;
                    if s.playing {
                        // It runs on from here, so now it has to be on the beat.
                        if self.align(d, &mut s) { self.commit(d, s, true, now); }
                        return;
                    }
                }
                s.playing = !s.playing;
                s.rate = if s.playing { s.tempo } else { 0.0 };
                match self.reference(d) {
                    Some(o) if s.playing && s.synced => {
                        self.match_tempo(d, o, &mut s);
                        if let Some(x) = self.phase_shift(d, o, &s) { s.pos += x; }
                    }
                    _ => {}
                }
                self.jog[d].bend = 0.0;
                self.commit(d, s, true, now);
                if s.playing { self.started = Some((d, now)); }
                // The first deck to run is the master.
                if s.playing && !self.decks[self.leader()].playing { self.lead_with(d); self.follow(d, now); } else if !s.playing { self.hand_over(now); }
            }
            Action::Leader(_) => if down { self.lead_with(d); self.follow(d, now); self.gather(now); },
            Action::Cue(_) => {
                if down {
                    if s.playing {
                        s.playing = false; s.rate = 0.0; s.pos = s.cue; s.looping = None;
                    } else if (s.pos - s.cue).abs() < 0.002 {
                        s.playing = true; s.rate = s.tempo;
                        self.cue_held[d] = true;
                    } else {
                        if s.quantize { if let Some(g) = self.grid(d) { s.pos = g.time_of(g.beat_at(s.pos).round()); } }
                        s.cue = s.pos;
                    }
                    self.commit(d, s, true, now);
                } else if std::mem::take(&mut self.cue_held[d]) {
                    s.playing = false; s.rate = 0.0; s.pos = s.cue;
                    self.commit(d, s, true, now);
                }
            }
            Action::HotCue(_, i) => {
                if self.tracks[d].is_none() { return; }
                if i >= HOTS { return; }
                let mut hot = self.hot_of(d);
                if !down {
                    if self.hot_held[d] == Some(i) {
                        self.hot_held[d] = None;
                        if let Some(h) = hot[i] { s.playing = false; s.rate = 0.0; s.pos = h.start; self.commit(d, s, true, now); }
                    }
                    return;
                }
                match hot[i] {
                    Some(h) => {
                        s.looping = h.end.map(|e| (h.start, e));
                        s.pos = h.start;
                        // As in rekordbox, CUE returns to the hot cue called last.
                        s.cue = h.start;
                        if s.playing { if h.end.is_none() { self.quantized(d, &mut s, now); } else if s.quantize { self.align(d, &mut s); } } else {
                            s.playing = true; s.rate = s.tempo;
                            if s.quantize { self.align(d, &mut s); }
                            if self.gate { self.hot_held[d] = Some(i); }
                        }
                        self.commit(d, s, true, now);
                    }
                    None => {
                        let mut p = s.pos;
                        if s.quantize { if let Some(g) = self.grid(d) { p = g.time_of(g.beat_at(p).round()); } }
                        const C: [[u8; 3]; 8] = [[40, 226, 20], [48, 90, 255], [255, 140, 0], [255, 18, 123], [0, 224, 255], [180, 50, 255], [195, 175, 4], [224, 40, 35]];
                        hot[i] = Some(HotCue { start: p, end: None, rgb: C[i % 8], spot: None });
                        self.set_hot(d, hot);
                    }
                }
            }
            Action::ClearHotCue(_, i) => {
                if !down || i >= HOTS { return; }
                let mut hot = self.hot_of(d);
                hot[i] = None;
                self.set_hot(d, hot);
            }
            Action::Sync(_) => {
                if !down { return; }
                let t = &mut self.taps[d];
                *t = (now, if now - t.0 < 0.6 { t.1 + 1 } else { 1 });
                if t.1 == 3 { t.1 = 0; self.out.push(Out::Egg(d, Egg::Wink)); }
                // Sync only ever changes by this button. Who the others follow is up to the master.
                s.synced = !s.synced;
                self.unpick(Action::Tempo(d));
                self.by_hand[d] = false;
                if s.synced && d != self.leader() {
                    if self.grid(d).is_none() { self.out.push(Out::Notice("This track has no beat grid, so it can't sync. Give it one under GRID on its deck.".into())); }
                    if let Some(o) = self.reference(d) {
                        if self.match_tempo(d, o, &mut s) && s.playing { if let Some(x) = self.phase_shift(d, o, &s) { s.pos += x; } }
                    }
                }
                self.commit(d, s, true, now);
            }
            Action::LoopIn(_) => {
                if !down { return; }
                let p = self.snap(d, s.pos);
                self.loop_in[d] = Some(p);
                self.begun[d] = true;
            }
            Action::LoopOut(_) => {
                if !down { return; }
                if let Some(a) = self.loop_in[d] {
                    let b = self.snap(d, s.pos);
                    if b - a > 0.02 { self.start_loop(d, s, a, b, now); }
                }
            }
            Action::LoopExit(_) => {
                // Before OUT, this calls the loop off.
                if down { self.begun[d] = false; }
                if down && s.looping.is_some() { s.looping = None; self.commit(d, s, true, now); }
            }
            Action::BeatLoop(_, n) => {
                if !down { return; }
                let Some(g) = self.grid(d) else { return self.out.push(Out::Notice("Beat loops need a beat grid. Give the track one under GRID on its deck.".into())) };
                let b0 = g.beat_at(s.pos);
                let q = (n as f64).min(1.0);
                let a = if s.quantize { (b0 / q).floor() * q } else { b0 };
                let (ta, tb) = (g.time_of(a), g.time_of(a + n as f64));
                if let Some((x, y)) = s.looping {
                    // Same length again: exit. Other length: resize from the same start.
                    if (g.beat_at(y) - g.beat_at(x) - n as f64).abs() < 0.02 { s.looping = None; return self.commit(d, s, true, now); }
                    let y2 = g.time_of(g.beat_at(x) + n as f64);
                    return self.start_loop(d, s, x, y2, now);
                }
                self.start_loop(d, s, ta, tb, now);
            }
            Action::LoopScale(_, k) => {
                if !down { return; }
                if let Some((a, b)) = s.looping {
                    let len = (b - a) * k as f64;
                    if (0.015..120.0).contains(&len) { self.start_loop(d, s, a, a + len, now); }
                }
            }
            Action::BeatJump(_, n) => {
                if !down { return; }
                let p = match self.grid(d) { Some(g) => g.time_of(g.beat_at(s.pos) + n as f64), None => s.pos + n as f64 * 0.5 };
                let from = s.pos;
                s.pos = p.max(-LEAD_IN);
                let shift = s.pos - from;
                s.looping = s.looping.map(|(a, b)| (a + shift, b + shift));
                self.commit(d, s, true, now);
            }
            Action::KeyShift(_, n) => if down { s.key = n.clamp(-12, 12); self.commit(d, s, true, now); },
            Action::Reloop(_) => if let (true, false, Some((a, b))) = (down, looping, self.last_loop[d]) {
                s.pos = a;
                self.start_loop(d, s, a, b, now);
            },
            Action::MemCall(_, n) => {
                if !down || self.mem_lock && s.playing { return; }
                let list = self.mem_of(d);
                let m = if n > 0 { list.iter().find(|m| m.start > s.pos + 0.01) } else { list.iter().rev().find(|m| m.start < s.pos - 0.01) };
                let Some(m) = m else {
                    if list.is_empty() { self.out.push(Out::Notice("This track has no memory cues.".into())); }
                    return;
                };
                // As on Pioneer's players: go there and wait.
                (s.pos, s.cue, s.playing, s.rate) = (m.start, m.start, false, 0.0);
                s.looping = m.end.map(|e| (m.start, e));
                self.hot_held[d] = None; self.cue_held[d] = false;
                self.commit(d, s, true, now);
                self.hand_over(now);
            }
            Action::MemSet(_) => {
                if !down { return; }
                let (start, end) = match s.looping { Some((a, b)) => (a, Some(b)), None => (if s.playing { s.cue } else { s.pos }, None) };
                let mut list = self.mem_of(d).to_vec();
                if list.iter().any(|m| (m.start - start).abs() < 0.005 && m.end.is_some() == end.is_some()) || list.len() >= MEMS { return; }
                list.push(Mem { start, end, name: String::new() });
                self.set_mem(s.track, list);
                self.keep_cues(d);
            }
            Action::MemDelete(_) => {
                if !down { return; }
                let mut list = self.mem_of(d).to_vec();
                let near = |p: f64| list.iter().position(|m| (m.start - p).abs() < 0.02);
                match near(s.pos).or_else(|| near(s.cue)) {
                    Some(i) => { list.remove(i); self.set_mem(s.track, list); self.keep_cues(d); }
                    None => self.out.push(Out::Notice("Call up a memory cue first, then delete it.".into())),
                }
            }
            Action::KeyStep(_, n) => if down { s.key = (s.key + n).clamp(-12, 12); self.commit(d, s, true, now); },
            Action::KeySync(_) => {
                if !down { return; }
                if s.key != 0 { s.key = 0; return self.commit(d, s, true, now); }
                let key = |x: usize| self.tracks[x].as_ref().map(|t| crate::midi::key_number(&t.meta.key) as i32).filter(|n| *n > 0);
                let Some(m) = self.reference(d) else { return };
                let (Some(a), Some(b)) = (key(d), key(m)) else { return self.out.push(Out::Notice("Key Sync needs the key of both tracks. Analyse them in rekordbox first.".into())) };
                // Relative major and minor share a number pair; neighbours on the circle of fifths fit too.
                let fits = |n: i32| match ((a - 1) / 2 + n - (b - 1) / 2 - self.decks[m].key as i32).rem_euclid(12) { 0 => true, 5 | 7 => (a - b) % 2 == 0, _ => false };
                let n = (0..=6).flat_map(|n| [n, -n]).find(|n| fits(*n)).unwrap_or(0);
                if n == 0 { return self.out.push(Out::Notice("The keys already go together.".into())); }
                (s.key, s.keylock) = (n as i8, true);
                self.commit(d, s, true, now);
            }
            Action::TempoReset(_) => {
                if !down || self.follows(d) { return; }
                s.tempo = 1.0;
                if s.playing { s.rate = 1.0; }
                self.unpick(Action::Tempo(d));
                self.commit(d, s, true, now);
                self.follow(d, now);
            }
            Action::JogTouch(_) => {
                if down && self.jog[d].spin { self.jog[d].spin = false; return; }
                if down == self.jog[d].touched || !down && self.jog[d].spin { return; }
                // Thrown: a back spin goes on by itself, as on a record.
                let w = self.jog[d].speed_at(now);
                if !down && s.playing && !(-0.7..=2.5).contains(&w) { self.jog[d].spin = true; return; }
                self.jog[d].touched = down;
                self.jog[d].bend = 0.0;
                self.jog[d].target = s.pos;
                s.rate = if !down && s.playing { s.tempo } else { 0.0 };
                self.commit(d, s, true, now);
            }
            Action::JogScratch(_) | Action::JogBend(_) if self.jog[d].spin => {
                self.jog[d].turned(v, now);
                self.jog[d].target += v / TICKS_PER_REV * SEC_PER_REV;
                self.scratch(d, now);
            }
            Action::JogScratch(_) => {
                self.jog[d].turned(v, now);
                if self.jog[d].touched {
                    self.jog[d].target += v / TICKS_PER_REV * SEC_PER_REV;
                    self.scratch(d, now);
                } else { self.bend(d, v, now); }
            }
            Action::JogBend(_) => self.bend(d, v, now),
            Action::TopSpeed(_) => self.jog[d].told[0] = (v, now),
            Action::RingSpeed(_) => self.jog[d].told[1] = (v, now),
            Action::Search(_, n) => self.jog[d].search = if down { n } else { 0 },
            Action::Needle(_) => if !s.playing && v > 0.0 {
                let len = self.tracks[d].as_ref().map_or(0.0, |t| t.len_s());
                self.input(Input::Seek(d, v.min(1.0) * len), now);
            },
            Action::JogSearch(_) => {
                s.pos = (s.pos + v * 0.05).max(-LEAD_IN);
                self.commit(d, s, false, now);
            }
            _ => {}
        }
    }
    fn snap(&self, d: usize, p: f64) -> f64 {
        match self.grid(d) { Some(g) if self.decks[d].quantize => g.time_of(g.beat_at(p).round()), _ => p }
    }
    /// Where a loop begins that has no end yet.
    pub fn loop_from(&self, d: usize) -> Option<f64> { self.loop_in[d].filter(|_| self.begun[d] && self.decks[d].looping.is_none()) }
    fn start_loop(&mut self, d: usize, mut s: DeckState, a: f64, b: f64, now: f64) {
        if s.pos >= b { s.pos = a + (s.pos - a) % (b - a); }
        s.looping = Some((a, b));
        self.begun[d] = false;
        self.last_loop[d] = Some((a, b));
        self.commit(d, s, true, now);
    }
    fn bend(&mut self, d: usize, ticks: f64, now: f64) {
        if !self.decks[d].playing {
            // Stopped: the ring moves the playhead in fine steps.
            let mut s = self.at(d, now);
            s.pos = (s.pos + ticks * 0.0025).max(-LEAD_IN);
            return self.commit(d, s, false, now);
        }
        // One full turn shifts the beat by about 20 ms, spread out softly.
        self.jog[d].bend = (self.jog[d].bend + ticks * 0.0003 * self.ring).clamp(-0.10, 0.10);
        let mut s = self.at(d, now);
        s.rate = s.tempo + self.jog[d].bend;
        self.commit(d, s, false, now);
    }
    fn scratch(&mut self, d: usize, now: f64) {
        let mut s = self.at(d, now);
        let r = (self.jog[d].target - s.pos) / SCRATCH_TAU;
        s.rate = if r.abs() < 0.01 { 0.0 } else { r.clamp(-16.0, 16.0) };
        s.looping = None;
        self.publish(d, s, false, now);
    }

    /// Call every few milliseconds: jog wheels settle and pending states go out.
    pub fn tick(&mut self, now: f64) {
        if (now - self.held_at).abs() > 0.1 { self.held_at = now; self.hold_sync(now); }
        let dt = (now - self.ticked).clamp(0.0, 0.05);
        self.ticked = now;
        for d in 0..DECKS {
            // A player's wheel: turned on by its speed. It repeats itself while it
            // moves, so an old number means that the last "stop" was lost.
            let [top, ring] = self.jog[d].told.map(|(v, t)| if now - t < 0.3 { v } else { 0.0 });
            if self.jog[d].touched || self.jog[d].spin { let v = if top != 0.0 { top } else if self.jog[d].spin { ring } else { 0.0 }; if v != 0.0 { self.act(Action::JogScratch(d), ticks(v * dt), now); } }
            else if ring != 0.0 { self.act(Action::JogBend(d), ticks(ring * dt), now); }
            if self.jog[d].search != 0 && self.decks[d].track != 0 {
                let mut s = self.at(d, now);
                s.pos = (s.pos + self.jog[d].search as f64 * dt * SEARCH).max(-LEAD_IN);
                s.looping = None;
                self.commit(d, s, false, now);
            }
            if self.jog[d].spin && (-0.35..=1.3).contains(&self.jog[d].speed_at(now)) {
                // Slow enough: the motor takes over again.
                self.jog[d].spin = false;
                self.act(Action::JogTouch(d), 0.0, now);
            }
            if self.jog[d].touched {
                let s = &self.decks[d];
                if (s.rate != 0.0 || (self.jog[d].target - s.pos).abs() > 2e-4) && now >= s.t { self.scratch(d, now); }
            } else if self.jog[d].bend != 0.0 && now >= self.decks[d].t {
                let passed = (now + self.lead - self.decks[d].t).clamp(0.0, 0.1);
                let mut b = self.jog[d].bend * (-passed / 0.080).exp();
                if b.abs() < 0.0002 { b = 0.0; }
                self.jog[d].bend = b;
                let mut s = self.at(d, now);
                s.rate = s.tempo + b;
                self.commit(d, s, b == 0.0, now);
            }
            if self.jog[d].dirty && now - self.jog[d].sent >= NET_MIN {
                self.jog[d].dirty = false;
                self.jog[d].sent = now;
                self.out.push(Out::Net(Msg::Deck(d as u8, self.decks[d])));
            }
        }
    }
}
