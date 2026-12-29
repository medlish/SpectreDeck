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
pub struct HotCue { pub start: f64, pub end: Option<f64>, pub rgb: [u8; 3], /** If it was placed automatically: where. */ #[serde(default)] pub spot: Option<Spot> }

/// Places a hot cue can be put on automatically.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Spot { First, /** So many beats before a drop. */ Lead(u8), Drop, Break }
impl Spot {
    pub fn name(self) -> &'static str { match self { Spot::First => "Start", Spot::Lead(64) => "-64", Spot::Lead(32) => "-32", Spot::Lead(_) => "Before drop", Spot::Drop => "Drop", Spot::Break => "Break" } }
    pub fn rgb(self) -> [u8; 3] { match self { Spot::First => [40, 226, 20], Spot::Lead(_) => [255, 140, 0], Spot::Drop => [224, 40, 35], Spot::Break => [48, 90, 255] } }
}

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

/// A beat grid in few words, for our files and for the other DJ: tempo, the first
/// beat after the start of the track and its place in the bar (1 to 4). Only an
/// uneven grid lists its beats.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Slim { pub bpm: f64, pub at: f64, pub first: u8, #[serde(default)] pub beats: Vec<f64> }

/// A correction of a beat grid by hand. `Beat`, `One` and `Fit` go by the playhead.
#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    /// Later (or earlier) by so many seconds.
    Move(f64),
    /// By half a beat: from the off-beat onto the beat.
    Half,
    /// The nearest beat comes here.
    Beat,
    /// The nearest beat is the first of its bar.
    One,
    /// Twice or half the tempo.
    Double, Halve,
    /// Another tempo. The beat last put in place by hand stays, or else the first one.
    Bpm(f64),
    /// The tempo at which that beat stays and the nearest one comes here.
    Fit,
    /// A whole new grid.
    Set(Slim),
    /// Back to the grid the track came with.
    Reset,
}

impl Slim {
    pub const BPM: std::ops::RangeInclusive<f64> = 20.0..=400.0;
    pub fn of(g: &Grid) -> Self {
        if g.is_empty() { return Self::default(); }
        if let Some((a, k)) = g.line { return Self::through(a, 60.0 / k, g.first as i64 - 1); }
        let n = g.beats.len() - 1;
        Self { bpm: 60.0 * n as f64 / (g.beats[n] - g.beats[0]).max(1e-3), at: g.beats[0], first: g.first, beats: g.beats.clone() }
    }
    /// A steady grid with a beat at `t`, which is number `place` of its bar (0 = the one).
    fn through(t: f64, bpm: f64, place: i64) -> Self {
        // Back from beat lengths, 140 would come out as 139.99999999999997.
        let round = (bpm * 1e6).round() / 1e6;
        let bpm = if (round - bpm).abs() < 1e-9 { round } else { bpm };
        let k = 60.0 / bpm;
        // A beat at the very start stays there, whatever the last digit says.
        let n = (t / k + 1e-6).floor();
        Self { bpm, at: (t - n * k).max(0.0), first: (place - n as i64).rem_euclid(4) as u8 + 1, beats: vec![] }
    }
    /// A steady grid in place of an uneven one. The tempo is the one measured in the
    /// sound (`own`). Beats and bars stay where the old grid had them, if it agrees
    /// with itself at this tempo. If it is scattered, `own` knows better, as it does
    /// about the last few milliseconds.
    pub fn steady(old: &Grid, own: &Grid) -> Self {
        let Some((at, k)) = own.line else { return Self::of(own) };
        let (y, x) = old.beats.iter().map(|b| (std::f64::consts::TAU * (b - at) / k).sin_cos()).fold((0.0, 0.0), |s, a| (s.0 + a.0, s.1 + a.1));
        if y.hypot(x) < 0.9 * old.beats.len() as f64 { return Self::of(own); }
        let aside = y.atan2(x) / std::f64::consts::TAU;
        let at = if aside.abs() < 0.1 { at } else { at + aside * k };
        let mut votes = [0; 4];
        for (i, b) in old.beats.iter().enumerate() { votes[(i as i64 + old.first as i64 - 1 - ((b - at) / k).round() as i64).rem_euclid(4) as usize] += 1; }
        let place = (0..4).max_by_key(|i| votes[*i]).unwrap_or(0);
        Self::through(at, 60.0 / k, place as i64)
    }
    pub fn grid(&self, seconds: f64) -> Grid {
        if !self.beats.is_empty() { return Grid::new(self.beats.clone(), self.first); }
        if self.bpm <= 0.0 { return Grid::default(); }
        Grid { first: self.first, ..Grid::constant(self.bpm, self.at, seconds) }
    }
    /// From a file or from the other DJ: only what a grid can be.
    pub fn is_sane(&self) -> bool {
        if self.bpm == 0.0 { return self.beats.is_empty(); }
        Self::BPM.contains(&self.bpm) && (1..=4).contains(&self.first) && self.at.is_finite()
            && if self.beats.is_empty() { (0.0..=3.01).contains(&self.at) } else { (2..=50_000).contains(&self.beats.len()) && self.beats.iter().all(|b| b.is_finite()) && self.beats.windows(2).all(|w| w[1] > w[0] + 0.01) }
    }
}

impl Grid {
    /// The number of the beat last put in place by hand, or of the first one.
    fn held(&self, by_hand: Option<f64>) -> i64 { by_hand.map_or(0, |t| self.beat_at(t).round() as i64) }
    /// This grid after a correction. `here` is the playhead, `by_hand` the place of
    /// the beat last set. The error is meant to be read by the user.
    pub fn edited(&self, e: &Edit, here: f64, by_hand: Option<f64>) -> Result<Slim, &'static str> {
        let place = |i: i64| (i + self.first as i64 - 1).rem_euclid(4);
        let slim = match (e, self.is_empty()) {
            (Edit::Set(s), _) => s.clone(),
            (Edit::Bpm(b), true) => Slim::through(here, *b, 0),
            (_, true) => return Err("This track has no beat grid yet. Enter its BPM or tap it first."),
            (Edit::Move(x), _) => self.moved(*x),
            (Edit::Half, _) => self.moved(30.0 / self.bpm_at(here)),
            (Edit::Beat, _) => self.moved(here - self.time_of(self.beat_at(here).round())),
            (Edit::One, _) => { let i = self.beat_at(here).round() as i64; Slim::of(&Grid { first: (-i).rem_euclid(4) as u8 + 1, ..self.clone() }) }
            (Edit::Double | Edit::Halve, _) => {
                // The one nearest to the playhead stays a one.
                let near = self.beat_at(here).round() as i64;
                let one = near - place(near);
                let two = *e == Edit::Double;
                if self.line.is_some() { Slim::through(self.time_of(one as f64), self.bpm_at(here) * if two { 2.0 } else { 0.5 }, 0) }
                else if two {
                    let beats: Vec<f64> = self.beats.windows(2).flat_map(|w| [w[0], (w[0] + w[1]) / 2.0]).chain(self.beats.last().copied()).collect();
                    Slim::of(&Grid::new(beats, (-2 * one).rem_euclid(4) as u8 + 1))
                } else {
                    let skip = one.rem_euclid(2);
                    let beats: Vec<f64> = self.beats.iter().skip(skip as usize).step_by(2).copied().collect();
                    Slim::of(&Grid::new(beats, (-(one - skip) / 2).rem_euclid(4) as u8 + 1))
                }
            }
            (Edit::Bpm(b), _) => { let i = self.held(by_hand); Slim::through(self.time_of(i as f64), *b, place(i)) }
            (Edit::Fit, _) => {
                let i = self.held(by_hand);
                let (from, n) = (self.time_of(i as f64), self.beat_at(here).round() - i as f64);
                if n.abs() < 16.0 { return Err("FIT needs some distance: put a beat in place with BEAT, go at least 16 beats further, and press FIT with the playhead on a beat."); }
                Slim::through(from, 60.0 * n / (here - from), place(i))
            }
            (Edit::Reset, _) => Slim::of(self),
        };
        if slim.is_sane() && slim.bpm > 0.0 { Ok(slim) } else { Err("The tempo has to be between 20 and 400 BPM.") }
    }
    fn moved(&self, x: f64) -> Slim {
        Slim::of(&Grid { beats: self.beats.iter().map(|b| b + x).collect(), first: self.first, line: self.line.map(|(a, k)| (a + x, k)) })
    }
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
    /// The grid the track came with, if `grid` was corrected by hand.
    pub base: Option<Slim>,
}
/// What fits into one upload to a jog display.
pub const ART_MAX: usize = 119 + 254 * 122;

impl TrackMeta {
    /// The name of hot cue `i`: its own, or the library's as long as it is still that one.
    pub fn cue_name(&self, i: usize, h: &HotCue) -> &str {
        if self.hot[i].map_or(false, |o| (o.start - h.start).abs() < 1e-6) { &self.names[i] } else { h.spot.map_or("", Spot::name) }
    }
}

pub struct Track {
    pub id: u64,
    pub meta: TrackMeta,
    pub rate: f64,
    /// Interleaved stereo. Shared, like all that is large, so that a correction of
    /// the beat grid makes a new track at no cost.
    pub audio: Arc<Vec<f32>>,
    /// Colour and height (r, g, b, h), `WAVE_HZ` columns per second.
    pub wave: Arc<Vec<[u8; 4]>>,
    pub wave_off: f64,
    /// Where drums and other sharp sounds begin, in seconds.
    pub onsets: Arc<Vec<f64>>,
    pub first_sound: f64,
    /// The big waveform: r, g, b, peak and loudness, `FINE_HZ` columns per
    /// second, then half as many on every further level.
    pub fine: Arc<Vec<Vec<[u8; 5]>>>,
}
pub const WAVE_HZ: f64 = 150.0;
pub const FINE_HZ: f64 = 600.0;
impl Track {
    pub fn len_s(&self) -> f64 { self.audio.len() as f64 / 2.0 / self.rate }
    /// The same track with another beat grid.
    pub fn regrid(&self, grid: &Slim, base: Option<Slim>) -> Track {
        Track { meta: TrackMeta { grid: grid.grid(self.len_s()), base, ..self.meta.clone() }, audio: self.audio.clone(), wave: self.wave.clone(), onsets: self.onsets.clone(), fine: self.fine.clone(), ..*self }
    }
}
pub type TrackRef = Arc<Track>;
