//! Pioneer's single players over HID, their other way of talking to a computer.
//! It is finer than their MIDI: exact wheel positions and 2000 tempo steps.
//!
//! This listens. It writes to the player only while you run the light test, and does
//! not answer when one asks the computer to sign in as licensed software; it only says so.
//!
//! Two layouts are known. Reports of 20 bytes: the first CDJ-2000, 900 and 850,
//! worked out by Ilkka Tuohela and Sean M. Pappalardo for Mixxx; an XDJ-700 sends
//! the same, unasked (seen on a real one, December 2026). Reports of 64 bytes: the
//! CDJ-2000NXS2, documented by Swiftb0y (CDJHidProtocol).
//!
//! The player goes on sending MIDI meanwhile, which knows buttons that HID's older
//! layout has no name for. So the wheel and the tempo slider are taken from here,
//! the buttons from MIDI, and from here only if MIDI stays silent.
use crate::control::{Action, Input};
use crate::model::DECKS;
use parking_lot::Mutex;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Players { pub want: AtomicBool, pub text: Mutex<String>, /** The light test: asked for, and what it shows now. */ pub trial: AtomicBool, pub showing: Mutex<String> }

/// Steps per turn of the wheel: the older layout (Mixxx), and the CDJ-2000NXS2.
const OLD_STEPS: f64 = 6144.0;
const STEPS: f64 = 9728.0;
/// An XDJ-700's, measured once by hand over five turns.
#[cfg_attr(not(windows), allow(dead_code))]
const XDJ_700_STEPS: f64 = 7315.0;
const OLD: usize = 20;
const INPUT: u8 = 0x20;

/// What a unit takes, from its own description: number and size of each output report.
#[cfg_attr(not(windows), allow(dead_code))]
fn takes(desc: &[u8]) -> Vec<(u8, usize)> {
    let (mut out, mut i, mut id, mut size, mut count): (Vec<(u8, usize)>, _, _, _, _) = (vec![], 0, 0u8, 0usize, 0usize);
    while i < desc.len() {
        let b = desc[i];
        // Long items carry their own length and mean nothing to us.
        if b == 0xFE { i += 3 + desc.get(i + 1).copied().unwrap_or(0) as usize; continue; }
        let n = [0, 1, 2, 4][(b & 3) as usize];
        let v = desc.iter().skip(i + 1).take(n).rev().fold(0usize, |a, x| a << 8 | *x as usize);
        match b & 0xFC {
            0x74 => size = v,
            0x84 => id = v as u8,
            0x94 => count = v,
            0x90 => match out.iter_mut().find(|o| o.0 == id) { Some(o) => o.1 += size * count, None => out.push((id, size * count)) },
            _ => {}
        }
        i += 1 + n;
    }
    out.into_iter().map(|(id, bits)| (id, bits.div_ceil(8))).filter(|o| o.1 > 0).collect()
}
/// The light test: what each step says and sends. Nobody has published where these
/// players keep their lights, so it tries the places others guessed, then one byte
/// after the other. The numbers are for telling us at which one something lit up.
#[cfg_attr(not(windows), allow(dead_code))]
fn trials(size: usize) -> Vec<(String, Vec<u8>)> {
    let with = |at: usize, v: &[(usize, u8)]| { let mut r = vec![0u8; size]; for (i, v) in v { if let Some(x) = r.get_mut(at + i) { *x = *v; } } r };
    // There the second byte is the type of a message. We send no type but the one for
    // lights: with others, players sign in.
    if size >= NEWER {
        // As Swiftb0y describes it for the CDJ-2000NXS2.
        let mut all = vec![("PLAY, CUE and other lights, 12:34, 123.4 BPM".to_string(), with(0, &[(1, LIGHTS), (2, 0xC0), (3, 0xE1), (4, 0x0C), (5, 0xC0), (6, 0x08), (9, 0xA0), (0x0B, 12), (0x0C, 34), (0x0F, 15), (0x15, 123), (0x16, 0x40)]))];
        all.extend((2..NEWER).map(|i| (format!("byte {i}"), with(0, &[(1, LIGHTS), (i, 0xFF)]))));
        return all;
    }
    // As Mixxx lists them for the first CDJ-2000, without knowing where they start.
    const OLDER: [(usize, u8); 12] = [(0, 0xF8), (1, 0xC0), (2, 0x0F), (3, 0x54), (8, 12), (9, 34), (11, 0xFF), (12, 0xFF), (13, 0xFF), (14, 3), (16, 0xD2), (17, 0x04)];
    let mut all: Vec<_> = [4, 3, 0].map(|at| (format!("PLAY, CUE and other lights, 12:34, 123.4 BPM, from byte {at}"), with(at, &OLDER))).into();
    all.extend((0..size).map(|i| (format!("byte {i}"), with(i, &[(0, 0xFF)]))));
    all
}
const NEWER: usize = 40;
const LIGHTS: u8 = 0x21;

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
/// The same for the older layout.
fn old_button(byte: usize, bit: u8, d: usize) -> Option<Action> {
    use Action::*;
    Some(match (byte, bit) {
        (0, 7) => Play(d), (0, 6) => Cue(d), (0, 5) => Search(d, 1), (0, 4) => Search(d, -1), (0, 2) => ToStart(d),
        (1, 7) => LoopIn(d), (1, 6) => LoopOut(d), (1, 5) => ReloopExit(d),
        (2, 7) => MemSet(d), (2, 6) => MemCall(d, 1), (2, 5) => MemCall(d, -1), (2, 4) => MemDelete(d),
        (3, 6) => Back, (3, 5) => LoadSelected(d), (3, 4) => TempoRange(d), (3, 3) => KeyLock(d), (3, 2) => TempoReset(d),
        (4, 4..=7) => BeatLoop(d, 2f32.powi(8 - bit as i32)), (5, 5..=7) => HotCue(d, 7 - bit as usize),
        (7, 5) => JogTouch(d),
        _ => return None,
    })
}
/// Turns reports into what they mean.
#[derive(Default)]
pub struct Reader { last: Option<Vec<u8>>, /** What each held button started. */ held: Vec<((usize, u8), Action)>, /** Wheel steps of the last report. */ pub turned: f64, /** Whether it brought a new press. */ pub pressed: bool, /** The slider's place in it, if it moved. */ pub tempo: Option<f64> }
impl Reader {
    /// Whether this report is of a layout we know.
    pub fn knows(r: &[u8]) -> bool { r.len() == OLD || r.len() >= 0x1D && r[1] == INPUT }
    /// Steps per turn, if nobody has measured them.
    pub fn steps(r: &[u8]) -> f64 { if r.len() == OLD { OLD_STEPS } else { STEPS } }
    /// `buttons`: whether the buttons count too. `flip`: whether the slider counts the other way.
    pub fn read(&mut self, r: &[u8], deck: usize, steps: f64, buttons: bool, flip: bool) -> Vec<Input> {
        let mut out = vec![];
        (self.turned, self.pressed, self.tempo) = (0.0, false, None);
        if !Self::knows(r) { return out; }
        let small = r.len() == OLD;
        // Units with several decks count them from 1.
        let d = if small { deck } else { match (r[0] >> 4) as usize { 0 => deck, n => n - 1 } };
        if d >= DECKS { return out; }
        let Some(old) = self.last.replace(r.to_vec()).filter(|o| o.len() == r.len() && (small || o[0] == r[0])) else { return out };
        for &byte in if small { &[0usize, 1, 2, 3, 4, 5, 7][..] } else { &[2, 3, 4, 5, 8, 9, 13, 14, 15][..] } {
            for bit in 0..8u8 {
                let (was, is) = (old[byte] >> bit & 1, r[byte] >> bit & 1);
                if was == is { continue; }
                if is == 1 {
                    let Some(a) = (if small { old_button(byte, bit, d) } else { button(byte, bit, d, r[6] & 4 != 0) }) else { continue };
                    let touch = matches!(a, Action::JogTouch(_));
                    self.pressed |= !touch;
                    if touch || buttons { self.held.push(((byte, bit), a)); out.push(Input::Act(a, 1.0)); }
                } else if let Some(i) = self.held.iter().position(|h| h.0 == (byte, bit)) { out.push(Input::Act(self.held.swap_remove(i).1, 0.0)); }
            }
        }
        let word = |r: &[u8], i: usize| u16::from_le_bytes([r[i], r[i + 1]]);
        // Positions without an end: only the way since the last report counts.
        let way = |i: usize| word(r, i).wrapping_sub(word(&old, i)) as i16 as f64;
        let (browse_at, tempo_at, wheel_at, needle_at) = if small { (10, 12, 14, 18) } else { (0x13, 0x15, 0x17, 0x1B) };
        let turn = way(wheel_at);
        if turn != 0.0 && turn.abs() < 2048.0 { self.turned = turn; out.push(Input::Act(Action::JogScratch(d), turn * 720.0 / steps)); }
        let tempo = word(r, tempo_at) as i16;
        if tempo != word(&old, tempo_at) as i16 && tempo.unsigned_abs() <= 1000 {
            let t = tempo as f64 / 1000.0;
            self.tempo = Some(t);
            out.push(Input::Hw(Action::Tempo(d), if flip { -t } else { t }));
        }
        if !buttons { return out; }
        let browse = way(browse_at);
        if browse != 0.0 && browse.abs() < 64.0 { out.push(Input::Act(Action::Browse, browse)); }
        // The needle strip, while touched. The older layout has no place we know for the touch.
        if !small && r[4] & 1 == 1 && (old[4] & 1 == 0 || word(r, needle_at) != word(&old, needle_at)) && word(r, needle_at) < 600 { out.push(Input::Act(Action::Needle(d), (word(r, needle_at) as f64 / 599.0).max(0.004))); }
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
        // Small reports have no type; there that byte holds buttons.
        let r1 = if r.len() < 60 { 0 } else { r[1] };
        let kind = (r1, r.len());
        match self.seen.iter_mut().find(|s| s.0 == kind) {
            None => {
                if self.seen.len() < 24 { self.seen.push((kind, r.to_vec())); out.push(format!("first report of type {:02X}, {} bytes: {}", r1, r.len(), hex(&r[..r.len().min(64)]))); }
            }
            Some((_, old)) => {
                let mut few = vec![];
                for i in (0..r.len()).filter(|i| r[*i] != old[*i]) {
                    let n = self.counts.entry((r1, i)).or_insert(0);
                    *n += 1;
                    if *n <= 6 { few.push(format!("{i:02X}: {:02X}>{:02X}", old[i], r[i])); }
                    else { let b = self.busy.entry((r1, i)).or_insert((0, 255, 0, 0)); *b = (b.0 + 1, b.1.min(r[i]), b.2.max(r[i]), r[i]); }
                }
                old.copy_from_slice(r);
                if !few.is_empty() { out.push(format!("type {:02X}, byte {}", r1, few.join(", "))); }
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

/// The model alone: HID calls it "XDJ-700 HID", MIDI "2- XDJ-700 MIDI".
#[cfg_attr(not(windows), allow(dead_code))]
fn model(name: &str) -> String {
    let n = name.trim().to_uppercase();
    let n = match n.split_once("- ") { Some((i, rest)) if i.bytes().all(|b| b.is_ascii_digit()) => rest.to_string(), _ => n };
    n.trim_start_matches("PIONEER DJ ").trim_start_matches("PIONEER ").trim_end_matches(" HID").trim_end_matches(" MIDI").to_string()
}
/// Single players only: the all-in-ones say everything over MIDI.
#[cfg_attr(not(windows), allow(dead_code))]
fn ours(product: &str) -> bool { let p = product.to_uppercase(); p.contains("CDJ") || ["XDJ-700", "XDJ-1000"].iter().any(|n| p.contains(n)) }

#[cfg(not(windows))]
pub fn start(_: std::sync::Arc<Players>, _: crate::midi::MidiShared, _: crossbeam_channel::Sender<Input>) {}
#[cfg(windows)]
type Open = (String, hidapi::HidDevice, Reader, Watch, Option<(u8, usize)>);
/// Everything off.
#[cfg(windows)]
fn dark(open: &[Open]) { for o in open { if let Some((id, size)) = o.4 { let mut r = vec![0u8; size + 1]; r[0] = id; if size >= NEWER { r[2] = LIGHTS; } let _ = o.1.write(&r); } } }
#[cfg(windows)]
fn end(p: &Players, open: &[Open], say: &str) { dark(open); crate::log::note(format!("Light test over. {say}")); *p.showing.lock() = say.into(); }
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
            let mut open: Vec<Open> = vec![];
            for i in &found {
                let what = format!("{} {:04X}:{:04X}, connection {}, usage {:04X}/{:04X}", i.product_string().unwrap_or("?").trim(), i.vendor_id(), i.product_id(), i.interface_number(), i.usage_page(), i.usage());
                match i.open_device(a) {
                    Ok(d) => { crate::log::note(format!("HID player: listening to {what}")); let _ = d.set_blocking_mode(false); 
                        let mut b = [0u8; 4096];
                        let takes = d.get_report_descriptor(&mut b).map(|n| takes(&b[..n])).unwrap_or_default();
                        crate::log::note(format!("HID player: takes (report, bytes) {takes:?}"));
                        open.push((i.product_string().unwrap_or("?").trim().to_string(), d, Reader::default(), Watch::default(), takes.first().copied()));
                    }
                    Err(e) => crate::log::note(format!("HID player: {what} could not be opened: {e}")),
                }
            }
            if open.is_empty() { say("Found, but another program is using it".into()); std::thread::sleep(Duration::from_secs(3)); continue; }
            let names = open.iter().map(|o| o.0.clone()).collect::<Vec<_>>().join(", ");
            say(format!("{names}: found, silent so far"));
            let (mut known, mut other, mut asks) = (0u64, 0u64, false);
            let mut look = Instant::now();
            // Presses that MIDI did not tell about, and the slider's direction, learned from MIDI.
            let (mut quiet, said, mut flip) = (0, midi.lock().said.count, None);
            // Light test: the step, whether it shows something or the dark between, and until when.
            let mut test: Option<(usize, bool, Instant)> = None;
            p.trial.store(false, Relaxed);
            'listen: while p.want.load(Relaxed) {
                if p.trial.swap(false, Relaxed) { test = if test.is_some() { end(&p, &open, "Stopped"); None } else { Some((0, false, Instant::now())) }; }
                if let Some((n, lit, until)) = test { if Instant::now() >= until {
                    if lit { dark(&open); test = Some((n, false, Instant::now() + Duration::from_millis(600))); }
                    else {
                        let mut shown = None;
                        for (name, dev, _, _, takes) in &open {
                            let Some((id, size)) = *takes else { continue };
                            let Some((what, r)) = trials(size).into_iter().nth(n) else { continue };
                            let sent = dev.write(&[&[id][..], &r].concat());
                            crate::log::note(format!("Light test {}, {name}, {what}: {}", n + 1, match sent { Ok(n) => format!("{n} bytes sent"), Err(e) => format!("refused: {e}") }));
                            shown = Some(what);
                        }
                        test = match shown {
                            Some(what) => { *p.showing.lock() = format!("Test {}: {what}", n + 1); Some((n + 1, true, Instant::now() + Duration::from_millis(if n < 4 { 3500 } else { 1800 }))) }
                            None => { end(&p, &open, if n == 0 { "This player takes no lights over HID" } else { "Done. Which numbers lit something?" }); None }
                        };
                    }
                } }
                let mut idle = true;
                for (name, dev, reader, watch, _) in &mut open {
                    let mut b = [0u8; 1024];
                    let n = match dev.read(&mut b) { Ok(n) => n, Err(e) => { say(format!("{name}: connection lost ({e})")); break 'listen; } };
                    if n == 0 { continue; }
                    idle = false;
                    let r = &b[..n];
                    for l in watch.see(r, Instant::now()) { crate::log::note(format!("HID {l}")); }
                    if Reader::knows(r) {
                        known += 1;
                        if known == 1 {
                            let mut m = midi.lock();
                            m.hid = true;
                            // Whatever the wheel last said over MIDI is over.
                            for d in 0..DECKS { for a in [Action::TopSpeed(d), Action::RingSpeed(d)] { let _ = send.send(Input::Act(a, 0.0)); } }
                        }
                    } else { other += 1; asks |= r.get(1) == Some(&0x11); }
                    let (deck, steps, heard, slider) = {
                        let m = midi.lock();
                        let me = model(name);
                        (m.decks.iter().find(|x| model(x.0) == me).map_or(0, |x| *x.1), m.turns.get(name.as_str()).copied().unwrap_or(if me == "XDJ-700" { XDJ_700_STEPS } else { Reader::steps(r) }), m.said.count != said, m.said.tempo)
                    };
                    let acts = reader.read(r, if deck < DECKS { deck } else { 0 }, steps, quiet >= 2 && !heard, flip == Some(true));
                    if reader.pressed && !heard { quiet += 1; }
                    if let (None, Some(t), Some((v, at))) = (flip, reader.tempo, slider) {
                        if t.abs() > 0.2 && v.abs() > 0.2 && at.elapsed() < Duration::from_millis(100) { flip = Some(t * v < 0.0); crate::log::note(format!("HID player: slider {t:.3}, MIDI says {v:.3}")); }
                    }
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
                    if known > 0 { say(format!("{names}: working. Wheel and tempo slider run over HID")); }
                    else if asks { say(format!("{names}: wants the computer to sign in as licensed software first. SpectreDeck doesn't do that, please use USB MIDI alone")); }
                    else if other > 0 { say(format!("{names}: sends something we don't know yet. Please use every control once and send us the report")); }
                }
            }
            midi.lock().hid = false;
            if test.is_some() { end(&p, &open, ""); }
            for (_, _, r, _, _) in &mut open { for i in r.release() { let _ = send.send(i); } }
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
        assert!(p.read(&r, 2, STEPS, true, false).is_empty(), "what is held at the start is no press");
        r[2] = 0;
        assert!(p.read(&r, 2, STEPS, true, false).is_empty());
        r[2] = 0x80;
        assert_eq!(acts(p.read(&r, 2, STEPS, true, false)), [(Action::Play(2), 1.0)]);
        r[2] = 0; r[15] = 0x20;
        assert_eq!(acts(p.read(&r, 2, STEPS, true, false)), [(Action::Play(2), 0.0), (Action::HotCue(2, 2), 1.0)]);
        // DELETE pressed meanwhile: letting go still ends what was started.
        r[15] = 0; r[6] = 4;
        assert_eq!(acts(p.read(&r, 2, STEPS, true, false)), [(Action::HotCue(2, 2), 0.0)]);
        r[15] = 0x80;
        assert_eq!(acts(p.read(&r, 2, STEPS, true, false)), [(Action::ClearHotCue(2, 0), 1.0)]);
        assert_eq!(acts(p.release()), [(Action::ClearHotCue(2, 0), 0.0)]);
    }
    #[test]
    fn the_wheel_counts_past_its_end() {
        let mut p = Reader::default();
        let mut r = blank();
        let mut at = |r: &mut Vec<u8>, i: usize, v: u16| { r[i..i + 2].copy_from_slice(&v.to_le_bytes()); acts(p.read(r, 0, STEPS, true, false)) };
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
        assert!(p.read(&r, 0, STEPS, true, false).is_empty() && p.read(&[0, 0x20, 0x80], 0, STEPS, true, false).is_empty());
        let mut r = blank();
        r[0] = 0x20;
        p.read(&r, 0, STEPS, true, false);
        r[5] = 0x10;
        assert_eq!(acts(p.read(&r, 0, STEPS, true, false)), [(Action::Sync(1), 1.0)]);
        assert!(ours("XDJ-700") && ours("PIONEER CDJ-2000NXS2") && !ours("XDJ-XZ") && !ours("DDJ-FLX10") && !ours("XDJ-RX3"));
    }
    /// Reports of a real XDJ-700.
    #[test]
    fn an_xdj_700_is_understood() {
        let mut p = Reader::default();
        let mut r: Vec<u8> = vec![0, 0, 0, 0, 0, 0, 0x80, 0, 0, 0, 2, 0, 0, 0, 0x50, 0x3F, 0, 0, 0, 0];
        assert!(Reader::knows(&r) && Reader::steps(&r) == OLD_STEPS);
        let mut see = |r: &[u8], buttons, flip| acts(p.read(r, 2, 720.0, buttons, flip));
        assert!(see(&r, false, false).is_empty());
        r[0] = 0x80;
        assert!(see(&r, false, false).is_empty(), "MIDI tells the buttons");
        r[0] = 0;
        assert!(see(&r, true, false).is_empty());
        r[0] = 0x40;
        assert_eq!(see(&r, true, false), [(Action::Cue(2), 1.0)]);
        r[0] = 0;
        assert_eq!(see(&r, true, false), [(Action::Cue(2), 0.0)]);
        // The wheel's edge forward, then a hand on top, then let go while it still runs.
        (r[7], r[14]) = (0x40, 0x56);
        assert_eq!(see(&r, false, false), [(Action::JogScratch(2), 6.0)]);
        (r[7], r[14]) = (0xE0, 0x5C);
        assert_eq!(see(&r, false, false), [(Action::JogTouch(2), 1.0), (Action::JogScratch(2), 6.0)]);
        r[7] = 0x80;
        assert_eq!(see(&r, false, false), [(Action::JogTouch(2), 0.0)]);
        (r[14], r[15]) = (0x50, 0x3E);
        assert_eq!(see(&r, false, false), [(Action::JogScratch(2), -268.0)]);
        // Slider: a tenth of its way, and back past the middle.
        r[12] = 100;
        assert_eq!(see(&r, false, false), [(Action::Tempo(2), 0.1)]);
        (r[12], r[13]) = (0x18, 0xFC);
        assert_eq!(see(&r, false, true), [(Action::Tempo(2), 1.0)]);
        // The speed of the wheel and what we have no name for.
        (r[16], r[17], r[6]) = (0x68, 1, 0);
        assert!(see(&r, false, false).is_empty());
        for (a, b) in [("XDJ-700 HID", "2- XDJ-700 MIDI"), ("PIONEER CDJ-2000", "CDJ-2000 MIDI")] { assert_eq!(model(a), model(b)); }
    }
    #[test]
    fn a_unit_says_what_it_takes() {
        // Vendor page, 20 bytes in, 24 out.
        let plain = [0x06, 0xA0, 0xFF, 0x09, 0x01, 0xA1, 0x01, 0x09, 0x02, 0x15, 0x00, 0x26, 0xFF, 0x00, 0x75, 0x08, 0x95, 0x14, 0x81, 0x02, 0x09, 0x03, 0x95, 0x18, 0x91, 0x02, 0xC0];
        assert_eq!(takes(&plain), [(0, 24)]);
        assert_eq!(takes(&plain[..20]), [], "some only talk");
        assert_eq!(takes(&[0x85, 0x01, 0x75, 0x01, 0x95, 0x08, 0x91, 0x02, 0x96, 0x00, 0x02, 0x91, 0x02, 0x85, 0x02, 0x91, 0x02]), [(1, 65), (2, 64)]);
        assert_eq!(takes(&[0x26]), [], "cut off");
    }
    #[test]
    fn the_light_test_ends_and_never_signs_in() {
        for size in [1, 16, 24, 39, 40, 64, 512] {
            let all = trials(size);
            assert!((4..45).contains(&all.len()), "{size}: {}", all.len());
            for (what, r) in &all { assert!(r.len() == size && (size < NEWER || r[1] == LIGHTS), "{size}: {what}"); }
        }
        assert_eq!((trials(24)[3].0.as_str(), trials(24).last().unwrap().0.as_str()), ("byte 0", "byte 23"));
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
