//! DJ controllers. MIDI messages go straight from the driver's thread to the
//! control thread; the screen is never in between.
use crate::control::{Action, Input};
use crate::model::{mix_id, Param, DECKS, FX_LEVEL, HOTS, XFADER};
use crossbeam_channel::{Receiver, Sender};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use crate::screens::{self, Link};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Kind { Button, Knob, /** Two messages, `data` and `data + 32`. */ Fine, Wheel, /** Wheel that counts around 0 (1 = +1, 127 = -1). */ Encoder, /** Speed around 64, up to 4 times normal. */ Speed, /** The same, but from half the normal speed on. */ Ring, /** Position 1..127, 0 = let go. */ Strip }
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bind { pub status: u8, pub data: u8, pub kind: Kind, pub action: Action }

/// Everything SpectreDeck knows about a controller model.
pub struct Profile { /** One deck, telling its wheel's speed. */ pub player: bool, /** Pads count as on the FLX and 400/800/1000 models, with the modes of `PAD_NAMES`. */ pads: bool, /** Lights by the official list; empty: by our own. */ lights: Arc<Vec<(Action, u8, u8)>>, pub binds: Vec<Bind>, /** Wheel steps per turn of the jog wheel. */ pub steps: f64, pub xdj: bool, /** Pads take a colour number. */ pub colours: bool, /** Pad mode buttons and jog displays are lit by the computer, FLX10 style. */ pub flx10: bool, /** Taken from the maker's MIDI list for this very model. */ pub listed: bool }

/// Pioneer DJ and AlphaTheta gear speaks two dialects: DDJ controllers one,
/// XDJ all-in-ones the other. A model is a dialect plus a few differences.
pub fn profile(port: &str) -> Profile {
    let mut p = built_in(port);
    // The FLX10 is worked out on the real unit, the players from their manual.
    if p.flx10 || p.player { return p; }
    if let Some(l) = crate::rbmidi::factory(port) {
        p.binds = crate::rbmidi::overlay(p.binds, &l);
        p.lights = Arc::new(l.lights.clone());
        p.listed = true;
    }
    p
}
/// A player's deck when its MIDI channel shall say it.
pub const BY_CHANNEL: usize = 99;
/// Whether this is a single player.
pub fn is_player(port: &str) -> bool { profile(port).player }
/// Where a controller's codes come from, to show it.
pub enum Codes { Own, None, Official, Guess }
pub fn codes(port: &str) -> Codes {
    let n = port.to_uppercase();
    if n.contains("FLX10") || n.contains("XDJ-700") { Codes::Own } else if crate::rbmidi::factory(port).is_some() { Codes::Official } else if built_in(port).binds.is_empty() { Codes::None } else { Codes::Guess }
}
fn built_in(port: &str) -> Profile {
    let n = port.to_uppercase();
    let has = |l: &[&str]| l.iter().any(|x| n.contains(x));
    // Single players. The XDJ-700's manual lists its messages; the others are its relatives.
    if has(&["XDJ-700", "XDJ-1000", "CDJ"]) { return Profile { player: true, pads: false, lights: Default::default(), binds: player(), steps: 720.0, xdj: true, colours: false, flx10: false, listed: has(&["XDJ-700"]) }; }
    if has(&["XDJ", "OPUS", "OMNIS", "CDJ"]) { return Profile { player: false, pads: false, lights: Default::default(), binds: xdj(), steps: 720.0, xdj: true, colours: has(&["XDJ-XZ"]), flx10: false, listed: has(&["XDJ-RX3", "XDJ-XZ"]) }; }
    // Mixers and pad boxes: only what the official list says, never a guess. And
    // nothing at all for what is no DJ gear, until you assign something.
    if has(&["DJM", "DDJ-XP", "PLX"]) || !has(&["DDJ"]) { return Profile { player: false, pads: false, lights: Default::default(), binds: vec![], steps: 720.0, xdj: false, colours: false, flx10: false, listed: false }; }
    // The older models and those made for Serato number the pads deck by deck.
    let rev1 = has(&["DDJ-REV"]);
    let old = has(&["DDJ-SX", "DDJ-SR", "DDJ-SB", "DDJ-SZ", "DDJ-RX", "DDJ-RZ", "DDJ-RB", "DDJ-RR", "1000SRT"]);
    let mut v = ddj(old);
    use Action::*;
    let mut b = |d: usize, data, action| v.push(Bind { status: 0x90 + d as u8, data, kind: Kind::Button, action });
    let flx10 = has(&["FLX10"]);
    let small = has(&["FLX4", "DDJ-400", "DDJ-200"]);
    let flx6 = has(&["FLX6"]);
    for d in 0..DECKS {
        b(d, 0x60, TempoRange(d));
        b(d, 0x35, Quantize(d));
        b(d, 0x1A, KeyLock(d));
        b(d, 0x5C, Leader(d));
        if flx10 {
            b(d, 0x41, TempoReset(d));
            b(d, 0x4D, Reloop(d));
            b(d, 0x51, MemCall(d, -1)); b(d, 0x53, MemCall(d, 1)); b(d, 0x3D, MemSet(d)); b(d, 0x3E, MemDelete(d));
        } else { b(d, 0x4D, if has(&["FLX4"]) { LoopToggle(d) } else { ReloopExit(d) }); b(d, 0x50, Reloop(d)); }
        // Some firmware states of the FLX10 send notes of their own for half and double, others always do.
        b(d, 0x12, LoopScale(d, 0.5)); b(d, 0x13, LoopScale(d, 2.0));
        if !flx10 { b(d, 0x51, CallOrScale(d, -1)); b(d, 0x53, CallOrScale(d, 1)); }
        if !flx10 { b(d, 0x3D, MemSet(d)); b(d, 0x3E, MemDelete(d)); }
        b(d, 0x14, LoopToggle(d));
        if !small {
            b(d, 0x3C, Layer(d));
            if !flx6 { b(d, 0x5E, BeatJump(d, -4.0)); b(d, 0x5F, BeatJump(d, 4.0)); }
        }
        if flx10 { for (k, a) in [(0x64, KeyShift(d, 0)), (0x65, KeySync(d)), (0x61, BeatJump(d, -16.0)), (0x62, BeatJump(d, 16.0)), (0x16, Assign(d, 0.0)), (0x1D, Assign(d, 0.5)), (0x18, Assign(d, 1.0))] { b(d, k, a); } }
    }
    if flx10 {
        for i in 0..6 { b(6, i, ColorState(i)); b(6, 8 + i, ColorFx(i)); }
        for i in 0..14 { b(4, 0x20 + i, FxType(i)); }
        // Microphone and sampler: nothing of ours to work on.
        for i in 5..7 { b(4, 0x10 + i, FxCh(i)); }
        b(4, 0x46, FxState);
    } else {
        b(4, 0x63, FxNext(1)); b(4, 0x64, FxNext(-1));
    }
    // The REV1's pads, from Pioneer DJ's list by way of the Recordbox project.
    if has(&["DDJ-REV1"]) {
        for d in 0..DECKS { for i in 0..8u8 {
            let mut p = |k: u8, action| v.push(Bind { status: 0x97 + 2 * d as u8, data: k + i, kind: Kind::Button, action });
            p(0x10, BeatLoop(d, 2f32.powi(i as i32 - 2)));
            p(0x40, BeatJump(d, 2f32.powi(i as i32 / 2) * if i % 2 == 0 { -1.0 } else { 1.0 }));
        } }
    }
    if has(&["DDJ-SX3"]) { for d in 0..DECKS { v.push(Bind { status: 0x90 + d as u8, data: 0x5D, kind: Kind::Button, action: Sync(d) }); } }
    // Touching the wheel outside vinyl mode, and SHIFT + SYNC (the Mixxx project).
    if has(&["DDJ-SB3"]) { for b in &mut v { b.action = match b.action { Quantize(_) => Nothing, Leader(d) => Quantize(d), a => a }; } }
    let mut b = |d: usize, data, action| v.push(Bind { status: 0x90 + d as u8, data, kind: Kind::Button, action });
    if flx6 {
        for i in 0..4 { b(4, 0x1C + i, FxCh(i)); }
        for i in 0..3 { b(4, 0x70 + i, FxNext(1)); }
        b(4, 0x06, FxBeat(-1)); b(4, 0x07, FxBeat(1));
    }
    // On the FLX10, LOOP IN and LOOP OUT are 1/2X and 2X while a loop runs.
    if flx10 { for b in &mut v { b.action = match b.action { LoopIn(d) => LoopInHalf(d), LoopOut(d) => LoopOutDouble(d), a => a }; } }
    // The FLX10's own headphone knob works on the unit itself as well.
    if flx10 { v.retain(|b| b.action != Phones); }
    Profile { player: false, pads: !old && !rev1, lights: Default::default(), binds: v, // The FLX6's number was measured by jrasko/DDJ-FLX6-Mixxx-mapping, the SX's and the 200's by Mixxx.
        steps: if flx10 { 5760.0 } else if flx6 { 7200.0 } else if has(&["DDJ-SX"]) { 2048.0 } else if has(&["DDJ-200"]) { 128.0 } else { 720.0 }, xdj: false, colours: flx10 || has(&["DDJ-1000", "DDJ-800"]), flx10, listed: flx10 || flx6 || has(&["DDJ-400", "DDJ-800"]) }
}

/// The deck whose own buttons or platter a DDJ message comes from. The controller
/// may stand on deck 3 or 4 without having told us, for example since before we
/// started: whichever deck you touch is the one in front.
fn hand_on(m: &[u8], i: &Input) -> Option<usize> {
    let (&[st @ 0x90..=0x93, _, v], Input::Act(a, _)) = (m, i) else { return None };
    (v > 0 && !matches!(a, Action::Layer(_) | Action::Pfl(_) | Action::Assign(..) | Action::LoadSelected(_) | Action::Mix(_))).then_some((st & 3) as usize)
}
/// How many pages a pad mode has, and which one it starts with.
pub fn pad_pages(mode: usize) -> (u8, u8) { match mode { 0 => (2, 0), 2 => (3, 1), 6 => (2, 0), 7 => (5, 1), _ => (1, 0) } }
/// What a pad does, with rekordbox's own values for every page.
pub fn pad_action(mode: usize, page: usize, d: usize, i: usize) -> Option<Action> {
    use Action::*;
    const NO: i8 = 99;
    const KEYS: [[i8; 8]; 4] = [[12, NO, NO, NO, 8, 9, 10, 11], [4, 5, 6, 7, 0, 1, 2, 3], [-4, -3, -2, -1, -8, -7, -6, -5], [-12, -11, -10, -9, NO, NO, NO, NO]];
    if i >= 8 || page >= pad_pages(mode).0 as usize { return None; }
    Some(match mode {
        0 => HotCue(d, page * 8 + i),
        // Pairs, back and forward. The first pair of page 1 is the fine jump.
        2 => { let n = [[FINE, 0.125, 0.25, 0.5], [1.0, 2.0, 4.0, 8.0], [16.0, 32.0, 64.0, 128.0]][page][i / 2]; BeatJump(d, if i % 2 == 0 { -n } else { n }) }
        // Every DDJ but the FLX10 has one page of loops, from 1/4 to 32.
        6 => { let first = if SHORT_LOOPS_FIRST.load(Relaxed) { page * 8 } else { [4, 0][page] }; BeatLoop(d, 2f32.powi((first + i) as i32 - 6)) }
        7 if page < 4 => match KEYS[page][i] { NO => return None, k => KeyShift(d, k) },
        7 => [KeySync(d), KeyStep(d, 1), KeyShift(d, 7), KeyShift(d, 12), KeyShift(d, 0), KeyStep(d, -1), KeyShift(d, -5), KeyShift(d, -12)][i],
        _ => return None,
    })
}
/// The FLX10 starts its loop pads at 1/64, as does the window without a controller.
static SHORT_LOOPS_FIRST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// The fine beat jump, in beats.
pub const FINE: f32 = 1.0 / 32.0;

/// What DDJ controllers have in common.
fn ddj(old: bool) -> Vec<Bind> {
    use Action::*;
    use Kind::*;
    let mut v = vec![];
    let mut b = |status, data, kind, action| v.push(Bind { status, data, kind, action });
    for d in 0..DECKS {
        let n = d as u8;
        for (k, a) in [(0x0B, Play(d)), (0x0C, Cue(d)), (0x48, ToStart(d)), (0x58, Sync(d)), (0x10, LoopIn(d)), (0x11, LoopOut(d)), (0x54, Pfl(d)), (0x36, JogTouch(d)), (0x67, JogTouch(d))] { b(0x90 + n, k, Button, a); }
        for (k, a) in [(0x22, JogScratch(d)), (0x23, JogBend(d)), (0x21, JogBend(d)), (0x29, JogSearch(d)), (0x1F, JogSearch(d))] { b(0xB0 + n, k, Wheel, a); }
        b(0xB0 + n, 0x00, Fine, Tempo(d));
        for (k, p) in [(0x04, Param::Gain), (0x07, Param::High), (0x0B, Param::Mid), (0x0F, Param::Low), (0x13, Param::Fader)] { b(0xB0 + n, k, Fine, Mix(mix_id(d, p))); }
        b(0xB6, 0x17 + n, Fine, Mix(mix_id(d, Param::Filter)));
        b(0x96, 0x46 + n, Button, LoadSelected(d));
        let (pad, shift, off) = if old { (0x97 + n, 0x97 + n, 8) } else { (0x97 + 2 * n, 0x98 + 2 * n, 0) };
        for i in 0..8u8 {
            b(pad, i, Button, HotCue(d, i as usize));
            b(shift, i + off, Button, ClearHotCue(d, i as usize));
        }
    }
    b(0xB6, 0x1F, Fine, Mix(XFADER));
    b(0xB6, 0x0C, Fine, CueMix);
    b(0xB6, 0x0D, Fine, Phones);
    b(0x96, 0x63, Button, MasterCue);
    // Beat FX section.
    b(0xB4, 0x02, Fine, Mix(FX_LEVEL));
    b(0x94, 0x47, Button, FxOn);
    b(0x94, 0x4A, Button, FxBeat(-1));
    b(0x94, 0x4B, Button, FxBeat(1));
    for c in 0..4 { b(0x94, 0x10 + c, Button, FxCh(c)); }
    b(0x94, 0x14, Button, FxCh(4));
    b(0xB6, 0x40, Encoder, Browse);
    b(0xB6, 0x64, Encoder, Zoom);
    b(0x96, 0x41, Button, Enter);
    b(0x96, 0x65, Button, Back);
    b(0x96, 0x7A, Button, View);
    v
}

/// A single player, from the message list in the XDJ-700's manual. Its MIDI channel
/// says which deck it plays. Its screen shows nothing of ours.
fn player() -> Vec<Bind> {
    use Action::*;
    use Kind::*;
    let mut v = vec![];
    let mut b = |status, data, kind, action| v.push(Bind { status, data, kind, action });
    for d in 0..DECKS {
        let n = d as u8;
        for (k, a) in [
            (0x00, Play(d)), (0x01, Cue(d)), (0x02, Search(d, 1)), (0x03, Search(d, -1)), (0x05, ToStart(d)),
            (0x06, LoopIn(d)), (0x07, LoopOut(d)), (0x08, ReloopExit(d)), (0x09, Quantize(d)), (0x0A, MemSet(d)), (0x0B, MemCall(d, 1)), (0x0C, MemCall(d, -1)), (0x0D, MemDelete(d)),
            (0x10, TempoRange(d)), (0x11, KeyLock(d)), (0x18, HotCue(d, 0)), (0x19, HotCue(d, 1)), (0x1A, HotCue(d, 2)), (0x1E, Leader(d)), (0x1F, Sync(d)), (0x20, JogTouch(d)),
            (0x27, BeatLoop(d, 0.5)), (0x28, BeatLoop(d, 1.0)), (0x29, BeatLoop(d, 2.0)), (0x2A, BeatLoop(d, 4.0)), (0x2B, BeatLoop(d, 8.0)), (0x2C, BeatLoop(d, 16.0)),
            (0x32, Back), (0x33, LoadSelected(d)),
        ] { b(0x90 + n, k, Button, a); }
        // Next track, remaining time, jog mode, slip, reverse, tag track: nothing of ours to work on.
        for k in [0x04, 0x0E, 0x12, 0x1C, 0x1D, 0x21, 0x22, 0x2D, 0x30] { b(0x90 + n, k, Button, Nothing); }
        for (k, kind, a) in [(0x10, Speed, TopSpeed(d)), (0x30, Ring, RingSpeed(d)), (0x1D, Knob, Tempo(d)), (0x1C, Strip, Needle(d)), (0x4F, Encoder, Browse)] { b(0xB0 + n, k, kind, a); }
    }
    v
}

/// Its lights, if it takes any over MIDI: the notes of its buttons, on its own channel,
/// about the deck it plays.
fn player_lights(d: usize, channel: u8) -> Vec<(Action, u8, u8)> {
    use Action::*;
    [(Play(d), 0x00), (Cue(d), 0x01), (LoopIn(d), 0x06), (LoopOut(d), 0x07), (LoopToggle(d), 0x08), (Quantize(d), 0x09), (KeyLock(d), 0x11), (HotCue(d, 0), 0x18), (HotCue(d, 1), 0x19), (HotCue(d, 2), 0x1A), (Leader(d), 0x1E), (Sync(d), 0x1F),
        (BeatLoop(d, 0.5), 0x27), (BeatLoop(d, 1.0), 0x28), (BeatLoop(d, 2.0), 0x29), (BeatLoop(d, 4.0), 0x2A), (BeatLoop(d, 8.0), 0x2B), (BeatLoop(d, 16.0), 0x2C)].map(|(a, k)| (a, 0x90 + channel, k)).into()
}

/// XDJ all-in-ones: from the MIDI lists of the XDJ-RX3 and XDJ-XZ.
fn xdj() -> Vec<Bind> {
    use Action::*;
    use Kind::*;
    let mut v = vec![];
    let mut b = |status, data, kind, action| v.push(Bind { status, data, kind, action });
    for d in 0..DECKS {
        let n = d as u8;
        for (k, a) in [(0x00, Play(d)), (0x01, Cue(d)), (0x06, LoopIn(d)), (0x07, LoopOut(d)), (0x08, LoopToggle(d)), (0x09, Quantize(d)), (0x11, KeyLock(d)), (0x10, TempoRange(d)), (0x1F, Sync(d)), (0x20, JogTouch(d)), (0x51, LoadSelected(d))] { b(0x90 + n, k, Button, a); }
        for (k, a) in [(0x22, JogScratch(d)), (0x21, JogBend(d)), (0x29, JogSearch(d))] { b(0xB0 + n, k, Wheel, a); }
        b(0xB0 + n, 0x00, Fine, Tempo(d));
        // The XDJ-RX3's list numbers these per deck without a pattern.
        const EQ: [[u8; 5]; DECKS] = [[0x01, 0x02, 0x03, 0x04, 0x05], [0x06, 0x07, 0x08, 0x09, 0x0A], [0x0C, 0x0E, 0x0F, 0x15, 0x16], [0x50, 0x51, 0x5C, 0x52, 0x53]];
        for (k, p) in EQ[d].into_iter().zip([Param::Gain, Param::High, Param::Mid, Param::Low, Param::Filter]) { b(0xB4, k, Knob, Mix(mix_id(d, p))); }
        b(0xB4, 0x11 + n, Knob, Mix(mix_id(d, Param::Fader)));
        b(0xB4, 0x46 + n, Button, Pfl(d));
        for i in 0..8u8 { b(0x95 + n, i, Button, HotCue(d, i as usize)); b(0x95 + n, 8 + i, Button, ClearHotCue(d, i as usize)); }
    }
    b(0xB4, 0x0B, Knob, Mix(XFADER));
    b(0xB4, 0x1B, Knob, CueMix);
    b(0xB4, 0x1A, Knob, Phones);
    b(0xB0, 0x4F, Encoder, Browse);
    v
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Glow { Off, On, Rgb([u8; 3]) }
impl From<bool> for Glow { fn from(b: bool) -> Self { if b { Glow::On } else { Glow::Off } } }

/// What a controller shows about one deck.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Screen {
    pub loaded: bool,
    /// Needle and cue mark, in degrees; tempo and BPM in tenths; seconds left.
    pub needle: u16, pub cue: u16, pub bpm: u16, pub left: u16, pub speed: u16, pub key: u8, pub sync: bool, pub master: bool, pub level: u8,
}
/// What the pads need to know about a deck.
#[derive(Clone, Copy, Default)]
pub struct PadState { pub on: bool, pub hot: [Option<[u8; 3]>; HOTS], /** Length of the running loop in beats. */ pub looping: Option<f32>, pub key: i8 }
impl PadState {
    fn glow(&self, a: Option<Action>) -> Glow {
        const WHITE: [u8; 3] = [255; 3];
        if !self.on { return Glow::Off; }
        match a {
            Some(Action::HotCue(_, i)) => self.hot[i].map_or(Glow::Off, Glow::Rgb),
            Some(Action::BeatLoop(_, n)) => Glow::Rgb(if self.looping.map_or(false, |x| (x / n - 1.0).abs() < 0.02) { WHITE } else { [255, 140, 0] }),
            Some(Action::BeatJump(..)) => Glow::Rgb([0, 200, 255]),
            Some(Action::KeyShift(_, k)) => Glow::Rgb(if k == self.key { WHITE } else if k == 0 { [0, 255, 80] } else { [180, 50, 255] }),
            Some(_) => Glow::Rgb([0, 90, 255]),
            None => Glow::Off,
        }
    }
}
/// The colours of the pad light test.
const TEST: [[u8; 3]; 8] = [[255, 0, 0], [255, 128, 0], [255, 255, 0], [0, 255, 0], [0, 255, 255], [0, 0, 255], [160, 0, 255], [255, 255, 255]];
#[derive(Clone, Default)]
pub struct Panel { /** Effect name, beat text and tempo for the FLX10's effect display. */ pub fx: (String, String, f64), pub pads: [PadState; DECKS], pub lamps: Vec<(Action, Glow)>, pub screens: [Screen; DECKS] }

/// Pioneer's pads take a number on a colour wheel, not a colour. Charted by
/// owners of the hardware: 1 blue, 17 cyan, 21 green, 29 yellow, 37 orange,
/// 41 red, 53 pink, 61 purple, 127 white.
pub fn pad_number(c: [u8; 3]) -> u8 {
    let [r, g, b] = c.map(|x| x as f32);
    let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
    if hi < 8.0 { return 0; }
    if (hi - lo) / hi < 0.18 { return 127; }
    let d = hi - lo;
    let hue = 60.0 * if hi == r { ((g - b) / d).rem_euclid(6.0) } else if hi == g { (b - r) / d + 2.0 } else { (r - g) / d + 4.0 };
    // Hue in degrees against pad number, falling from purple round to purple.
    const WHEEL: [(f32, f32); 11] = [(0.0, 41.0), (30.0, 37.0), (60.0, 29.0), (110.0, 22.0), (150.0, 19.0), (180.0, 16.0), (210.0, 9.0), (232.0, 1.0), (250.0, 62.0), (275.0, 61.0), (320.0, 53.0)];
    let mut p = (WHEEL[10], (360.0, 41.0));
    for w in WHEEL.windows(2) { if hue >= w[0].0 && hue < w[1].0 { p = (w[0], w[1]); } }
    let ((h0, n0), (h1, n1)) = p;
    let n = if h0 == 232.0 { 1.0 } else { n0 + (n1 - n0) * (hue - h0) / (h1 - h0) };
    (n.round() as u8).clamp(1, 62)
}
/// The jog display's number for a key ("8A" or "Am"): each major followed by its relative minor.
pub fn key_number(k: &str) -> u8 {
    let k = k.trim();
    let digits: String = k.chars().take_while(|c| c.is_ascii_digit()).collect();
    if let Ok(n) = digits.parse::<i32>() {
        if !(1..=12).contains(&n) { return 0; }
        let minor = match k[digits.len()..].to_uppercase().as_str() { "A" => 1, "B" => 0, _ => return 0 };
        return (((n - 8) * 7).rem_euclid(12) * 2 + 1 + minor) as u8;
    }
    let mut c = k.chars();
    let Some(base) = c.next().and_then(|x| Some(match x.to_ascii_uppercase() { 'C' => 0, 'D' => 2, 'E' => 4, 'F' => 5, 'G' => 7, 'A' => 9, 'B' => 11, _ => return None })) else { return 0 };
    let rest = c.as_str();
    let (shift, rest) = if let Some(x) = rest.strip_prefix(['#', '♯']) { (1, x) } else if let Some(x) = rest.strip_prefix(['b', '♭']) { (-1, x) } else { (0, rest) };
    let minor = rest.starts_with('m') && !rest.starts_with("maj");
    ((base + shift + if minor { 3 } else { 0 } as i32).rem_euclid(12) * 2 + 1 + minor as i32) as u8
}

/// Which light shows an action: status and note.
fn light(a: Action, p: &Look) -> Option<(u8, u8)> {
    use Action::*;
    let n = |d: usize| 0x90 + d as u8;
    if p.xdj {
        return Some(match a {
            Play(d) => (n(d), 0x00), Cue(d) => (n(d), 0x01), Sync(d) => (n(d), 0x1F), Quantize(d) => (n(d), 0x09), KeyLock(d) => (n(d), 0x11), Pfl(d) => (0xB4, 0x46 + d as u8),
            _ => return None,
        });
    }
    Some(match a {
        Play(d) => (n(d), 0x0B), Cue(d) => (n(d), 0x0C), Sync(d) => (n(d), 0x58), Leader(d) => (n(d), 0x5C), Pfl(d) => (n(d), 0x54), MasterCue => (0x96, 0x63),
        ColorFx(i) if p.flx10 => (0x96, i), FxOn => (0x94, 0x47),
        Quantize(d) => (n(d), 0x35), KeyLock(d) => (n(d), 0x1A),
        LoopIn(d) => (n(d), 0x10), LoopOut(d) => (n(d), 0x11), LoopToggle(d) => (n(d), if p.flx10 { 0x14 } else { 0x4D }),
        _ => return None,
    })
}

/// How a connected controller is lit.
#[derive(Clone, PartialEq)]
struct Look { /** Channels from one deck's pads to the next. */ step: u8, xdj: bool, colours: bool, flx10: bool, pads: bool, lights: Arc<Vec<(Action, u8, u8)>> }

/// Pad modes, in the order of the pads' own numbers (16 for each mode).
pub const PAD_NAMES: [&str; 8] = ["HOT CUE", "PAD FX 1", "BEAT JUMP", "SAMPLER", "KEYBOARD", "PAD FX 2", "BEAT LOOP", "KEY SHIFT"];
/// The note of the button that selects each mode; the second row with SHIFT.
const PAD_MODES: [u8; 8] = [0x1B, 0x1E, 0x20, 0x22, 0x69, 0x6B, 0x6D, 0x6F];

/// The FLX10's effect display takes text: 8-bit letters packed into 7-bit bytes.
/// Message layout found by the cccgi/RPi-DJ project.
fn fx_text(p: &(String, String, f64)) -> [Vec<u8>; 3] {
    let pack = |c: &[u8], n: usize| -> Vec<u8> { (0..n).map(|i| (0..7).fold(0, |a, b| { let k = i * 7 + b; a | (c.get(k / 8).copied().unwrap_or(0) >> (k % 8) & 1) << b })).collect() };
    let msg = |head: &[u8], body: Vec<u8>| { let mut m = vec![0xF0, 0x00, 0x40, 0x05, 0x00, 0x00, 0x04, 0x01, 0x00]; m.extend_from_slice(head); m.extend(body); m.push(0xF7); m };
    let mut name = vec![0u8]; name.extend(p.0.bytes().take(32));
    let b = (p.2.clamp(0.0, 999.0) * 100.0).round() as u32;
    let mut bpm: Vec<u8> = (0..6).rev().map(|i| if b == 0 { 0x0F } else { (b >> (4 * i) & 15) as u8 }).collect();
    bpm.extend([0, 0]);
    [msg(&[0x00, 0x0A, 0x00, 0x28, 0x00, 0x26], pack(&name, 38)), msg(&[0x00, 0x0B], pack(&p.1.bytes().take(5).collect::<Vec<_>>(), 6)), msg(&[0x00, 0x0C], bpm)]
}

/// Messages that differ from what the controller already shows.
#[derive(Default)]
struct Painter { sent: HashMap<(u8, u8), u8> }
impl Painter {
    fn put(&mut self, out: &mut Vec<[u8; 3]>, s: u8, k: u8, v: u8) { if self.sent.insert((s, k), v) != Some(v) { out.push([s, k, v]); } }
    fn wide(&mut self, out: &mut Vec<[u8; 3]>, k: u8, v: u16) {
        // Both halves, whenever either changed.
        let (m, l) = ((v >> 7) as u8 & 0x7F, v as u8 & 0x7F);
        if self.sent.get(&(0xBF, k)) != Some(&m) || self.sent.get(&(0xBF, k + 32)) != Some(&l) {
            self.sent.insert((0xBF, k), m); self.sent.insert((0xBF, k + 32), l);
            out.push([0xBF, k, m]); out.push([0xBF, k + 32, l]);
        }
    }
    fn paint(&mut self, p: &Panel, look: &Look, modes: &[(u8, u8); DECKS], screens: bool, waves: bool, test: bool) -> Vec<[u8; 3]> {
        let mut out = vec![];
        if look.flx10 {
            // The FLX10 shows the pads of the mode whose button the computer has lit.
            for d in 0..DECKS { for (i, m) in PAD_MODES.into_iter().enumerate() { self.put(&mut out, 0x90 + d as u8, m, if modes[d].0 == i as u8 { 0x7F } else { 0 }); } }
        }
        if !look.pads && !look.lights.is_empty() {
            for (a, s, k) in look.lights.iter() {
                let g = match a {
                    Action::HotCue(d, i) => if test { Glow::Rgb(TEST[i % 8]) } else { p.pads[*d].glow(Some(*a)) },
                    Action::BeatLoop(d, _) | Action::BeatJump(d, _) | Action::KeyShift(d, _) => p.pads[*d].glow(Some(*a)),
                    _ => match p.lamps.iter().find(|l| l.0 == *a) { Some(l) => l.1, None => continue },
                };
                let v = match g { Glow::Off => 0, Glow::Rgb(c) if look.colours => pad_number(c), _ => 0x7F };
                self.put(&mut out, *s, *k, v);
            }
            return out;
        }
        for (a, g) in &p.lamps {
            let Some((s, k)) = light(*a, look) else { continue };
            let v = match g { Glow::Off => 0, Glow::Rgb(c) if look.colours => pad_number(*c), _ => 0x7F };
            self.put(&mut out, s, k, v);
        }
        for (d, s) in p.pads.iter().enumerate() {
            let (mode, page) = (modes[d].0 as usize, modes[d].1 as usize);
            for i in 0..8 {
                let g = if test { Glow::Rgb(TEST[i]) } else { s.glow(if look.xdj { Some(Action::HotCue(d, i)) } else { pad_action(mode, page, d, i) }) };
                let v = match g { Glow::Off => 0, Glow::Rgb(c) if look.colours => pad_number(c), _ => 0x7F };
                if look.xdj { self.put(&mut out, 0x95 + d as u8, i as u8, v); continue; }
                if !look.pads {
                    // No list and pads we know only as hot cues.
                    let v = match s.glow(Some(Action::HotCue(d, i))) { Glow::Off => 0, _ => 0x7F };
                    self.put(&mut out, 0x97 + d as u8 * look.step, i as u8, v);
                    continue;
                }
                // Both halves of the mode's pads and the same with SHIFT: whichever the unit shows.
                for shift in 0..2 { for half in [0, 8] { self.put(&mut out, 0x97 + 2 * d as u8 + shift, (mode * 16 + half + i) as u8, v); } }
            }
        }
        if look.flx10 && screens {
            for (d, s) in p.screens.iter().enumerate() {
                let i = d as u8;
                self.put(&mut out, 0xB0 + i, 0x02, s.level);
                // Showing waveforms, the displays take everything over HID.
                if waves { continue; }
                self.wide(&mut out, 0x10 + i, s.needle);
                self.wide(&mut out, 0x14 + i, s.bpm);
                self.wide(&mut out, 0x18 + i, s.speed);
                self.wide(&mut out, 0x1C + i, if s.loaded { s.cue } else { 0x3FFF });
                self.put(&mut out, 0xBF, 0x42 + 2 * i, (s.left / 60).min(99) as u8);
                self.put(&mut out, 0xBF, 0x43 + 2 * i, (s.left % 60) as u8);
                self.put(&mut out, 0x9F, 0x14 + i, 0x7F);
                self.put(&mut out, 0xB0 + i, 0x49, s.key);
                self.put(&mut out, 0x9F, 0x18 + i, if s.master { 0x7F } else { 0 });
                self.put(&mut out, 0x9F, 0x1C + i, if s.sync { 0x7F } else { 0 });
                self.put(&mut out, 0x9F, 0x5D + i, 0);
                self.put(&mut out, 0xBF, 0x09 + i, 1);
            }
        }
        out
    }
}

#[derive(Default)]
pub struct Parser { wheel: f64, map: HashMap<(u8, u8), Bind>, msb: HashMap<(u8, u8), u8>, prev: Option<(u8, u8)> }
impl Parser {
    pub fn new(binds: &[Bind], steps: f64) -> Self {
        let mut map = HashMap::new();
        for b in binds {
            map.insert((b.status, b.data), *b);
            if b.kind == Kind::Fine { map.insert((b.status, b.data + 32), *b); }
        }
        Self { map, wheel: 720.0 / steps, ..Default::default() }
    }
    pub fn parse(&mut self, m: &[u8]) -> Option<Input> {
        let &[mut st, k, v, ..] = m else { return None };
        let mut v = v;
        if st & 0xF0 == 0x80 { st |= 0x10; v = 0; }
        let b = *self.map.get(&(st, k))?;
        Some(match b.kind {
            Kind::Button => Input::Act(b.action, (v > 0) as u8 as f64),
            Kind::Wheel => Input::Act(b.action, (v as f64 - 64.0) * self.wheel),
            Kind::Encoder => Input::Act(b.action, if v < 64 { v as f64 } else { v as f64 - 128.0 }),
            Kind::Speed => Input::Act(b.action, (v as f64 - 64.0) * 4.0 / 63.0),
            Kind::Ring => { let x = v as f64 - 64.0; Input::Act(b.action, if x == 0.0 { 0.0 } else { x.signum() * (0.5 + (x.abs() - 1.0) * 3.5 / 62.0) }) }
            Kind::Strip => Input::Act(b.action, if v == 0 { 0.0 } else { (v as f64 - 1.0).max(0.5) / 126.0 }),
            Kind::Knob => Input::Hw(b.action, scale(b.action, v as f64 / 127.0)),
            Kind::Fine => {
                if k == b.data { self.msb.insert((st, k), v); return None; }
                let x = (*self.msb.get(&(st, b.data))? as f64 * 128.0 + v as f64) / 16383.0;
                Input::Hw(b.action, scale(b.action, x))
            }
        })
    }
    /// Learn mode: describe the control that was just moved.
    fn learn(&mut self, m: &[u8], a: Action) -> Option<Bind> {
        let &[st, k, v, ..] = m else { return None };
        let prev = self.prev.replace((st, k));
        let button = matches!(a, Action::Play(_) | Action::Cue(_) | Action::HotCue(..) | Action::ClearHotCue(..) | Action::Sync(_) | Action::LoopIn(_) | Action::LoopOut(_) | Action::LoopExit(_) | Action::LoopToggle(_) | Action::LoopScale(..) | Action::MemCall(..) | Action::ToStart(_) | Action::MemSet(_) | Action::MemDelete(_) | Action::Reloop(_) | Action::BeatLoop(..) | Action::BeatJump(..) | Action::TempoRange(_) | Action::JogTouch(_) | Action::Pfl(_) | Action::MasterCue | Action::LoadSelected(_) | Action::TempoReset(_) | Action::ColorFx(_) | Action::FxType(_) | Action::FxNext(_) | Action::FxCh(_) | Action::FxOn | Action::FxBeat(_) | Action::Quantize(_) | Action::KeyLock(_) | Action::KeyShift(..) | Action::KeyStep(..) | Action::KeySync(_) | Action::Leader(_) | Action::Layer(_) | Action::Assign(..) | Action::Enter | Action::Back | Action::View);
        let wheel = matches!(a, Action::JogScratch(_) | Action::JogBend(_) | Action::JogSearch(_));
        match st & 0xF0 {
            0x90 if button && v > 0 => Some(Bind { status: st, data: k, kind: Kind::Button, action: a }),
            0xB0 if button && v > 0 => Some(Bind { status: st, data: k, kind: Kind::Button, action: a }),
            0xB0 if wheel => Some(Bind { status: st, data: k, kind: if (32..96).contains(&v) { Kind::Wheel } else { Kind::Encoder }, action: a }),
            0xB0 if matches!(a, Action::Browse | Action::Zoom) => Some(Bind { status: st, data: k, kind: Kind::Encoder, action: a }),
            0xB0 if !button => {
                // Wait for a repeat, to tell fine controls (two messages) from plain ones.
                match prev {
                    Some((s, p)) if s == st && k >= 32 && p == k - 32 => Some(Bind { status: st, data: p, kind: Kind::Fine, action: a }),
                    Some((s, p)) if s == st && p == k => Some(Bind { status: st, data: k, kind: Kind::Knob, action: a }),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}
fn scale(a: Action, x: f64) -> f64 { if matches!(a, Action::Tempo(_)) { x * 2.0 - 1.0 } else { x } }

/// Mode and pages of the pads on every deck, as kept in the settings.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pads { pub modes: [u8; DECKS], pub pages: [[u8; 8]; DECKS] }
impl Default for Pads { fn default() -> Self { Self { modes: [0; DECKS], pages: Pages::default().0 } } }
/// The page of each pad mode, per deck.
struct Pages([[u8; 8]; DECKS]);
impl Default for Pages { fn default() -> Self { Self([std::array::from_fn(|m| pad_pages(m).1); DECKS]) } }
#[derive(Default)]
pub struct Shared {
    pub names: Vec<String>,
    pub learn: Option<Action>,
    pub custom: Vec<Bind>,
    /// What rekordbox's own files say, per port, with the time of the file.
    pub rb: Vec<(String, std::time::SystemTime, crate::rbmidi::Import)>,
    pub rb_on: bool,
    /// Measured wheel steps per turn, per port.
    pub turns: HashMap<String, f64>,
    /// The deck each single player works, by port. Without an entry its MIDI channel says it.
    pub decks: HashMap<String, usize>,
    /// The MIDI channel each player was last heard on.
    pub channels: HashMap<String, u8>,
    /// A single player's wheel and tempo slider come over HID: not from its MIDI as well.
    pub hid: bool,
    /// What the player last said over MIDI.
    pub said: Said,
    /// Measuring now: which port, and the steps so far. The wheels move no deck meanwhile.
    pub counting: Option<(String, f64)>,
    pub last: String,
    /// The last messages from the controller, newest last, and what we lit.
    pub log: std::collections::VecDeque<String>,
    /// Output ports that took our lights.
    pub lit: Vec<String>,
    /// Shows a known colour on every pad until this moment.
    pub test: Option<std::time::Instant>,
    /// Pad mode (as in `PAD_NAMES`) and page per deck, on the unit and on screen.
    pub modes: [u8; DECKS],
    pages: Pages,
    halves: [[Option<u8>; 8]; DECKS],
    /// Whether this controller tells about its PAGE buttons.
    paged: bool,
    /// Keys on the jog displays as Camelot numbers (8A) instead of names (Am).
    pub camelot: bool,
    /// Whether to send all lights again.
    relight: bool,
    /// Counts changes to the assignments, for every port to notice.
    changed: u32,
}
#[derive(Clone, Copy, Default)]
pub struct Said { pub count: u32, pub tempo: Option<(f64, std::time::Instant)> }
pub type MidiShared = Arc<Mutex<Shared>>;

fn parser(port: &str, custom: &[Bind], steps: Option<f64>) -> Parser {
    // Something other than DJ gear, but set up in rekordbox: only what you chose there.
    if !["DDJ", "XDJ", "CDJ", "OPUS", "OMNIS"].iter().any(|w| port.to_uppercase().contains(w)) && crate::rbmidi::stamp(port).is_some() { return Parser::new(custom, steps.unwrap_or(720.0)); }
    let p = profile(port);
    Parser::new(&merged(p.binds, custom), steps.unwrap_or(p.steps))
}
/// Writes each control into the log the first times it is used, with what it
/// does here. Controls that do nothing yet get more lines: from those, a new
/// controller can be worked out.
#[derive(Default)]
struct Diary(HashMap<(u8, u8), u8>);
impl Diary {
    fn line(&mut self, m: &[u8], does: Option<String>) -> Option<String> {
        let long = m.first() == Some(&0xF0);
        // Clock and other constant signals say nothing about a control.
        if m.is_empty() || m[0] > 0xF0 { return None; }
        let n = self.0.entry((m[0], if long { 0 } else { *m.get(1)? })).or_insert(0);
        if *n >= if does.is_some() { 1 } else { 6 } { return None; }
        *n += 1;
        let hex: Vec<String> = m.iter().take(24).map(|b| format!("{b:02X}")).collect();
        Some(format!("{}{} -> {}", hex.join(" "), if m.len() > 24 { " …" } else { "" }, does.unwrap_or("nothing".into())))
    }
}
/// What an input does, in words for the log.
fn does(i: &Input) -> Option<String> {
    match i { Input::Act(a, _) => Some(format!("{a:?}")), Input::Hw(a, _) => Some(format!("{a:?} (position)")), _ => Some("something else".into()) }
}
fn merged(mut v: Vec<Bind>, custom: &[Bind]) -> Vec<Bind> {
    v.retain(|b| !custom.iter().any(|c| c.status == b.status && c.data == b.data));
    v.extend_from_slice(custom);
    v
}

/// Unplugged and back within a moment, a unit has its old name again, but the old
/// connection stays dead. It shows in messages that all fail where they used to pass.
#[derive(Default)]
struct Health { worked: bool, failed: u32 }
impl Health {
    fn sent(&mut self, ok: bool) { if ok { *self = Self { worked: true, failed: 0 }; } else { self.failed = self.failed.saturating_add(1); } }
    fn dead(&self) -> bool { self.worked && self.failed >= 12 }
}
struct Wire { c: midir::MidiOutputConnection, health: Health }
impl Wire { fn send(&mut self, m: &[u8]) { let ok = self.c.send(m).is_ok(); self.health.sent(ok); } }

/// Finds controllers, including ones plugged in later, and drives their lights.
pub fn start(shared: MidiShared, send: Sender<Input>, lights: Receiver<Panel>, link: Arc<Link>) {
    let run = move || {
        let mut ins: HashMap<String, midir::MidiInputConnection<()>> = HashMap::new();
        let mut outs: HashMap<String, (Look, Painter, Wire)> = HashMap::new();
        let mut frame = 0u32;
        let mut refused = std::collections::HashSet::<String>::new();
        // The jog displays: whether they show waveforms, and the last sign of life.
        let mut shown_fx = (String::new(), String::new(), 0.0);
        let (mut waves, mut alive) = (false, std::time::Instant::now());
        // Signs of life given in rekordbox's way since the displays were opened.
        let mut hello = 0u32;
        loop {
            if let Ok(probe) = midir::MidiInput::new("SpectreDeck scan") {
                let found: Vec<(String, midir::MidiInputPort)> = probe.ports().into_iter().filter_map(|p| probe.port_name(&p).ok().map(|n| (n, p))).filter(|(n, _)| !n.contains("Midi Through")).collect();
                for n in ins.keys().filter(|n| !found.iter().any(|f| &f.0 == *n)) { crate::log::note(format!("Controller gone: {n}")); }
                ins.retain(|n, _| found.iter().any(|f| &f.0 == n));
                outs.retain(|n, _| found.iter().any(|f| &f.0 == n));
                // Assignments changed in rekordbox count at once, even while both run.
                for (name, _) in &found {
                    let (at, had) = (crate::rbmidi::stamp(name), shared.lock().rb.iter().find(|r| r.0 == *name).map(|r| r.1));
                    if at == had { continue; }
                    let new = at.and_then(|t| Some((name.clone(), t, crate::rbmidi::read(name)?)));
                    let mut s = shared.lock();
                    s.rb.retain(|r| r.0 != *name);
                    s.rb.extend(new);
                    s.mark_changed();
                }
                for (name, port) in found {
                    if ins.contains_key(&name) { continue; }
                    let Ok(mut mi) = midir::MidiInput::new("SpectreDeck") else { continue };
                    mi.ignore(midir::Ignore::All);
                    let (sh, tx) = (shared.clone(), send.clone());
                    let port_name = name.clone();
                    let (flx10, ddj, pads, player) = { let p = profile(&name); (p.flx10, !p.xdj, p.pads, p.player) };
                    let mut held: HashMap<(u8, u8), Action> = HashMap::new();
                    let (mut mine, mut seen, turn) = { let s = sh.lock(); (s.own(&port_name), s.changed, s.turns.get(&port_name).copied()) };
                    let mut prs = parser(&port_name, &mine, turn);
                    let wheels: Vec<(u8, u8)> = profile(&name).binds.iter().filter(|b| b.kind == Kind::Wheel).map(|b| (b.status, b.data)).collect();
                    let mut diary = Diary::default();
                    let (mut colours, mut last, mut run) = (0, std::time::Instant::now(), 0);
                    let cb = move |_: u64, m: &[u8], _: &mut ()| {
                        let own_deck;
                        let mut m = m;
                        let (mut pressed, mut handled) = (None, false);
                        let mut s = sh.lock();
                        if player { if let &[st, k, v] = m {
                            s.said.count += 1;
                            if (0x80..0xF0).contains(&st) && s.channels.get(&port_name) != Some(&(st & 15)) { s.channels.insert(port_name.clone(), st & 15); }
                            if st & 0xF0 == 0xB0 && k == 0x1D { s.said.tempo = Some((v as f64 / 127.0 * 2.0 - 1.0, std::time::Instant::now())); }
                            // The wheel and the tempo slider come over HID, finer.
                            if s.hid && matches!((st & 0xF0, k), (0xB0, 0x1D | 0x10 | 0x30) | (0x90 | 0x80, 0x20)) { return; }
                        } }
                        if let (true, Some(d @ 0..=3), &[st, k, v]) = (player, s.decks.get(&port_name).copied(), m) { if (0x80..0xF0).contains(&st) { own_deck = [st & 0xF0 | d as u8, k, v]; m = &own_deck; } }
                        // The unit tells the state of everything at once now and then. Its Color FX
                        // buttons know nothing yet of what was chosen: that is no press.
                        run = if last.elapsed().as_millis() < 3 { run + 1 } else { 0 };
                        last = std::time::Instant::now();
                        if let (true, &[0x96, k @ 0..=0x15, v]) = (flx10, m) {
                            if colours < 60 { colours += 1; crate::log::note(format!("Color FX button 96 {k:02X} {v:02X}{}", if run > 8 { ", a report" } else { "" })); }
                            if run > 8 { s.relight = true; return; }
                        }
                        if s.changed != seen { seen = s.changed; mine = s.own(&port_name); let t = s.turns.get(&port_name).copied(); prs = parser(&port_name, &mine, t); }
                        if let (Some(c), &[st, k, v, ..]) = (&mut s.counting, m) { if wheels.contains(&(st, k)) { if c.0.is_empty() { c.0 = port_name.clone(); } if c.0 == port_name { c.1 += v as f64 - 64.0; } return; } }
                        if let &[st, k, v, ..] = m {
                            // Pad mode, page and deck buttons change what the pads show.
                            if ddj && (0x90..=0x93).contains(&st) && v > 0 {
                                let d = (st & 3) as usize;
                                if let Some(i) = PAD_MODES.iter().position(|x| *x == k).filter(|_| pads) { s.modes[d] = i as u8; s.relight = true; }
                                if flx10 && (0x24..=0x33).contains(&k) { s.paged = true; let p = s.pad_mode(d).1 as i32; s.set_page(d, if k >= 0x2C { p + 1 } else { p - 1 }); }
                                if k == 0x3C || k == 0x72 { s.relight = true; }
                            }
                            let own = mine.iter().any(|c| c.status == st && c.data == k);
                            if pads && (0x97..=0x9E).contains(&st) && k < 0x80 && s.learn.is_none() && !own {
                                let d = ((st - 0x97) / 2) as usize;
                                // On the FLX10 the mode may have been chosen on screen: the pads do what they show.
                                if !flx10 { s.modes[d] = k >> 4; }
                                if flx10 && !s.paged && v > 0 { s.pad_half(d, k >> 3 & 1); }
                                let (mode, page) = s.pad_mode(d);
                                let mut a = pad_action(mode, page, d, (k & 7) as usize);
                                // SHIFT deletes hot cues; elsewhere it does nothing.
                                if (st - 0x97) % 2 == 1 { a = match a { Some(Action::HotCue(d, i)) => Some(Action::ClearHotCue(d, i)), _ => None }; }
                                // Letting go belongs to what was pressed, even if the mode has changed since.
                                let pad = ((st - 0x97) & 6 | 1, k & 7);
                                if v > 0 { if let Some(a) = a { held.insert(pad, a); } } else { a = held.remove(&pad); }
                                if v > 0 && a.is_some() { let _ = tx.send(Input::Act(Action::Layer(d), 1.0)); }
                                pressed = a.map(|a| Input::Act(a, (v > 0) as u8 as f64));
                                handled = true;
                            }
                            if st < 0xF0 && !(st & 0xF0 == 0xB0 && matches!(k, 0x21..=0x23)) {
                                if s.log.len() >= 12 { s.log.pop_front(); }
                                s.log.push_back(format!("{st:02X} {k:02X} {v:02X}"));
                            }
                        }
                        if handled {
                            drop(s);
                            if let Some(l) = diary.line(m, pressed.as_ref().and_then(does).or(Some("a pad without a function".into()))) { crate::log::note(l); }
                            if let Some(i) = pressed { let _ = tx.send(i); }
                            return;
                        }
                        if let Some(a) = s.learn {
                            if m.len() >= 3 { s.last = format!("{:02X} {:02X} {:02X}", m[0], m[1], m[2]); }
                            if let Some(b) = prs.learn(m, a) {
                                s.custom.retain(|c| (c.status, c.data) != (b.status, b.data));
                                s.custom.push(b);
                                s.learn = None;
                                s.mark_changed();
                            }
                            return;
                        }
                        let own = mine.iter().any(|c| c.status == m[0] && m.get(1) == Some(&c.data));
                        drop(s);
                        let i = prs.parse(m);
                        if let Some(l) = diary.line(m, i.as_ref().and_then(does)) { crate::log::note(l); }
                        if let Some(i) = i {
                            if let (Some(d), true) = (hand_on(m, &i), ddj && !own) { let _ = tx.send(Input::Act(Action::Layer(d), 1.0)); }
                            let _ = tx.send(i);
                        }
                    };
                    let c = mi.connect(&port, "spectredeck-in", cb, ());
                    if let Err(e) = &c { if refused.insert(name.clone()) { crate::log::note(format!("Controller {name} could not be opened: {e}. Perhaps another program uses it")); } }
                    if let Ok(c) = c {
                        refused.remove(&name);
                        { let p = profile(&name); crate::log::note(format!("Controller connected: {name}, {} known controls, xdj {}, flx10 {}, {} steps per turn", p.binds.len(), p.xdj, p.flx10, p.steps)); }
                        ins.insert(name.clone(), c);
                        if let (Ok(mo), false) = (midir::MidiOutput::new("SpectreDeck"), profile(&name).binds.is_empty()) {
                            // Windows numbers inputs and outputs differently ("1- DDJ-FLX4").
                            let stem = |s: &str| s.trim_end_matches(|c: char| c.is_ascii_digit() || c == ' ' || c == ':').to_string();
                            let p = mo.ports().into_iter().find(|p| mo.port_name(p).map_or(false, |n| n == name || stem(&n) == stem(&name)));
                            if p.is_none() { crate::log::note(format!("Controller {name} has no MIDI input for lights")); }
                            if let Some(c) = p.and_then(|p| mo.connect(&p, "spectredeck-out").ok()) {
                                let mut c = Wire { c, health: Health::default() };
                                // Asks a DDJ-FLX4 to report where its knobs and faders stand (found by the Mixxx project).
                                if name.contains("FLX4") { c.send(&[0xF0, 0x00, 0x40, 0x05, 0x00, 0x00, 0x04, 0x05, 0x00, 0x50, 0x02, 0xF7]); }
                                let p = profile(&name);
                                waves = false;
                                outs.insert(name.clone(), (Look { step: if name.to_uppercase().contains("DDJ-REV") { 2 } else { 1 }, xdj: p.xdj, colours: p.colours, flx10: p.flx10, pads: p.pads, lights: p.lights.clone() }, Painter::default(), c));
                            }
                        }
                    }
                }
                let mut s = shared.lock();
                s.names = ins.keys().cloned().collect();
                // A player beside another controller, which has decks 1 and 2 in its hands.
                let gear: Vec<(String, bool)> = s.names.iter().map(|n| (n.clone(), profile(n))).filter(|p| !p.1.binds.is_empty()).map(|p| (p.0, p.1.player)).collect();
                if gear.iter().any(|g| !g.1) { for g in gear.iter().filter(|g| g.1) { if !s.decks.contains_key(&g.0) { s.decks.insert(g.0.clone(), 2); crate::log::note(format!("{} plays deck 3", g.0)); } } }
                let kinds: Vec<bool> = s.names.iter().map(|n| profile(n)).filter(|p| p.pads).map(|p| p.flx10).collect();
                SHORT_LOOPS_FIRST.store(kinds.is_empty() || kinds.contains(&true), Relaxed);
                s.lit = outs.keys().cloned().collect();
                // Everything again every two seconds, so a light can never stay wrong.
                s.relight = true;
            }
            let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
            {
                // A player shows its own deck, on its own channel, and either may have changed.
                let s = shared.lock();
                for (n, (look, painter, _)) in outs.iter_mut().filter(|o| is_player(o.0)) {
                    let ch = s.channels.get(n).copied().unwrap_or(0);
                    let d = s.decks.get(n).copied().filter(|d| *d < DECKS).unwrap_or((ch as usize).min(DECKS - 1));
                    let l = player_lights(d, ch);
                    if *look.lights != l { look.lights = Arc::new(l); painter.sent.clear(); }
                }
            }
            loop {
                match lights.recv_deadline(until) {
                    Ok(p) => {
                        let camelot;
                        let (modes, again, test) = {
                            let mut s = shared.lock();
                            let modes: [(u8, u8); DECKS] = std::array::from_fn(|d| { let (m, p) = s.pad_mode(d); (m as u8, p as u8) });
                            camelot = s.camelot;
                            (modes, std::mem::take(&mut s.relight), s.test.map_or(false, |t| t > std::time::Instant::now()))
                        };
                        frame += 1;
                        let open = link.open.load(Relaxed);
                        let rb = link.rekordbox.load(Relaxed);
                        let beat = open && alive.elapsed().as_millis() >= if rb { 190 } else { 340 };
                        if beat { alive = std::time::Instant::now(); }
                        let mut switched = false;
                        if !open { hello = 0; } else if beat { hello = hello.saturating_add(1); }
                        // rekordbox lets itself be known for a while before it switches the displays over.
                        let wait = rb && open && !waves && hello < 6;
                        let panel = (again || p.fx != shown_fx).then(|| { shown_fx = p.fx.clone(); fx_text(&p.fx) });
                        for (look, painter, c) in outs.values_mut() {
                            if look.flx10 && wait { if beat { c.send(&screens::ALIVE_RB); } }
                            else if look.flx10 && (open != waves || beat) {
                                c.send(if open == waves { if rb { &screens::ALIVE_RB } else { &screens::ALIVE } } else if open { &screens::ENTER } else { &screens::LEAVE });
                                if open != waves { switched = true; painter.sent.clear(); if rb && open { for m in screens::greet_rb() { c.send(&m); } } }
                                // Once more a little later, as rekordbox does.
                                if rb && open && waves && hello == 10 { for m in screens::greet_rb() { c.send(&m); } }
                            }
                            if again { painter.sent.clear(); }
                            if let (true, Some(t)) = (look.flx10, &panel) { for m in t { c.send(m); } }
                            if look.flx10 { let mut o = vec![]; painter.put(&mut o, 0x9F, 0x5B, if camelot { 0x7F } else { 0 }); for m in o { c.send(&m); } }
                            for m in painter.paint(&p, look, &modes, frame % 4 == 0 || again, open, test) { c.send(&m); }
                        }
                        for n in outs.iter().filter(|o| o.1.2.health.dead()).map(|o| o.0.clone()).collect::<Vec<_>>() {
                            crate::log::note(format!("Controller {n} no longer takes messages, connecting again"));
                            outs.remove(&n);
                            ins.remove(&n);
                        }
                        if switched { waves = open; if open { link.gate.fetch_add(1, Relaxed); } }
                    }
                    Err(crossbeam_channel::RecvTimeoutError::Timeout) => break,
                    Err(_) => return,
                }
            }
        }
    };
    let _ = std::thread::Builder::new().name("midi".into()).spawn(run);
}
impl Shared {
    /// Modes and pages of all pads, to remember them.
    pub fn pads(&self) -> Pads { Pads { modes: self.modes, pages: self.pages.0 } }
    pub fn set_pads(&mut self, p: &Pads) {
        for d in 0..DECKS {
            self.modes[d] = p.modes[d].min(7);
            for m in 0..8 { self.pages.0[d][m] = p.pages[d][m].min(pad_pages(m).0 - 1); }
        }
        self.relight = true;
    }
    /// Pad mode and page of a deck.
    pub fn pad_mode(&self, d: usize) -> (usize, usize) { let m = self.modes[d] as usize; (m, self.pages.0[d][m] as usize) }
    /// Some pad modes tell their page only by the pads' numbers: the lower or the
    /// upper half. The unit starts with the lower one whatever we remember, so
    /// only a change says that somebody turned the page.
    fn pad_half(&mut self, d: usize, half: u8) {
        let m = self.modes[d] as usize;
        if self.halves[d][m].replace(half).map_or(false, |old| old != half) { self.set_page(d, (pad_pages(m).1 + half) as i32); }
    }
    pub fn set_page(&mut self, d: usize, page: i32) {
        let m = self.modes[d] as usize;
        self.pages.0[d][m] = page.clamp(0, pad_pages(m).0 as i32 - 1) as u8;
        self.relight = true;
    }
    pub fn mark_changed(&mut self) { self.changed = self.changed.wrapping_add(1); }
    /// All of your own assignments for a port: the ones made here win.
    fn own(&self, port: &str) -> Vec<Bind> {
        let rb = self.rb.iter().filter(|r| self.rb_on && r.0 == port).flat_map(|r| r.2.binds.iter().copied());
        merged(rb.collect(), &self.custom)
    }
    pub fn relight(&mut self) { self.relight = true; }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_log_shows_what_each_control_does() {
        let mut d = Diary::default();
        assert_eq!(d.line(&[0x90, 0x0B, 0x7F], Some("Play(0)".into())).unwrap(), "90 0B 7F -> Play(0)");
        assert_eq!(d.line(&[0x90, 0x0B, 0x00], Some("Play(0)".into())), None, "known ones once");
        let n = (0..100).filter(|i| d.line(&[0xB0, 0x44, *i], None).is_some()).count();
        assert_eq!(n, 6, "unknown ones a few times, to see how they count");
        assert!(d.line(&[0xF8], None).is_none() && d.line(&[], None).is_none() && d.line(&[0x90], None).is_none());
        assert!(d.line(&[0xF0, 1, 2, 0xF7], None).unwrap().starts_with("F0 01 02 F7"));
    }
    #[test]
    fn a_player_shows_its_own_deck_on_its_own_channel() {
        let p = profile("XDJ-700 MIDI");
        let look = Look { step: 1, xdj: p.xdj, colours: p.colours, flx10: false, pads: p.pads, lights: Arc::new(player_lights(2, 0)) };
        let mut l = Panel::default();
        l.lamps = vec![(Action::Play(0), Glow::Off), (Action::Play(2), Glow::On), (Action::Sync(2), Glow::Off)];
        l.pads[2] = PadState { on: true, hot: std::array::from_fn(|i| (i == 1).then_some([255, 0, 0])), looping: None, key: 0 };
        let out = Painter::default().paint(&l, &look, &[(0, 0); DECKS], false, false, false);
        assert!(out.contains(&[0x90, 0x00, 0x7F]) && out.contains(&[0x90, 0x1F, 0]) && out.contains(&[0x90, 0x19, 0x7F]) && out.contains(&[0x90, 0x18, 0]), "{out:?}");
        assert!(out.iter().all(|m| m[0] == 0x90), "nothing about the other decks");
    }
    #[test]
    fn a_dead_connection_is_noticed() {
        let mut h = Health::default();
        for _ in 0..1000 { h.sent(false); }
        assert!(!h.dead(), "a unit that never took lights is left in peace");
        h.sent(true);
        for _ in 0..100 { for ok in [false, false, false, true] { h.sent(ok); assert!(!h.dead(), "single failures mean nothing"); } }
        for _ in 0..12 { h.sent(false); }
        assert!(h.dead());
    }
    #[test]
    fn messages() {
        let mut p = parser("DDJ-FLX4 MIDI 1", &[], None);
        assert!(matches!(p.parse(&[0x91, 0x0B, 0x7F]), Some(Input::Act(Action::Play(1), v)) if v == 1.0));
        assert!(p.parse(&[0xB0, 0x13, 0x7F]).is_none());
        assert!(matches!(p.parse(&[0xB0, 0x33, 0x7F]), Some(Input::Hw(Action::Mix(5), v)) if v == 1.0));
        p.parse(&[0xB1, 0x00, 0x40]);
        assert!(matches!(p.parse(&[0xB1, 0x20, 0x00]), Some(Input::Hw(Action::Tempo(1), v)) if v.abs() < 1e-3));
        assert!(matches!(p.parse(&[0xB0, 0x22, 0x43]), Some(Input::Act(Action::JogScratch(0), v)) if v == 3.0));
        assert!(matches!(p.parse(&[0x99, 0x02, 0x7F]), Some(Input::Act(Action::HotCue(1, 2), _))));
        assert!(matches!(p.parse(&[0x90, 0x4D, 0x7F]), Some(Input::Act(Action::LoopToggle(0), _))));
        assert!(p.parse(&[0xF8]).is_none());
        let mut p = parser("DDJ-FLX10", &[], None);
        assert!(matches!(p.parse(&[0x90, 0x11, 0x7F]), Some(Input::Act(Action::LoopOutDouble(0), _))));
        assert!(matches!(p.parse(&[0x91, 0x53, 0x7F]), Some(Input::Act(Action::MemCall(1, 1), _))));
        assert!(matches!(p.parse(&[0x91, 0x14, 0x7F]), Some(Input::Act(Action::LoopToggle(1), _))));
        assert!(matches!(p.parse(&[0x90, 0x5E, 0x7F]), Some(Input::Act(Action::BeatJump(0, k), _)) if k == -4.0));
        assert!(matches!(p.parse(&[0x92, 0x3C, 0x7F]), Some(Input::Act(Action::Layer(2), v)) if v == 1.0));
        assert!(matches!(p.parse(&[0x9D, 0x01, 0x7F]), Some(Input::Act(Action::HotCue(3, 1), _))));
        let mut p = parser("DDJ-FLX6", &[], None);
        assert!(matches!(p.parse(&[0x93, 0x4D, 0x7F]), Some(Input::Act(Action::ReloopExit(3), _))));
        assert!(matches!(p.parse(&[0x90, 0x53, 0x7F]), Some(Input::Act(Action::CallOrScale(0, 1), _))));
        p.parse(&[0xB6, 0x1A, 0x40]);
        assert!(matches!(p.parse(&[0xB6, 0x3A, 0x00]), Some(Input::Hw(Action::Mix(i), _)) if i == mix_id(3, Param::Filter)));
        let mut p = parser("XDJ-RX3", &[], None);
        assert!(matches!(p.parse(&[0x91, 0x00, 0x7F]), Some(Input::Act(Action::Play(1), _))));
        assert!(matches!(p.parse(&[0xB4, 0x07, 0x7F]), Some(Input::Hw(Action::Mix(i), _)) if i == mix_id(1, Param::High)));
    }
    #[test]
    fn older_and_serato_models_number_their_pads_deck_by_deck() {
        let does = |port: &str, m: [u8; 3]| match parser(port, &[], None).parse(&m) { Some(Input::Act(a, _)) => Some(a), _ => None };
        for port in ["PIONEER DDJ-SX", "DDJ-SX2", "DDJ-SX3", "PIONEER DDJ-SR", "DDJ-SR2", "PIONEER DDJ-SB", "DDJ-SB2", "DDJ-SB3", "DDJ-SZ", "DDJ-RX", "DDJ-RZ", "DDJ-RB", "DDJ-RR", "DDJ-1000SRT"] {
            assert_eq!(does(port, [0x98, 0x02, 0x7F]), Some(Action::HotCue(1, 2)), "{port}");
            assert_eq!(does(port, [0x98, 0x0A, 0x7F]), Some(Action::ClearHotCue(1, 2)), "{port}");
            assert!(!profile(port).pads);
        }
        for port in ["DDJ-FLX6", "DDJ-1000", "DDJ-REV1", "DDJ-400", "DDJ-GRV6"] {
            assert_eq!(does(port, [0x99, 0x02, 0x7F]), Some(Action::HotCue(1, 2)), "{port}");
            assert_eq!(does(port, [0x98, 0x02, 0x7F]), Some(Action::ClearHotCue(0, 2)), "{port}");
        }
        assert_eq!(does("DDJ-SX3", [0x91, 0x5D, 0x7F]), Some(Action::Sync(1)));
        assert_eq!(does("DDJ-SB3", [0x91, 0x5C, 0x7F]), Some(Action::Quantize(1)));
        assert_eq!(does("DDJ-REV1", [0x99, 0x10, 0x7F]), Some(Action::BeatLoop(1, 0.25)));
        assert_eq!(does("DDJ-REV1", [0x97, 0x43, 0x7F]), Some(Action::BeatJump(0, 2.0)));
        assert_eq!(does("DDJ-FLX4", [0x90, 0x3D, 0x7F]), Some(Action::MemSet(0)));
    }
    #[test]
    fn other_gear_does_nothing_by_itself() {
        for port in ["TouchOSC Bridge", "nanoKONTROL2", "DJM-900NXS2"] { assert!(profile(port).binds.is_empty(), "{port}"); }
        assert!(is_player("XDJ-700 MIDI") && !is_player("DDJ-FLX10") && !is_player("XDJ-XZ"));
    }
    #[test]
    fn lights_follow_the_official_list() {
        let look = Look { step: 1, xdj: false, colours: false, flx10: false, pads: false, lights: Arc::new(vec![(Action::Play(1), 0x91, 0x0B), (Action::HotCue(1, 2), 0x98, 0x02), (Action::Sync(0), 0x90, 0x5D)]) };
        let mut p = Panel::default();
        p.pads[1].on = true;
        p.pads[1].hot[2] = Some([255, 0, 0]);
        p.lamps = vec![(Action::Play(1), Glow::On)];
        let out = Painter::default().paint(&p, &look, &[(0, 0); DECKS], true, false, false);
        assert_eq!(out, [[0x91, 0x0B, 0x7F], [0x98, 0x02, 0x7F]]);
    }
    #[test]
    fn a_single_player_plays_the_deck_of_its_channel() {
        let mut p = parser("XDJ-700", &[], None);
        assert!(matches!(p.parse(&[0x92, 0x00, 0x7F]), Some(Input::Act(Action::Play(2), v)) if v == 1.0));
        assert!(matches!(p.parse(&[0x91, 0x33, 0x7F]), Some(Input::Act(Action::LoadSelected(1), _))));
        assert!(matches!(p.parse(&[0xB3, 0x4F, 0x7E]), Some(Input::Act(Action::Browse, v)) if v == -2.0));
        let mut wheel = |k, v| match p.parse(&[0xB0, k, v]) { Some(Input::Act(_, x)) => x, _ => panic!() };
        // As in the manual: 0.06x to 4x on the top, 0.5x to 4x on the ring.
        for (k, v, x) in [(0x10, 64, 0.0), (0x10, 65, 0.063), (0x10, 127, 4.0), (0x10, 63, -0.063), (0x30, 64, 0.0), (0x30, 65, 0.5), (0x30, 127, 4.0), (0x30, 63, -0.5)] { assert!((wheel(k, v) - x).abs() < 0.001, "{k:02X} {v}"); }
        assert!(matches!(p.parse(&[0xB0, 0x1D, 0x00]), Some(Input::Hw(Action::Tempo(0), v)) if v == -1.0));
        assert!(matches!(p.parse(&[0xB0, 0x1D, 0x7F]), Some(Input::Hw(Action::Tempo(0), v)) if v == 1.0));
    }
    #[test]
    fn no_code_is_used_twice() {
        for name in ["DDJ-FLX10", "DDJ-FLX6-GT", "DDJ-FLX4", "DDJ-400", "DDJ-800", "DDJ-1000", "DDJ-SX3", "DDJ-SB3", "DDJ-REV1", "DDJ-1000SRT", "XDJ-RX3", "XDJ-700"] {
            let mut seen = std::collections::HashSet::new();
            for b in profile(name).binds {
                assert!(seen.insert((b.status, b.data)), "{name}: {b:?} bound twice");
                if b.kind == Kind::Fine { assert!(seen.insert((b.status, b.data + 32)), "{name}: {b:?} overlaps"); }
            }
        }
    }
    #[test]
    fn flx10_pads_show_cue_colours() {
        let look = Look { step: 1, xdj: false, colours: true, flx10: true, pads: true, lights: Default::default() };
        let mut p = Painter::default();
        let mut panel = Panel::default();
        for p in &mut panel.pads { p.on = true; }
        panel.pads[0].hot[0] = Some([40, 226, 20]);
        panel.pads[0].hot[9] = Some([224, 40, 35]);
        panel.pads[2].hot[7] = Some([224, 40, 35]);
        let mut modes = [(0, 0); DECKS];
        let m = p.paint(&panel, &look, &modes, true, false, false);
        let at = |m: &[[u8; 3]], s, k| m.iter().find(|x| x[0] == s && x[1] == k).map(|x| x[2]);
        assert_eq!(at(&m, 0x90, 0x1B), Some(0x7F), "hot cue mode must be lit, or the pads stay dark");
        assert_eq!(at(&m, 0x90, 0x20), Some(0));
        assert!((20..=24).contains(&at(&m, 0x97, 0).unwrap()), "green");
        assert!((40..=42).contains(&at(&m, 0x9B, 7).unwrap()), "red, deck 3");
        assert_eq!(at(&m, 0x97, 1), Some(0));
        assert_eq!(at(&m, 0x98, 0), at(&m, 0x97, 0), "same with SHIFT held");
        // Nothing changed: nothing sent. Next page: hot cue J is the second pad.
        assert!(p.paint(&panel, &look, &modes, true, false, false).is_empty());
        modes[0].1 = 1;
        let m = p.paint(&panel, &look, &modes, true, false, false);
        assert!((40..=42).contains(&at(&m, 0x97, 1).unwrap()) && at(&m, 0x97, 0) == Some(0));
        for (c, lo, hi) in [([255, 0, 0], 41, 41), ([255, 128, 0], 36, 38), ([255, 255, 0], 29, 29), ([0, 255, 255], 16, 17), ([0, 0, 255], 1, 1), ([255, 18, 123], 46, 53), ([180, 50, 255], 58, 62), ([255, 255, 255], 127, 127)] {
            let n = pad_number(c); assert!((lo..=hi).contains(&n), "{c:?} -> {n}");
        }
    }
    #[test]
    fn keys() {
        for (k, n) in [("8B", 1), ("8A", 2), ("C", 1), ("Am", 2), ("3B", 3), ("Db", 3), ("Bbm", 4), ("1A", 24), ("Abm", 24), ("", 0), ("13A", 0)] { assert_eq!(key_number(k), n, "{k}"); }
    }
    #[test]
    fn browser_buttons() {
        let mut p = parser("DDJ-FLX10", &[], None);
        assert!(matches!(p.parse(&[0x96, 0x65, 0x7F]), Some(Input::Act(Action::Back, _))));
        assert!(matches!(p.parse(&[0xB6, 0x64, 0x7F]), Some(Input::Act(Action::Zoom, v)) if v == -1.0));
        assert!(matches!(p.parse(&[0x91, 0x5C, 0x7F]), Some(Input::Act(Action::Leader(1), _))));
    }
    #[test]
    fn deck_keys_and_pad_modes() {
        let mut p = parser("DDJ-FLX10", &[], None);
        assert!(matches!(p.parse(&[0x92, 0x35, 0x7F]), Some(Input::Act(Action::Quantize(2), _))));
        assert!(matches!(p.parse(&[0x91, 0x1A, 0x7F]), Some(Input::Act(Action::KeyLock(1), _))));
        let v = |m, p| -> Vec<String> { (0..8).map(|i| pad_action(m, p, 0, i).map_or("-".into(), |a| format!("{a:?}"))).collect() };
        assert_eq!(v(2, 0)[2..4], ["BeatJump(0, -0.125)", "BeatJump(0, 0.125)"]);
        assert_eq!(v(2, 1)[..2], ["BeatJump(0, -1.0)", "BeatJump(0, 1.0)"]);
        assert_eq!(v(2, 2)[6..], ["BeatJump(0, -128.0)", "BeatJump(0, 128.0)"]);
        assert_eq!((v(6, 0)[0].as_str(), v(6, 0)[7].as_str(), v(6, 1)[0].as_str(), v(6, 1)[7].as_str()), ("BeatLoop(0, 0.015625)", "BeatLoop(0, 2.0)", "BeatLoop(0, 4.0)", "BeatLoop(0, 512.0)"));
        assert_eq!((v(7, 1)[1].as_str(), v(7, 2)[4].as_str(), v(7, 0)[1].as_str(), v(0, 1)[7].as_str()), ("KeyShift(0, 5)", "KeyShift(0, -8)", "-", "HotCue(0, 15)"));
        // Showing waveforms, the displays get no more numbers over MIDI.
        let look = Look { step: 1, xdj: false, colours: true, flx10: true, pads: true, lights: Default::default() };
        let m = Painter::default().paint(&Panel::default(), &look, &[(2, 1), (0, 0), (0, 0), (0, 0)], true, true, false);
        assert!(m.iter().all(|x| x[0] != 0xBF && x[0] != 0x9F));
        assert!(m.contains(&[0x90, 0x20, 0x7F]) && m.contains(&[0x90, 0x1B, 0]) && m.contains(&[0x91, 0x1B, 0x7F]));
    }
    #[test]
    fn effect_section() {
        // As captured from rekordbox: "LOW CUT ECHO" at 120.00 BPM (0x2EE0).
        let t = fx_text(&("LOW CUT ECHO".into(), "1".into(), 120.0));
        assert_eq!(t[0][9..30], [0x00, 0x0A, 0x00, 0x28, 0x00, 0x26, 0x00, 0x18, 0x3D, 0x3A, 0x05, 0x64, 0x50, 0x2A, 0x54, 0x40, 0x14, 0x1A, 0x04, 0x69, 0x13]);
        assert_eq!((t[0].len(), t[1].len(), t[2].len()), (54, 18, 20));
        assert_eq!(t[2][9..19], [0x00, 0x0C, 0, 0, 2, 0xE, 0xE, 0, 0, 0]);
        assert_eq!(t[1][11], 0x31);
        let mut p = parser("DDJ-FLX10", &[], None);
        assert!(matches!(p.parse(&[0x96, 0x05, 0x7F]), Some(Input::Act(Action::ColorState(5), _))));
        assert!(matches!(p.parse(&[0x94, 0x2B, 0x7F]), Some(Input::Act(Action::FxType(11), _))));
        assert!(matches!(p.parse(&[0x94, 0x14, 0x7F]), Some(Input::Act(Action::FxCh(4), _))));
        p.parse(&[0xB4, 0x02, 0x40]);
        assert!(matches!(p.parse(&[0xB4, 0x22, 0x00]), Some(Input::Hw(Action::Mix(FX_LEVEL), _))));
    }
    #[test]
    fn the_deck_you_touch_comes_to_the_front() {
        let mut p = parser("DDJ-FLX6", &[], None);
        let mut on = |m: [u8; 3]| p.parse(&m).and_then(|i| hand_on(&m, &i));
        assert_eq!(on([0x92, 0x0B, 0x7F]), Some(2)); // PLAY on deck 3
        assert_eq!(on([0x90, 0x36, 0x7F]), Some(0)); // the platter of deck 1
        assert_eq!(on([0x92, 0x0B, 0x00]), None);
        assert_eq!(on([0x92, 0x54, 0x7F]), None); // headphone cue belongs to the mixer
        assert_eq!(on([0xB2, 0x13, 0x40]), None); // so do the faders
    }
    #[test]
    fn the_remembered_pad_page_survives_the_first_pad() {
        let mut s = Shared::default();
        let mut p = Pads::default();
        p.modes[0] = 2; p.pages[0][2] = 2;
        s.set_pads(&p);
        // The unit has just been switched on and speaks of its first half.
        s.pad_half(0, 0);
        assert_eq!(s.pad_mode(0), (2, 2));
        s.pad_half(0, 0);
        assert_eq!(s.pad_mode(0), (2, 2));
        // Turned on the unit itself, without a message of its own.
        s.pad_half(0, 1); s.pad_half(0, 0);
        assert_eq!(s.pad_mode(0), (2, 1));
    }
}
