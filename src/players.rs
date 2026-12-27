//! Pioneer's single players over HID, their other way of talking to a computer.
//! It is finer than their MIDI: exact wheel positions and 2000 tempo steps.
//!
//! This only ever listens. It writes nothing to the player and does not answer
//! when one asks the computer to sign in as licensed software; it only says so.
//! The meaning of the bytes is documented for the CDJ-2000NXS2 by Swiftb0y
//! (CDJHidProtocol). Whether other players use the same layout is not known, so
//! this is a trial, and the log gets what is needed to find out.
use crate::control::{Action, Input};
use crate::model::DECKS;
use parking_lot::Mutex;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Players { pub want: AtomicBool, pub text: Mutex<String> }

/// Steps per turn of the CDJ-2000NXS2's wheel.
const STEPS: f64 = 9728.0;
const INPUT: u8 = 0x20;

/// Buttons as (byte, bit).
fn button(byte: usize, bit: u8, d: usize, delete: bool) -> Option<Action> {
    use Action::*;
    Some(match (byte, bit) {
        (2, 7) => Play(d), (2, 6) => Cue(d), (2, 5) => Search(d, 1), (2, 4) => Search(d, -1), (2, 2) => CallOrScale(d, -1), (2, 1) => CallOrScale(d, 1),
        (3, 7) => LoopIn(d), (3, 6) => LoopOut(d), (3, 5) => ReloopExit(d), (3, 1) => MemSet(d), (3, 0) => MemDelete(d),
        (4, 4) => JogTouch(d), (4, 3) => TempoRange(d), (4, 2) => KeyLock(d), (4, 1) => TempoReset(d),
        (5, 6) => Quantize(d), (5, 5) => Leader(d), (5, 4) => Sync(d), (5, 3) => LoadSelected(d), (5, 2) => Back,
        (8, 2..=7) => BeatLoop(d, 2f32.powi(bit as i32 - 2)), (9, 4) => BeatLoop(d, 0.25), (9, 3) => BeatLoop(d, 0.5),
        (13, 3..=7) => BeatJump(d, 2f32.powi(7 - bit as i32)), (14, 3..=7) => BeatJump(d, -2f32.powi(7 - bit as i32)),
        (15, _) => { let i = 7 - bit as usize; if delete { ClearHotCue(d, i) } else { HotCue(d, i) } }
        _ => return None,
    })
}
/// Turns reports into what they mean.
#[derive(Default)]
pub struct Reader { last: Option<Vec<u8>>, /** What each held button started. */ held: Vec<((usize, u8), Action)>, /** Wheel steps of the last report. */ pub turned: f64 }
impl Reader {
    pub fn read(&mut self, r: &[u8], deck: usize, steps: f64) -> Vec<Input> {
        let mut out = vec![];
        self.turned = 0.0;
        if r.len() < 0x1D || r[1] != INPUT { return out; }
        // Units with several decks count them from 1.
        let d = match (r[0] >> 4) as usize { 0 => deck, n => n - 1 };
        if d >= DECKS { return out; }
        let Some(old) = self.last.replace(r.to_vec()).filter(|o| o.len() == r.len() && o[0] == r[0]) else { return out };
        for byte in [2, 3, 4, 5, 8, 9, 13, 14, 15] {
            for bit in 0..8u8 {
                let (was, is) = (old[byte] >> bit & 1, r[byte] >> bit & 1);
                if was == is { continue; }
                if is == 1 {
                    if let Some(a) = button(byte, bit, d, r[6] & 4 != 0) { self.held.push(((byte, bit), a)); out.push(Input::Act(a, 1.0)); }
                } else if let Some(i) = self.held.iter().position(|h| h.0 == (byte, bit)) { out.push(Input::Act(self.held.swap_remove(i).1, 0.0)); }
            }
        }
        let word = |r: &[u8], i: usize| u16::from_le_bytes([r[i], r[i + 1]]);
        // Positions without an end: only the way since the last report counts.
        let way = |i: usize| word(r, i).wrapping_sub(word(&old, i)) as i16 as f64;
        let turn = way(0x17);
        if turn != 0.0 && turn.abs() < STEPS / 2.0 { self.turned = turn; out.push(Input::Act(Action::JogScratch(d), turn * 720.0 / steps)); }
        let browse = way(0x13);
        if browse != 0.0 && browse.abs() < 64.0 { out.push(Input::Act(Action::Browse, browse)); }
        let tempo = word(r, 0x15);
        if tempo != word(&old, 0x15) && (tempo as i16).unsigned_abs() <= 1000 { out.push(Input::Hw(Action::Tempo(d), tempo as i16 as f64 / 1000.0)); }
        // The needle strip, while touched.
        if r[4] & 1 == 1 && (old[4] & 1 == 0 || word(r, 0x1B) != word(&old, 0x1B)) && word(r, 0x1B) < 600 { out.push(Input::Act(Action::Needle(d), (word(r, 0x1B) as f64 / 599.0).max(0.004))); }
        out
    }
    /// Lets go of everything, when the player disappears.
    pub fn release(&mut self) -> Vec<Input> { self.last = None; self.held.drain(..).map(|h| Input::Act(h.1, 0.0)).collect() }
}

/// Writes down which bytes change, few enough lines to send around.
#[derive(Default)]
pub struct Watch { seen: Vec<((u8, usize), Vec<u8>)>, counts: std::collections::HashMap<(u8, usize), u32>, busy: std::collections::BTreeMap<(u8, usize), (u32, u8, u8, u8)>, lines: usize, told: Option<Instant> }
impl Watch {
    pub fn see(&mut self, r: &[u8], now: Instant) -> Vec<String> {
        let mut out = vec![];
        let hex = |r: &[u8]| r.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" ");
        if r.len() < 2 { return out; }
        let kind = (r[1], r.len());
        match self.seen.iter_mut().find(|s| s.0 == kind) {
            None => {
                if self.seen.len() < 24 { self.seen.push((kind, r.to_vec())); out.push(format!("first report of type {:02X}, {} bytes: {}", r[1], r.len(), hex(&r[..r.len().min(64)]))); }
            }
            Some((_, old)) => {
                let mut few = vec![];
                for i in (0..r.len()).filter(|i| r[*i] != old[*i]) {
                    let n = self.counts.entry((r[1], i)).or_insert(0);
                    *n += 1;
                    if *n <= 6 { few.push(format!("{i:02X}: {:02X}>{:02X}", old[i], r[i])); }
                    else { let b = self.busy.entry((r[1], i)).or_insert((0, 255, 0, 0)); *b = (b.0 + 1, b.1.min(r[i]), b.2.max(r[i]), r[i]); }
                }
                old.copy_from_slice(r);
                if !few.is_empty() { out.push(format!("type {:02X}, byte {}", r[1], few.join(", "))); }
            }
        }
        if self.told.map_or(true, |t| now.duration_since(t) > Duration::from_secs(2)) {
            self.told = Some(now);
            if !self.busy.is_empty() { out.push(format!("often: {}", std::mem::take(&mut self.busy).iter().map(|(k, b)| format!("{:02X}/{:02X} {}x {:02X}..{:02X} now {:02X}", k.0, k.1, b.0, b.1, b.2, b.3)).collect::<Vec<_>>().join(", "))); }
        }
        let room = 180usize.saturating_sub(self.lines);
        out.truncate(room);
        self.lines += out.len();
        out
    }
}

/// Single players only: the all-in-ones say everything over MIDI.
#[cfg_attr(not(windows), allow(dead_code))]
fn ours(product: &str) -> bool { let p = product.to_uppercase(); p.contains("CDJ") || ["XDJ-700", "XDJ-1000"].iter().any(|n| p.contains(n)) }

#[cfg(not(windows))]
pub fn start(_: std::sync::Arc<Players>, _: crate::midi::MidiShared, _: crossbeam_channel::Sender<Input>) {}
#[cfg(windows)]
pub fn start(p: std::sync::Arc<Players>, midi: crate::midi::MidiShared, send: crossbeam_channel::Sender<Input>) {
    use std::sync::atomic::Ordering::Relaxed;
    let _ = std::thread::Builder::new().name("players".into()).spawn(move || {
        let say = |s: String| { let mut t = p.text.lock(); if *t != s { crate::log::note(format!("HID player: {s}")); *t = s; } };
        let mut api = None;
        loop {
            std::thread::sleep(Duration::from_millis(700));
            if !p.want.load(Relaxed) { api = None; p.text.lock().clear(); continue; }
            if api.is_none() { api = hidapi::HidApi::new().ok(); }
            let Some(a) = &mut api else { say("Windows gave no access".into()); continue };
            a.reset_devices().ok();
            for maker in [0x2B73, 0x08E4] { a.add_devices(maker, 0).ok(); }
            let found: Vec<_> = a.device_list().filter(|i| ours(i.product_string().unwrap_or(""))).cloned().collect();
            if found.is_empty() { say("No XDJ or CDJ found over HID".into()); continue; }
            let mut open = vec![];
            for i in &found {
                let what = format!("{} {:04X}:{:04X}, connection {}, usage {:04X}/{:04X}", i.product_string().unwrap_or("?").trim(), i.vendor_id(), i.product_id(), i.interface_number(), i.usage_page(), i.usage());
                match i.open_device(a) {
                    Ok(d) => { crate::log::note(format!("HID player: listening to {what}")); let _ = d.set_blocking_mode(false); open.push((i.product_string().unwrap_or("?").trim().to_string(), d, Reader::default(), Watch::default())); }
                    Err(e) => crate::log::note(format!("HID player: {what} could not be opened: {e}")),
                }
            }
            if open.is_empty() { say("Found, but another program is using it".into()); std::thread::sleep(Duration::from_secs(3)); continue; }
            let names = open.iter().map(|o| o.0.clone()).collect::<Vec<_>>().join(", ");
            say(format!("{names}: found, silent so far"));
            let (mut known, mut other, mut asks) = (0u64, 0u64, false);
            let mut look = Instant::now();
            'listen: while p.want.load(Relaxed) {
                let mut idle = true;
                for (name, dev, reader, watch) in &mut open {
                    let mut b = [0u8; 1024];
                    let n = match dev.read(&mut b) { Ok(n) => n, Err(e) => { say(format!("{name}: connection lost ({e})")); break 'listen; } };
                    if n == 0 { continue; }
                    idle = false;
                    let r = &b[..n];
                    for l in watch.see(r, Instant::now()) { crate::log::note(format!("HID {l}")); }
                    // The first step of the sign-in comes from the player.
                    match r.get(1) { Some(&INPUT) => { known += 1; if known == 1 { midi.lock().hid = true; } } Some(0x11) => { asks = true; other += 1; } _ => other += 1 }
                    let steps = midi.lock().turns.get(name.as_str()).copied().unwrap_or(STEPS);
                    let deck = midi.lock().decks.iter().find(|x| x.0.contains(name.as_str())).map_or(0, |x| *x.1);
                    let deck = if deck < DECKS { deck } else { 0 };
                    let acts = reader.read(r, deck, steps);
                    // While the wheel is being measured it moves nothing.
                    if let Some(c) = &mut midi.lock().counting {
                        if reader.turned != 0.0 { if c.0.is_empty() { c.0 = name.clone(); } if c.0 == *name { c.1 += reader.turned; } }
                        continue;
                    }
                    for i in acts { let _ = send.send(i); }
                }
                if idle { std::thread::sleep(Duration::from_millis(1)); }
                if look.elapsed() > Duration::from_millis(500) {
                    look = Instant::now();
                    if known > 0 { say(format!("{names}: working, its controls are understood")); }
                    else if asks { say(format!("{names}: wants the computer to sign in as licensed software first. SpectreDeck doesn't do that, please use USB MIDI")); }
                    else if other > 0 { say(format!("{names}: sends something we don't know yet. Please use every control once and send us the report")); }
                }
            }
            midi.lock().hid = false;
            for (_, _, r, _) in &mut open { for i in r.release() { let _ = send.send(i); } }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    fn blank() -> Vec<u8> { let mut r = vec![0u8; 64]; r[1] = INPUT; r }
    fn acts(v: Vec<Input>) -> Vec<(Action, f64)> { v.into_iter().map(|i| match i { Input::Act(a, v) | Input::Hw(a, v) => (a, v), _ => panic!() }).collect() }
    #[test]
    fn reports_become_controls() {
        let mut p = Reader::default();
        let mut r = blank();
        r[2] = 0x80;
        assert!(p.read(&r, 2, STEPS).is_empty(), "what is held at the start is no press");
        r[2] = 0;
        assert!(p.read(&r, 2, STEPS).is_empty());
        r[2] = 0x80;
        assert_eq!(acts(p.read(&r, 2, STEPS)), [(Action::Play(2), 1.0)]);
        r[2] = 0; r[15] = 0x20;
        assert_eq!(acts(p.read(&r, 2, STEPS)), [(Action::Play(2), 0.0), (Action::HotCue(2, 2), 1.0)]);
        // DELETE pressed meanwhile: letting go still ends what was started.
        r[15] = 0; r[6] = 4;
        assert_eq!(acts(p.read(&r, 2, STEPS)), [(Action::HotCue(2, 2), 0.0)]);
        r[15] = 0x80;
        assert_eq!(acts(p.read(&r, 2, STEPS)), [(Action::ClearHotCue(2, 0), 1.0)]);
        assert_eq!(acts(p.release()), [(Action::ClearHotCue(2, 0), 0.0)]);
    }
    #[test]
    fn the_wheel_counts_past_its_end() {
        let mut p = Reader::default();
        let mut r = blank();
        let mut at = |r: &mut Vec<u8>, i: usize, v: u16| { r[i..i + 2].copy_from_slice(&v.to_le_bytes()); acts(p.read(r, 0, STEPS)) };
        assert!(at(&mut r, 0x17, 65_500).is_empty());
        // A hundredth of a turn, over the end of the counter and back.
        let v = at(&mut r, 0x17, 61);
        assert!(v.len() == 1 && v[0].0 == Action::JogScratch(0) && (v[0].1 - 7.2).abs() < 0.05, "{v:?}");
        assert!(at(&mut r, 0x17, 65_500)[0].1 < -7.1);
        assert!(at(&mut r, 0x17, 20_000).is_empty(), "a jump is no turning");
        assert_eq!(at(&mut r, 0x15, 500), [(Action::Tempo(0), 0.5)]);
        assert_eq!(at(&mut r, 0x15, -1000i16 as u16), [(Action::Tempo(0), -1.0)]);
        assert_eq!(at(&mut r, 0x13, 0xFFFF), [(Action::Browse, -1.0)]);
    }
    #[test]
    fn other_reports_do_nothing_and_decks_may_be_numbered() {
        let mut p = Reader::default();
        let mut r = blank();
        r[1] = 0x11;
        assert!(p.read(&r, 0, STEPS).is_empty() && p.read(&[0, 0x20, 0x80], 0, STEPS).is_empty());
        let mut r = blank();
        r[0] = 0x20;
        p.read(&r, 0, STEPS);
        r[5] = 0x10;
        assert_eq!(acts(p.read(&r, 0, STEPS)), [(Action::Sync(1), 1.0)]);
        assert!(ours("XDJ-700") && ours("PIONEER CDJ-2000NXS2") && !ours("XDJ-XZ") && !ours("DDJ-FLX10") && !ours("XDJ-RX3"));
    }
    #[test]
    fn the_log_stays_short() {
        let (mut w, t) = (Watch::default(), Instant::now());
        let mut n = 0;
        for i in 0..60_000u32 {
            let mut r = blank();
            r[0x17] = i as u8; r[0x18] = (i >> 8) as u8;
            n += w.see(&r, t + Duration::from_millis(i as u64)).len();
        }
        assert!((10..60).contains(&n), "{n}");
        let mut r = blank();
        r[2] = 0x80;
        assert!(w.see(&r, t + Duration::from_secs(61))[0].contains("02: 00>80"));
    }
}
