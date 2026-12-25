//! Data shared by the control logic, the audio engine and the network.
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub const DECKS: usize = 4;
/// Hot cues per track, A to P.
pub const HOTS: usize = 16;

/// Everything needed to know where a deck's playhead is at any moment.
/// While playing, `position = pos + (time - t) * rate`, wrapped into the loop.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeckState {
    /// Track id (start of the file's BLAKE3 hash), 0 when empty.
    pub track: u64,
    /// Version and author. The highest pair wins on both computers.
    pub ver: u64,
    pub peer: u8,
    /// Session time (seconds) at which this state takes effect.
    pub t: f64,
    /// Track position (seconds) at `t`.
    pub pos: f64,
    /// Actual speed from `t` on. 0 when stopped, differs from `tempo` in a scratch.
    pub rate: f64,
    pub playing: bool,
    /// Speed set by the tempo fader, 1.0 = original.
    pub tempo: f64,
    /// Tempo fader range, e.g. 0.06.
    pub range: f64,
    pub synced: bool,
    pub cue: f64,
    pub looping: Option<(f64, f64)>,
    pub quantize: bool,
    /// Master Tempo: the key stays when the speed changes.
    pub keylock: bool,
    /// Key shift in semitones.
    pub key: i8,
}

impl Default for DeckState {
    fn default() -> Self {
        Self {
            track: 0, ver: 0, peer: 0, t: 0.0, pos: 0.0, rate: 0.0, playing: false,
            tempo: 1.0, range: 0.06, synced: false, cue: 0.0, looping: None, quantize: true, keylock: false, key: 0,
        }
    }
}

impl DeckState {
    /// Playhead at session time `now`. Before `t` it waits at `pos`.
    #[inline]
    pub fn pos_at(&self, now: f64) -> f64 {
        self.wrap(self.pos + (now - self.t).max(0.0) * self.rate)
    }
    #[inline]
    pub fn wrap(&self, p: f64) -> f64 {
        if let Some((a, b)) = self.looping {
            if p >= b && self.pos < b && b - a > 1e-3 {
                return a + (p - a) % (b - a);
            }
        }
        p
    }
    /// Seconds of track over which a loop's end blends into what precedes its start.
    const SEAM: f64 = 0.006;
    /// Close to the end of a loop: the place before its start that is heard as
    /// well, and its share. At the jump back the share is 1, so nothing breaks off
    /// and the first beat of the loop keeps its attack.
    #[inline]
    pub fn seam(&self, p: f64) -> Option<(f64, f32)> {
        let (a, b) = self.looping.filter(|(_, b)| self.pos < *b && p < *b)?;
        let n = b - a;
        let w = Self::SEAM.min(n * 0.5);
        let x = ((p - (b - w)) / w) as f32;
        (n > 1e-3 && x > 0.0).then(|| (p - n, x * x * (3.0 - 2.0 * x)))
    }
    pub fn is_sane(&self) -> bool {
        let f = [self.t, self.pos, self.rate, self.tempo, self.range, self.cue];
        f.iter().all(|x| x.is_finite())
            && self.rate.abs() <= 32.0 && self.key.abs() <= 12
            && (0.0..=4.0).contains(&self.tempo)
            && self.range > 0.0 && self.range <= 1.0
            && self.looping.map_or(true, |(a, b)| a.is_finite() && b.is_finite() && b > a)
    }
}

/// Mixer controls both DJs share. All values are 0..1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum Param { Gain, High, Mid, Low, Filter, Fader }
pub const PARAMS: [Param; 6] = [Param::Gain, Param::High, Param::Mid, Param::Low, Param::Filter, Param::Fader];
pub const XFADER: usize = DECKS * 6;
/// Crossfader side of each deck: 0 = left, 0.5 = not on the crossfader, 1 = right.
pub const ASSIGN: usize = XFADER + 1;
/// The deck the others sync to, as deck / 8. Shared like any other control.
pub const LEADER: usize = ASSIGN + DECKS;
/// Sound Color FX for all channels (number / 8), then the Beat FX unit: effect
/// (/ 16), channel (/ 8), on, level, and the beat setting of each effect (/ 32).
pub const CFX: usize = LEADER + 1;
pub const FX_TYPE: usize = CFX + 1;
pub const FX_CH: usize = CFX + 2;
pub const FX_ON: usize = CFX + 3;
pub const FX_LEVEL: usize = CFX + 4;
pub const FX_BEAT: usize = CFX + 5;
pub const MIX_COUNT: usize = FX_BEAT + crate::fx::NAMES.len();
/// Reads a whole number kept in a mix value.
pub fn pick(v: f32, of: f32) -> usize { (v * of).round().max(0.0) as usize }
pub const fn mix_id(deck: usize, p: Param) -> usize { deck * 6 + p as usize }
pub fn mix_default(id: usize) -> f32 {
    match id {
        LEADER | FX_ON => 0.0,
        CFX => crate::fx::FILTER as f32 / 8.0,
        FX_TYPE => 1.0 / 16.0,
        FX_CH => crate::fx::MASTER as f32 / 8.0,
        FX_BEAT.. => crate::fx::first_beat(id - FX_BEAT) as f32 / 32.0,
        ASSIGN..LEADER => ((id - ASSIGN) % 2) as f32,
        _ if id < XFADER && id % 6 == Param::Fader as usize => 0.0,
        _ => 0.5,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reg { pub v: f32, pub ver: u64, pub peer: u8 }

/// Controls that stay on your own computer: your room, your headphones.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Local { pub pfl: [bool; DECKS], /** The master in your headphones, blended by `cue_mix`. */ pub master_cue: bool, pub cue_mix: f32, pub phones: f32, pub master: f32 }
impl Default for Local {
    fn default() -> Self { Self { pfl: [false; DECKS], master_cue: false, cue_mix: 0.0, phones: 0.6, master: 0.7 } }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct HotCue { pub start: f64, pub end: Option<f64>, pub rgb: [u8; 3] }

/// A memory cue, or a memory loop if it has an end.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Mem { pub start: f64, pub end: Option<f64>, pub name: String }
/// More than anyone sets, and a limit for what the other side may send.
pub const MEMS: usize = 200;

/// Beat positions. A steady grid is stored as a fitted line, because the
/// millisecond rounding in rekordbox's files would otherwise add beat jitter.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Grid { pub beats: Vec<f64>, pub first: u8, pub line: Option<(f64, f64)> }

impl Grid {
    pub fn new(beats: Vec<f64>, first: u8) -> Self {
        let n = beats.len();
        let mut line = None;
        if n >= 8 {
            let mx = (n - 1) as f64 / 2.0;
            let my = beats.iter().sum::<f64>() / n as f64;
            let (mut sxy, mut sxx) = (0.0, 0.0);
            for (i, b) in beats.iter().enumerate() {
                let dx = i as f64 - mx;
                sxy += dx * (b - my);
                sxx += dx * dx;
            }
            let k = sxy / sxx;
            let a = my - k * mx;
            if k > 0.1 && beats.iter().enumerate().all(|(i, b)| (a + k * i as f64 - b).abs() < 0.0025) {
                line = Some((a, k));
            }
        }
        Self { beats, first, line }
    }
    pub fn constant(bpm: f64, offset: f64, len: f64) -> Self {
        let k = 60.0 / bpm;
        let n = (((len - offset) / k).max(8.0) as usize).min(20_000);
        Self::new((0..n).map(|i| offset + k * i as f64).collect(), 1)
    }
    pub fn is_empty(&self) -> bool { self.beats.len() < 2 }
    /// Fractional beat number at `t` seconds.
    pub fn beat_at(&self, t: f64) -> f64 {
        if let Some((a, k)) = self.line { return (t - a) / k; }
        let b = &self.beats;
        let i = b.partition_point(|x| *x <= t).clamp(1, b.len() - 1);
        (i - 1) as f64 + (t - b[i - 1]) / (b[i] - b[i - 1]).max(1e-6)
    }
    pub fn time_of(&self, beat: f64) -> f64 {
        if let Some((a, k)) = self.line { return a + k * beat; }
        let b = &self.beats;
        let i = (beat.floor().max(0.0) as usize).min(b.len() - 2);
        b[i] + (beat - i as f64) * (b[i + 1] - b[i])
    }
    pub fn bpm_at(&self, t: f64) -> f64 {
        if let Some((_, k)) = self.line { return 60.0 / k; }
        // Over eight beats: rekordbox rounds to milliseconds, which on a single
        // beat would already be an error of a fifth of a percent.
        let most = (self.beats.len() - 1) as f64;
        let i = (self.beat_at(t) - 4.0).clamp(0.0, (most - 8.0).max(0.0));
        let j = (i + 8.0).min(most);
        60.0 * (j - i) / (self.time_of(j) - self.time_of(i)).max(1e-3)
    }
    pub fn is_downbeat(&self, i: i64) -> bool { (i + self.first as i64 - 1).rem_euclid(4) == 0 }
}

/// Travels to the other DJ together with the file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TrackMeta {
    pub title: String, pub artist: String, pub key: String, pub bpm: f64,
    pub grid: Grid, pub hot: [Option<HotCue>; HOTS], pub memory: Vec<Mem>,
    /// Names of the hot cues in `hot`.
    pub names: [String; HOTS],
    /// rekordbox's own colour waveform (packed as in its files), and how much
    /// later it sits in our decoded audio.
    pub rgb: Vec<u16>, pub rgb_off: f64,
    /// Artwork as a small JPEG, at most `ART_MAX` bytes.
    pub art: Vec<u8>,
}
/// What fits into one upload to a jog display.
pub const ART_MAX: usize = 119 + 254 * 122;

impl TrackMeta {
    /// The name of hot cue `i`, as long as it is still the one from the library.
    pub fn cue_name(&self, i: usize, h: &HotCue) -> &str {
        if self.hot[i].map_or(false, |o| (o.start - h.start).abs() < 1e-6) { &self.names[i] } else { "" }
    }
}

pub struct Track {
    pub id: u64,
    pub meta: TrackMeta,
    pub rate: f64,
    /// Interleaved stereo.
    pub audio: Vec<f32>,
    /// Colour and height (r, g, b, h), `WAVE_HZ` columns per second.
    pub wave: Vec<[u8; 4]>,
    pub wave_off: f64,
    /// Where drums and other sharp sounds begin, in seconds.
    pub onsets: Vec<f64>,
    pub first_sound: f64,
    /// The big waveform: r, g, b, peak and loudness, `FINE_HZ` columns per
    /// second, then half as many on every further level.
    pub fine: Vec<Vec<[u8; 5]>>,
}
pub const WAVE_HZ: f64 = 150.0;
pub const FINE_HZ: f64 = 600.0;
impl Track {
    pub fn len_s(&self) -> f64 { self.audio.len() as f64 / 2.0 / self.rate }
}
pub type TrackRef = Arc<Track>;
