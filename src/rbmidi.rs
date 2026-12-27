//! rekordbox's own MIDI lists. The program brings one CSV file per controller it
//! knows, and keeps your own changes in a second one in the user's profile. Both are
//! only ever read, and only where rekordbox is installed: we bring no copies.
use crate::control::Action;
use crate::midi::{pad_action, Bind, Kind};
use crate::model::*;
use std::path::PathBuf;
use std::time::SystemTime;

/// What a file gave us.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Import { pub binds: Vec<Bind>, /** Functions SpectreDeck does not have. */ pub unknown: Vec<String>, /** Lights: what shows an action. */ pub lights: Vec<(Action, u8, u8)>, /** Controls we leave to our own profile, though the list has them. */ kept: Vec<(u8, u8)> }
impl Import {
    /// Assignments that do something here.
    pub fn used(&self) -> usize { self.binds.iter().filter(|b| b.action != Action::Nothing).count() }
}

/// The device name as rekordbox writes it: Windows adds a number to the second
/// device of a kind ("2- DDJ-FLX6").
fn device(port: &str) -> &str {
    match port.split_once("- ") { Some((n, rest)) if n.bytes().all(|b| b.is_ascii_digit()) => rest, _ => port }.trim()
}
fn file(port: &str) -> Option<PathBuf> {
    let name = device(port);
    if name.is_empty() || name.contains(['/', '\\', ':']) || name.contains("..") { return None; }
    // rekordbox 7 still uses the folder of version 6.
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("Pioneer").join("rekordbox6").join("MidiMappings").join(format!("{name}.midi.csv")))
}
/// When the assignments of this device were last changed; `None` without any.
pub fn stamp(port: &str) -> Option<SystemTime> { file(port)?.metadata().ok()?.modified().ok() }
pub fn read(port: &str) -> Option<Import> {
    let f = file(port)?;
    if f.metadata().ok()?.len() > 1_000_000 { return None; }
    Some(parse(&String::from_utf8_lossy(&std::fs::read(f).ok()?)))
}

/// Where rekordbox keeps the lists it came with, newest version first.
#[cfg(windows)]
fn factory_folders() -> Vec<PathBuf> {
    let base = PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or_else(|| "C:\\Program Files".into()));
    let mut v: Vec<(Vec<u32>, PathBuf)> = ["rekordbox", "Pioneer"].iter().filter_map(|d| std::fs::read_dir(base.join(d)).ok()).flatten().flatten().filter_map(|e| {
        let n = e.file_name().to_string_lossy().to_lowercase();
        let version = n.strip_prefix("rekordbox ")?.split('.').map(|x| x.parse().unwrap_or(0)).collect();
        let p = e.path().join("MidiMappings");
        p.is_dir().then_some((version, p))
    }).collect();
    v.sort_by(|a, b| b.0.cmp(&a.0));
    v.into_iter().map(|x| x.1).collect()
}
#[cfg(not(windows))]
fn factory_folders() -> Vec<PathBuf> { std::env::var_os("SPECTREDECK_LISTS").map(PathBuf::from).into_iter().collect() }

/// The list for a port, out of these names. "DDJ-SX" is not a "DDJ-SX3", but a
/// "DDJ-FLX6-GT" is a DDJ-FLX6.
fn pick<'a>(port: &str, names: &'a [String]) -> Option<&'a String> {
    let mut p = device(port).to_uppercase();
    // Windows calls the second port of a unit "MIDIIN2 (XDJ-XZ)", rekordbox "XDJ-XZ (2)".
    if let Some((n, name)) = p.strip_prefix("MIDIIN").and_then(|s| s.strip_suffix(')')).and_then(|s| s.split_once(" (")) {
        let second = format!("{} ({n}).MIDI.CSV", device(name));
        return names.iter().find(|x| x.to_uppercase() == second);
    }
    p.truncate(p.trim_end().len());
    let fits = |n: &str| {
        let n = n.to_uppercase();
        let n = n.strip_suffix(".MIDI.CSV")?;
        if n == p { return Some(1000); }
        let bare = |s: &str| -> String { let mut s = s; for w in ["PIONEER DJ ", "PIONEER ", "ALPHATHETA "] { s = s.strip_prefix(w).unwrap_or(s); } s.strip_suffix(" (1)").unwrap_or(s).to_string() };
        let (n, p) = (bare(n), bare(&p));
        let rest = p.strip_prefix(n.as_str())?;
        (!n.is_empty() && !rest.starts_with(|c: char| c.is_ascii_alphanumeric())).then_some(n.len())
    };
    names.iter().filter_map(|n| Some((fits(n)?, n))).max_by_key(|x| x.0).map(|x| x.1)
}
/// The official list for this controller. Looked up once.
pub fn factory(port: &str) -> Option<std::sync::Arc<Import>> {
    static HAVE: parking_lot::Mutex<Vec<(String, Option<std::sync::Arc<Import>>)>> = parking_lot::Mutex::new(vec![]);
    let mut have = HAVE.lock();
    if let Some(h) = have.iter().find(|h| h.0 == port) { return h.1.clone(); }
    let new = factory_folders().iter().find_map(|d| {
        let names: Vec<String> = std::fs::read_dir(d).ok()?.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        let f = d.join(pick(port, &names)?);
        if f.metadata().ok()?.len() > 1_000_000 { return None; }
        let i = parse(&String::from_utf8_lossy(&std::fs::read(&f).ok()?));
        crate::log::note(format!("Official list {}: {} controls, {} lights", f.file_name()?.to_string_lossy(), i.used(), i.lights.len()));
        (i.used() > 0).then(|| std::sync::Arc::new(i))
    });
    have.push((port.into(), new.clone()));
    new
}
/// Our profile with the official list over it.
pub fn overlay(mut ours: Vec<Bind>, list: &Import) -> Vec<Bind> {
    use Action::*;
    for b in &list.binds {
        let at = (b.status, b.data);
        match ours.iter_mut().find(|o| (o.status, o.data) == at) {
            // Ours knows both uses of these buttons: with and without a loop.
            Some(o) if matches!((o.action, b.action), (CallOrScale(..), MemCall(..))) => {}
            Some(_) if b.action == Nothing && list.kept.contains(&at) => {}
            Some(o) => *o = *b,
            None => if b.action != Nothing { ours.push(*b) },
        }
    }
    // A knob's second message must not be a wheel as well (DDJ-ERGO).
    let fine: Vec<(u8, u8)> = ours.iter().filter(|b| b.kind == Kind::Fine).map(|b| (b.status, b.data + 32)).collect();
    ours.retain(|b| b.kind != Kind::Wheel || !fine.contains(&(b.status, b.data)));
    ours
}

pub fn parse(text: &str) -> Import {
    let mut out = Import::default();
    for line in text.lines() {
        let c: Vec<&str> = line.split(',').map(str::trim).collect();
        if c.len() < 4 || c[0].is_empty() || c[0].starts_with(['#', '@']) { continue; }
        let kind = match c[2] {
            "Button" | "Pad" | "DdjSxPad" => Kind::Button,
            "KnobSliderHiRes" => Kind::Fine,
            "KnobSlider" => Kind::Knob,
            "Rotary" => Kind::Encoder,
            "JogRotate" | "Difference" => Kind::Wheel,
            "JogTouch" => Kind::Button,
            _ => continue,
        };
        let code = |s: &str| (s.len() == 4).then(|| u16::from_str_radix(s, 16).ok()).flatten().filter(|x| *x >= 0x8000 && x & 0xFF < 0x80);
        let base = code(c[3]);
        // One code for every deck, or a base code and each deck's distance in channels.
        let mut at: Vec<(Option<usize>, u16)> = (0..DECKS).filter_map(|d| {
            let s = c.get(4 + d).copied().unwrap_or("");
            code(s).or_else(|| Some(base? + (s.parse::<u16>().ok().filter(|n| *n < 16)? << 8))).map(|x| (Some(d), x))
        }).collect();
        if at.is_empty() { at.extend(base.map(|x| (None, x))); }
        for (d, x) in at {
            let a = if c[0] == "NoFunction" { Some(Action::Nothing) } else { action(c[0], d) };
            if a.is_none() && !out.unknown.iter().any(|u| u == c[0]) { out.unknown.push(c[0].into()); }
            // Even then it no longer does what it did from the factory.
            // Pads whose use you choose in rekordbox, and headphone knobs, are not described there.
            let keep = a.is_none() && (c[0].contains("PadMode") || c[0].starts_with("Headphones"));
            let a = a.unwrap_or(Action::Nothing);
            let (mut status, data) = ((x >> 8) as u8, x as u8);
            if status & 0xF0 == 0x80 { status |= 0x10; }
            if keep { out.kept.push((status, data)); }
            match out.binds.iter_mut().find(|b| (b.status, b.data) == (status, data)) {
                // One wheel for both: SpectreDeck scratches or bends depending on the touch.
                Some(b) if matches!((b.action, a), (Action::JogScratch(_), Action::JogBend(_))) => {}
                // The same control twice: something beats nothing.
                Some(b) => if a != Action::Nothing { (b.action, b.kind) = (a, kind); },
                None => out.binds.push(Bind { status, data, kind, action: a }),
            }
        }
        // The same columns again, for the lights.
        if kind != Kind::Button { continue; }
        let base = code(c.get(8).copied().unwrap_or(""));
        for d in 0..DECKS {
            let s = c.get(9 + d).copied().unwrap_or("");
            let x = code(s).or_else(|| Some(base? + (s.parse::<u16>().ok().filter(|n| *n < 16)? << 8))).or(if d == 0 && (9..13).all(|i| c.get(i).map_or(true, |s| s.is_empty())) { base } else { None });
            let (Some(x), Some(a)) = (x, action(c[0], Some(d))) else { continue };
            let (s, k) = ((x >> 8) as u8, x as u8);
            if a != Action::Nothing && !out.lights.iter().any(|l| (l.1, l.2) == (s, k)) { out.lights.push((a, s, k)); }
        }
    }
    out
}

fn action(name: &str, deck: Option<usize>) -> Option<Action> {
    use Action::*;
    let n = |s: &str| s.parse::<usize>().ok();
    // Whatever belongs to no deck.
    let all = match name {
        "Browse" => Browse, "BrowseUp" => BrowseStep(-1), "BrowseDown" => BrowseStep(1),
        "Forward" => Enter, "Back" => Back, "SwitchActiveWindow" => View, "Zoom" => Zoom,
        "PlayPausePreview" => Preview, "SkipPreview" => PreviewSkip,
        "MasterCue" => MasterCue, "CrossFader" => Mix(XFADER),
        "FX1-1" => Mix(FX_LEVEL), "FX1-1On" | "DDJFXOn" => FxOn, "FX1BeatDown" => FxBeat(-1), "FX1BeatUp" => FxBeat(1), "FX1Assign.MASTER" => FxCh(4),
        _ => {
            if let Some(i) = name.strip_prefix("FX1Assign.CH").and_then(n).filter(|i| (1..=DECKS).contains(i)) { FxCh(i as u8 - 1) }
            else if let Some(i) = name.strip_prefix("CFXParameterCH").and_then(n).filter(|i| (1..=DECKS).contains(i)) { Mix(mix_id(i - 1, Param::Filter)) }
            else if let Some(i) = name.strip_prefix("CFX").and_then(|s| s.strip_suffix("On")).and_then(n).filter(|i| (1..=6).contains(i)) { ColorFx(i as u8 - 1) }
            else { Nothing }
        }
    };
    if all != Nothing { return Some(all); }
    let d = deck?;
    if let Some((p, what)) = name.strip_prefix("PAD").and_then(|s| s.split_once('_')) {
        let i = n(p)?.checked_sub(1)?;
        return match what {
            "HotCue" => (i < HOTS).then_some(HotCue(d, i)),
            "HotCue+Shift" => (i < HOTS).then_some(ClearHotCue(d, i)),
            "BeatJump" => pad_action(2, 1, d, i),
            "BeatLoop" => Some(BeatLoop(d, 2f32.powi(i as i32 - 6))),
            "KeyShift" => pad_action(7, 1, d, i),
            _ => None,
        };
    }
    Some(match name {
        "PlayPause" => Play(d), "Cue" => Cue(d), "JumpToTrackStart" => ToStart(d), "Sync" => Sync(d), "Master" => Leader(d), "MasterTempo" => KeyLock(d), "Quantize" => Quantize(d),
        "TempoSlider" => Tempo(d), "TempoRange" => TempoRange(d), "TempoReset" => TempoReset(d),
        "LoopIn" => LoopIn(d), "LoopOut" => LoopOut(d), "4BeatLoop" | "4BeatLoopLongPress" | "AutoLoop" => LoopToggle(d), "ReloopExit" => ReloopExit(d), "ActiveLoop" => Reloop(d), "LoopHalf" => LoopScale(d, 0.5), "LoopDouble" => LoopScale(d, 2.0),
        "BeatLoop8" => BeatLoop(d, 8.0), "Memory" => MemSet(d), "Delete" => MemDelete(d), "Parameter1Left_HotCue" => MemCall(d, -1), "Parameter1Right_HotCue" => MemCall(d, 1),
        "Jump4Fwd" => BeatJump(d, 4.0), "Jump4Prev" => BeatJump(d, -4.0), "Jump16Fwd" => BeatJump(d, 16.0), "Jump16Prev" => BeatJump(d, -16.0),
        "Jump8Fwd" => BeatJump(d, 8.0), "Jump8Prev" => BeatJump(d, -8.0), "SemitoneUp" => KeyStep(d, 1), "SemitoneDown" => KeyStep(d, -1),
        "CallNext" => MemCall(d, 1), "CallPrev" => MemCall(d, -1), "SearchFwd" => Search(d, 1), "SearchRev" => Search(d, -1), "TrackPrev" => ToStart(d), "Deck" | "DeckState" => Layer(d),
        "KeySync" => KeySync(d), "KeyReset" => KeyShift(d, 0),
        "HeadphoneCue" => Pfl(d), "Load" | "ForwardAndLoad" | "ForwardDdjRz" => LoadSelected(d),
        "Gain" => Mix(mix_id(d, Param::Gain)), "EQHigh" => Mix(mix_id(d, Param::High)), "EQMid" => Mix(mix_id(d, Param::Mid)), "EQLow" => Mix(mix_id(d, Param::Low)), "ChannelFader" => Mix(mix_id(d, Param::Fader)),
        "CrossfaderAssign.A" => Assign(d, 0.0), "CrossfaderAssign.Thru" => Assign(d, 0.5), "CrossfaderAssign.B" => Assign(d, 1.0),
        "JogTouch" => JogTouch(d), "JogScratch" => JogScratch(d), "JogSearch" | "WheelSearch" => JogSearch(d), "JogPitchBend" | "WheelPitchBend" => JogBend(d),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn own_assignments_are_read() {
        let i = parse("@file,1,DDJ-FLX10\r\nNoFunction,,Button,9272,,,,,9272,,,,,,\r\nPlayPausePreview,,Button,965D,,,,,965D,,,,,,\r\nSkipPreview,,Button,9666,,,,,9666,,,,,,\r\n\
            BeatJump,,Button,,,,B021,,,,,B021,,Fast;,\r\nPAD3_HotCue,,DdjSxPad,,,,B012,,,,,B012,,Fast;,\r\nCue,,Button,,,,B001,,,,,B001,,Fast;Blink=500;Priority=50;,\r\nBrowseDown,,Button,B042,,,,,B042,,,,,,\r\n\
            NoFunction,,Button,892E,,,,,892E,,,,,Min=127;Max=64;,\r\nPlayPause,PlayPause,Button,900B,0,1,2,3,900B,0,1,2,3,Fast,Play\r\nEQHigh,,KnobSliderHiRes,B007,0,1,2,3,,,,,,Fast,\r\nbroken,,Button,XYZ,99");
        let has = |s, k, a| i.binds.iter().any(|b| (b.status, b.data, b.action) == (s, k, a));
        assert!(has(0x92, 0x72, Action::Nothing) && has(0x96, 0x5D, Action::Preview) && has(0x96, 0x66, Action::PreviewSkip));
        // The third deck column.
        assert!(has(0xB0, 0x12, Action::HotCue(2, 2)) && has(0xB0, 0x01, Action::Cue(2)) && has(0xB0, 0x42, Action::BrowseStep(1)));
        assert!(has(0x99, 0x2E, Action::Nothing) && has(0x93, 0x0B, Action::Play(3)) && has(0xB1, 0x07, Action::Mix(mix_id(1, Param::High))));
        assert_eq!(i.unknown, ["BeatJump"]);
        assert_eq!((device("2- DDJ-FLX6"), device("DDJ-FLX10-2"), device("MIDIIN2 (LPMiniMK3 MIDI)")), ("DDJ-FLX6", "DDJ-FLX10-2", "MIDIIN2 (LPMiniMK3 MIDI)"));
        assert!(file("../x").is_none());
    }
    /// Not a test of ours: prints what the official lists in RB_LISTS would give.
    #[test]
    fn lists_are_found_by_the_name_of_the_port() {
        let names: Vec<String> = ["DDJ-SX.midi.csv", "PIONEER DDJ-SB.midi.csv", "DDJ-SB2.midi.csv", "DDJ-1000.midi.csv", "DDJ-FLX6.midi.csv", "Pioneer DJ XDJ-RR.midi.csv", "XDJ-XZ (1).midi.csv", "XDJ-XZ (2).midi.csv", "DDJ-ERGO MIDI.midi.csv", "readme.txt"].map(String::from).to_vec();
        let f = |p: &str| pick(p, &names).map(|n| n.replace(".midi.csv", ""));
        for (port, list) in [("DDJ-SX", "DDJ-SX"), ("2- DDJ-SX", "DDJ-SX"), ("PIONEER DDJ-SX", "DDJ-SX"), ("PIONEER DDJ-SB", "PIONEER DDJ-SB"), ("DDJ-SB2", "DDJ-SB2"), ("DDJ-FLX6-GT", "DDJ-FLX6"), ("XDJ-RR", "Pioneer DJ XDJ-RR"), ("XDJ-XZ", "XDJ-XZ (1)"), ("MIDIIN2 (XDJ-XZ)", "XDJ-XZ (2)"), ("MIDIIN2 (2- XDJ-XZ)", "XDJ-XZ (2)")] { assert_eq!(f(port).as_deref(), Some(list), "{port}"); }
        for port in ["MIDIIN2 (DDJ-1000)", "DDJ-SX3", "DDJ-SB3", "DDJ-1000SRT", "DDJ-FLX4", "nanoKONTROL2"] { assert_eq!(f(port), None, "{port}"); }
    }
    #[test]
    fn the_official_list_goes_over_ours() {
        let list = parse("@file,1,X\nJogScratch,,JogRotate,B022,0,1,,,,,,,,,\nJogPitchBend,,JogRotate,B022,0,1,,,,,,,,,\nReloopExit,,Button,904D,0,1,,,904D,0,1,,,,\nPanel,,Button,9010,0,1,,,,,,,,,\nParameter1Left_HotCue,,Button,9051,0,1,,,,,,,,,\nPAD1_PadMode3,,Pad,9020,7,9,,,,,,,,,\nSync,,Button,905D,0,1,,,9030,0,1,,,,\n");
        let b = |status, data, kind, action| Bind { status, data, kind, action };
        let ours = vec![b(0x90, 0x4D, Kind::Button, Action::LoopToggle(0)), b(0x90, 0x10, Kind::Button, Action::LoopIn(0)), b(0x90, 0x51, Kind::Button, Action::CallOrScale(0, -1)), b(0x97, 0x20, Kind::Button, Action::HotCue(0, 7)), b(0xB6, 0x0D, Kind::Fine, Action::Phones)];
        let v = overlay(ours, &list);
        let at = |s, k| v.iter().find(|b| (b.status, b.data) == (s, k)).map(|b| b.action);
        // One wheel for both, wherever the list says it first or last.
        assert_eq!(at(0xB0, 0x22), Some(Action::JogScratch(0)));
        assert_eq!(at(0x90, 0x4D), Some(Action::ReloopExit(0)));
        // The button is something else on this model.
        assert_eq!(at(0x90, 0x10), Some(Action::Nothing));
        // Ours does more here, or the list says nothing.
        assert_eq!(at(0x90, 0x51), Some(Action::CallOrScale(0, -1)));
        assert_eq!(at(0x97, 0x20), Some(Action::HotCue(0, 7)));
        assert_eq!(at(0xB6, 0x0D), Some(Action::Phones));
        assert_eq!(at(0x91, 0x5D), Some(Action::Sync(1)));
        // Lights may have numbers of their own.
        assert!(list.lights.contains(&(Action::Sync(1), 0x91, 0x30)));
    }
    /// Needs an invented list for "DDJ-TEST" in rekordbox's folder; tried under Wine.
    #[test]
    #[ignore]
    #[cfg(windows)]
    fn a_list_is_found_where_rekordbox_is_installed() {
        assert_eq!(factory("2- DDJ-TEST").expect("not found").binds[0].action, Action::Play(3), "takes the newest version");
        assert!(factory("DDJ-OTHER").is_none());
    }
    #[test]
    #[ignore]
    fn coverage_report() {
        use Action::*;
        let Ok(dir) = std::env::var("RB_LISTS") else { return };
        let mut fs: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).collect();
        fs.sort();
        for f in fs {
            let name = f.file_name().unwrap().to_string_lossy().replace(".midi.csv", "");
            let i = parse(&String::from_utf8_lossy(&std::fs::read(&f).unwrap()));
            let need: [(&str, fn(Action) -> bool); 16] = [("play", |a| a == Play(0)), ("cue", |a| a == Cue(0)), ("load", |a| a == LoadSelected(0)), ("browse", |a| a == Browse), ("tempo", |a| a == Tempo(0)), ("touch", |a| a == JogTouch(0)), ("scratch", |a| a == JogScratch(0)), ("bend", |a| a == JogBend(0)),
                ("fader", |a| a == Mix(mix_id(0, Param::Fader))), ("eq", |a| a == Mix(mix_id(0, Param::High))), ("xfader", |a| a == Mix(XFADER)), ("pfl", |a| a == Pfl(0)), ("sync", |a| a == Sync(0)), ("loop", |a| matches!(a, LoopIn(0) | LoopToggle(0))), ("hotcue", |a| a == HotCue(0, 0)), ("colour", |a| a == Mix(mix_id(0, Param::Filter)))];
            let full = crate::midi::profile(&name).binds;
            let i = Import { binds: full.clone(), lights: i.lights.clone(), ..i };
            for f in full.iter().filter(|b| b.kind == Kind::Fine && b.action != Nothing) { if let Some(o) = full.iter().find(|o| o.action != Nothing && (o.status, o.data) == (f.status, f.data + 32)) { println!("  CLASH {f:?} {o:?}"); } }
            let missing: Vec<&str> = need.iter().filter(|n| !i.binds.iter().any(|b| n.1(b.action))).map(|n| n.0).collect();
            let lit = |f: fn(Action) -> bool| i.lights.iter().filter(|l| f(l.0)).count();
            println!("  lights {}: play {} cue {} sync {} pfl {} hot {} loop {}", i.lights.len(), lit(|a| matches!(a, Play(_))), lit(|a| matches!(a, Cue(_))), lit(|a| matches!(a, Sync(_))), lit(|a| matches!(a, Pfl(_))), lit(|a| matches!(a, HotCue(..))), lit(|a| matches!(a, BeatLoop(..) | LoopIn(_) | LoopOut(_))));
            let decks = (0..DECKS).filter(|d| i.binds.iter().any(|b| b.action == Play(*d))).count();
            let now = crate::midi::profile(&name).binds;
            let (mut same, mut wrong, mut gap) = (0, vec![], vec![]);
            for b in i.binds.iter().filter(|b| b.action != Nothing) {
                match now.iter().find(|n| (n.status, n.data) == (b.status, b.data)) {
                    Some(n) if n.action == b.action => same += 1,
                    Some(n) => wrong.push(format!("{:02X}{:02X} ours {:?} theirs {:?}", b.status, b.data, n.action, b.action)),
                    None => gap.push(format!("{:02X}{:02X} {:?}", b.status, b.data, b.action)),
                }
            }
            let ghost = now.iter().filter(|n| n.action != Nothing && i.binds.iter().any(|b| (n.status, n.data) == (b.status, b.data) && b.action == Nothing)).count();
            println!("{name}: {decks} decks, {} usable, MISSING {missing:?} | today: {same} right, {} different, {} missing, {ghost} do something of ours; unknown {}", i.used(), wrong.len(), gap.len(), i.unknown.len());
            if std::env::var("RB_SHOW").map_or(false, |s| name.contains(&s)) { println!("  WRONG {wrong:#?}\n  GAP {gap:?}\n  UNKNOWN {:?}", i.unknown); }
        }
    }
}
