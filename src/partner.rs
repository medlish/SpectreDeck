//! What the other DJ is doing: worked out from the changes that arrive, plus
//! the few things that are not part of the shared booth (what they browse and
//! which decks they have in their headphones).
use crate::model::*;
use serde::{Deserialize, Serialize};

/// Sent along by the other side, for display only.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Look { pub title: String, pub artist: String, pub pfl: [bool; DECKS], /** Their own colour; all zero if they chose none. */ pub color: [u8; 3] }

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum What {
    /// A mixer control and its value.
    Unload, Mix(usize, f32),
    Load, Play, Pause, Cue, HotCue(usize), Jump, /** Speed of the platter under their hand. */ Platter(f32), /** Faster or slower by this much. */ Nudge(f32), Tempo(f64),
    Loop(Option<f32>), Sync(bool), Quantize(bool), MasterTempo(bool), Key(i8), CuePoint,
}
impl What {
    /// Moves of the same control are one entry that keeps changing.
    fn same(self, o: What) -> bool { match (self, o) { (What::Mix(a, _), What::Mix(b, _)) => a == b, _ => std::mem::discriminant(&self) == std::mem::discriminant(&o) } }
}

#[derive(Clone, Copy, Debug)]
pub struct Did { pub t: f64, /** When it began, to start a movement on screen. */ pub since: f64, pub deck: Option<usize>, pub what: What }
/// Seconds an entry stays "now".
pub const NOW: f64 = 4.0;

#[derive(Clone)]
pub struct Seen {
    /// When each control was last moved by them: the mixer, then the tempo faders.
    pub moved: [f64; MIX_COUNT + DECKS],
    /// When they last did something to each deck.
    pub deck: [f64; DECKS],
    /// The latest first.
    pub last: Vec<Did>,
    pub look: std::sync::Arc<Look>,
}
impl Default for Seen { fn default() -> Self { Self { moved: [f64::NEG_INFINITY; MIX_COUNT + DECKS], deck: [f64::NEG_INFINITY; DECKS], last: vec![], look: Default::default() } } }

impl Seen {
    pub fn add(&mut self, deck: Option<usize>, what: What, t: f64) {
        match (what, deck) {
            (What::Mix(i, _), _) => self.moved[i] = t,
            (What::Tempo(_), Some(d)) => self.moved[MIX_COUNT + d] = t,
            (_, Some(d)) => self.deck[d] = t,
            _ => {}
        }
        if let Some(l) = self.last.iter_mut().find(|l| l.deck == deck && l.what.same(what) && t - l.t < NOW) { if t - l.t > 0.6 { l.since = t; } (l.t, l.what) = (t, what); return; }
        self.last.insert(0, Did { t, since: t, deck, what });
        self.last.truncate(8);
    }
    /// Where they have put a mixer control.
    pub fn value(&self, i: usize) -> Option<f32> { self.last.iter().find_map(|l| match l.what { What::Mix(k, v) if k == i => Some(v), _ => None }) }
    /// The latest thing they did to a deck.
    pub fn on(&self, d: usize) -> Option<&Did> { self.last.iter().filter(|l| l.deck == Some(d)).max_by(|a, b| a.t.total_cmp(&b.t)) }
    pub fn mix(&mut self, i: usize, v: f32, now: f64) {
        // The master also moves on by itself, so it is no sign of a hand.
        if i == LEADER { return; }
        self.add((i < XFADER).then_some(i / 6).or((ASSIGN..LEADER).contains(&i).then(|| i - ASSIGN)), What::Mix(i, v), now);
    }
    /// Names the difference between two states of a deck. `follows`: its tempo
    /// is set by the master, not by hand.
    pub fn change(&mut self, d: usize, old: &DeckState, new: &DeckState, hot: &[Option<HotCue>; HOTS], grid: Option<&Grid>, follows: bool, now: f64) {
        let jumped = (new.pos - old.pos_at(new.t)).abs() > 0.03;
        // With quantize on, a jump keeps its place within the beat, so it lands up to
        // half a beat beside the cue.
        let near = grid.filter(|g| new.quantize && !g.is_empty()).map_or(0.03, |g| 31.0 / g.bpm_at(new.pos));
        let pad = || hot.iter().enumerate().filter_map(|(i, h)| h.map(|h| (i, (h.start - new.pos).abs()))).filter(|x| x.1 < near).min_by(|a, b| a.1.total_cmp(&b.1)).map(|x| x.0);
        let off = (new.rate - new.tempo).abs();
        let what = if new.track != old.track { if new.track == 0 { What::Unload } else { What::Load } }
            else if new.playing && !old.playing { match pad() { Some(i) if jumped => What::HotCue(i), _ => What::Play } }
            else if old.playing && !new.playing { if jumped && (new.pos - new.cue).abs() < 0.03 { What::Cue } else { What::Pause } }
            else if new.looping != old.looping { What::Loop(new.looping.map(|(a, b)| grid.map_or(0.0, |g| (g.beat_at(b) - g.beat_at(a)) as f32))) }
            else if if new.playing { off > 0.3 } else { new.rate != 0.0 } { What::Platter(new.rate as f32) }
            else if jumped { match pad() { Some(i) => What::HotCue(i), None => What::Jump } }
            else if new.synced != old.synced { What::Sync(new.synced) }
            else if (new.tempo, new.range) != (old.tempo, old.range) { if follows { return; } What::Tempo(new.tempo) }
            else if follows && off < 0.0055 && (new.rate - old.rate).abs() < 0.006 { return }
            else if new.playing && off > 1e-6 { What::Nudge((new.rate - new.tempo) as f32) }
            else if new.keylock != old.keylock { What::MasterTempo(new.keylock) }
            else if new.quantize != old.quantize { What::Quantize(new.quantize) }
            else if new.key != old.key { What::Key(new.key) }
            else if new.cue != old.cue { What::CuePoint }
            else { return };
        self.add(Some(d), what, now);
    }
}

impl Did {
    /// The same without the deck, for a sign that stands on it.
    pub fn words(&self) -> String { Did { deck: None, ..*self }.text() }
    /// In a DJ's words, such as "Deck 2 low −40".
    pub fn text(&self) -> String {
        let on = |b: bool| if b { "on" } else { "off" };
        let s = match self.what {
            What::Mix(XFADER, v) => return match ((v - 0.5) * 200.0).round() as i32 { 0 => "Crossfader centre".into(), n if n < 0 => format!("Crossfader {} left", -n), n => format!("Crossfader {n} right") },
            What::Mix(i, v) if i < XFADER => {
                let name = ["trim", "high", "mid", "low", "color", "fader"][i % 6];
                if i % 6 == Param::Fader as usize { format!("fader {:.0}%", v * 100.0) } else { match ((v - 0.5) * 200.0).round() as i32 { 0 => format!("{name} centre"), n => format!("{name} {n:+}").replace('-', "−") } }
            }
            What::Mix(i, v) if (ASSIGN..LEADER).contains(&i) => format!("crossfader side {}", if v < 0.25 { "A" } else if v > 0.75 { "B" } else { "THRU" }),
            What::Mix(CFX, v) => return format!("Color FX {}", ["Space", "Dub Echo", "Crush", "Pitch", "Noise", "Filter"].get(pick(v, 8.0)).unwrap_or(&"off")),
            What::Mix(FX_TYPE, v) => return format!("Beat FX {}", crate::fx::NAMES[pick(v, 16.0).min(crate::fx::NAMES.len() - 1)]),
            What::Mix(FX_ON, v) => return format!("Beat FX {}", on(v > 0.5)),
            What::Mix(FX_LEVEL, v) => return format!("Beat FX level {:.0}%", v * 100.0),
            What::Mix(FX_CH, v) => return match pick(v, 8.0) { d if d < DECKS => format!("Beat FX on deck {}", d + 1), _ => "Beat FX on the master".into() },
            What::Mix(..) => return "Beat FX beats".into(),
            What::Load => "new track".into(),
            What::Unload => "unloaded".into(),
            What::Play => "play".into(),
            What::Pause => "pause".into(),
            What::Cue => "cue".into(),
            What::HotCue(i) => format!("hot cue {}", (b'A' + i as u8) as char),
            What::Jump => "jump".into(),
            What::Platter(_) => "hand on the platter".into(),
            What::Nudge(x) => if x >= 0.0 { "nudge faster" } else { "nudge slower" }.into(),
            What::Tempo(t) => format!("tempo {:+.2}%", (t - 1.0) * 100.0).replace('-', "−"),
            What::Loop(None) => "loop off".into(),
            What::Loop(Some(b)) if b < 0.01 => "loop".into(),
            What::Loop(Some(b)) if b < 0.9 => format!("loop 1/{:.0} beat", 1.0 / b),
            What::Loop(Some(b)) => { let n = (b * 10.0).round() / 10.0; format!("loop {n} beat{}", if n == 1.0 { "" } else { "s" }) }
            What::Sync(b) => format!("sync {}", on(b)),
            What::Quantize(b) => format!("quantize {}", on(b)),
            What::MasterTempo(b) => format!("Master Tempo {}", on(b)),
            What::Key(0) => "original key".into(),
            What::Key(k) => format!("key {k:+}").replace('-', "−"),
            What::CuePoint => "new cue point".into(),
        };
        match self.deck { Some(d) => format!("Deck {} {s}", d + 1), None => s }
    }
}

/// Seconds the example in the preferences runs.
pub const EXAMPLE: f64 = 30.0;
/// A made-up partner bringing in deck 2, to see the display without a session.
pub fn example(e: f64, now: f64) -> Seen {
    let mut s = Seen::default();
    let ago = |t: f64| now - e + t;
    let mut look = Look { title: "Example track".into(), artist: "Example artist".into(), ..Default::default() };
    look.pfl[1] = (3.0..16.0).contains(&e);
    s.look = std::sync::Arc::new(look);
    let one = |s: &mut Seen, t: f64, d: Option<usize>, w: What| if e >= t { s.add(d, w, ago(t)) };
    // Turning takes time: from, to, control, value at both ends.
    let turn = |s: &mut Seen, a: f64, b: f64, i: usize, x: f32, y: f32| if e >= a { let k = ((e - a) / (b - a)).min(1.0); s.mix(i, x + (y - x) * k as f32, ago(a + (b - a) * k)); s.last[0].since = ago(a); };
    one(&mut s, 2.0, Some(1), What::Load);
    turn(&mut s, 4.0, 5.5, mix_id(1, Param::Low), 0.5, 0.0);
    one(&mut s, 6.5, Some(1), What::HotCue(0));
    if e >= 7.8 { s.add(Some(1), What::Nudge(0.02), ago(e.min(9.0))); s.last[0].since = ago(7.8); }
    turn(&mut s, 10.0, 13.0, mix_id(1, Param::Fader), 0.0, 1.0);
    turn(&mut s, 14.0, 16.0, mix_id(0, Param::Low), 0.5, 0.0);
    turn(&mut s, 14.3, 16.3, mix_id(1, Param::Low), 0.0, 0.5);
    one(&mut s, 17.5, Some(0), What::Loop(Some(4.0)));
    turn(&mut s, 19.0, 21.0, XFADER, 0.5, 1.0);
    one(&mut s, 22.0, Some(0), What::Loop(None));
    if e >= 23.0 { s.add(Some(0), What::Nudge(-0.02), ago(e.min(24.2))); s.last[0].since = ago(23.0); }
    if e >= 25.5 { s.add(Some(0), What::Platter(-1.0), ago(e.min(27.0))); s.last[0].since = ago(25.5); }
    one(&mut s, 28.0, Some(0), What::Pause);
    s
}
