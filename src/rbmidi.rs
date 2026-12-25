//! Your own MIDI assignments from rekordbox. It keeps them as a CSV file per
//! device in the user's profile, listing only what differs from the factory
//! mapping. They are only ever read.
use crate::control::Action;
use crate::midi::{pad_action, Bind, Kind};
use crate::model::*;
use std::path::PathBuf;
use std::time::SystemTime;

/// What a file gave us.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Import { pub binds: Vec<Bind>, /** Functions SpectreDeck does not have. */ pub unknown: Vec<String> }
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
            let a = a.unwrap_or(Action::Nothing);
            let (mut status, data) = ((x >> 8) as u8, x as u8);
            if status & 0xF0 == 0x80 { status |= 0x10; }
            match out.binds.iter_mut().find(|b| (b.status, b.data) == (status, data)) {
                // The same control twice: something beats nothing.
                Some(b) => if a != Action::Nothing { (b.action, b.kind) = (a, kind); },
                None => out.binds.push(Bind { status, data, kind, action: a }),
            }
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
            "BeatLoop" => pad_action(6, i / 8, d, i % 8),
            "KeyShift" => pad_action(7, 1, d, i),
            _ => None,
        };
    }
    Some(match name {
        "PlayPause" => Play(d), "Cue" => Cue(d), "JumpToTrackStart" => ToStart(d), "Sync" => Sync(d), "Master" => Leader(d), "MasterTempo" => KeyLock(d), "Quantize" => Quantize(d),
        "TempoSlider" => Tempo(d), "TempoRange" => TempoRange(d), "TempoReset" => TempoReset(d),
        "LoopIn" => LoopIn(d), "LoopOut" => LoopOut(d), "4BeatLoop" => LoopToggle(d), "ReloopExit" | "ActiveLoop" => Reloop(d), "LoopHalf" => LoopScale(d, 0.5), "LoopDouble" => LoopScale(d, 2.0),
        "Memory" => MemSet(d), "Delete" => MemDelete(d), "Parameter1Left_HotCue" => MemCall(d, -1), "Parameter1Right_HotCue" => MemCall(d, 1),
        "Jump4Fwd" => BeatJump(d, 4.0), "Jump4Prev" => BeatJump(d, -4.0), "Jump16Fwd" => BeatJump(d, 16.0), "Jump16Prev" => BeatJump(d, -16.0),
        "KeySync" => KeySync(d), "KeyReset" => KeyShift(d, 0),
        "HeadphoneCue" => Pfl(d), "Load" | "ForwardAndLoad" => LoadSelected(d),
        "Gain" => Mix(mix_id(d, Param::Gain)), "EQHigh" => Mix(mix_id(d, Param::High)), "EQMid" => Mix(mix_id(d, Param::Mid)), "EQLow" => Mix(mix_id(d, Param::Low)), "ChannelFader" => Mix(mix_id(d, Param::Fader)),
        "CrossfaderAssign.A" => Assign(d, 0.0), "CrossfaderAssign.Thru" => Assign(d, 0.5), "CrossfaderAssign.B" => Assign(d, 1.0),
        "JogTouch" => JogTouch(d), "JogScratch" => JogScratch(d), "JogPitchBend" | "WheelPitchBend" => JogBend(d),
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
}
