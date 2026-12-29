//! The window. Reads a copy of the state, sends inputs; never touches sound directly.
//! The layout follows rekordbox's performance view, so hands and eyes find
//! everything where they expect it: waveforms on top, decks around the mixer,
//! browser below. In a session every control also shows who moved it last.
use crate::audio::{self, AudioCfg};
use crate::control::{Action, Input, Miss};
use crate::eggs::{self, Egg};
use crate::files::{Files, Gone};
use crate::fx;
use crate::keys::{self, Key as Tone, Style};
use crate::library::{self, Job, Playlist, Row, Source};
use crate::midi::{self, Bind, Pads};
use crate::model::{Grid, *};
use crate::net::{self, Phase};
use crate::partner::{self, Look};
use crate::node::{Booth, Cmd, Node, UiEvent, View};
use crate::thumbs::{rgb, shrink, Thumbs};
use eframe::egui::{self, *};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::AtomicU32;
use std::time::{Duration, Instant};

/// The app's name, and the one it had up to 0.8 (its settings are taken over).
pub const NAME: &str = "SpectreDeck";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const OLD_NAMES: [&str; 2] = ["WreckordBox", "B2Boss"];
const BG: Color32 = Color32::from_rgb(0x0C, 0x0C, 0x0C);
const PANEL: Color32 = Color32::from_rgb(0x1C, 0x1C, 0x1C);
const RAISED: Color32 = Color32::from_rgb(0x2E, 0x2E, 0x2E);
const HOVER: Color32 = Color32::from_rgb(0x3D, 0x3D, 0x3D);
const WELL: Color32 = Color32::BLACK;
const LINE: Color32 = Color32::from_rgb(0x34, 0x34, 0x34);
const INK: Color32 = Color32::from_rgb(0xEC, 0xEC, 0xEC);
const MUTED: Color32 = Color32::from_rgb(0x9A, 0x9A, 0x9A);
/// The colours of the lamps on the hardware.
const CUE: Color32 = Color32::from_rgb(0xFF, 0x8C, 0x1A);
const PLAY: Color32 = Color32::from_rgb(0x3C, 0xD6, 0x5A);
const SYNC: Color32 = Color32::from_rgb(0x4A, 0xA8, 0xFF);
/// Memory cues, red as everywhere at Pioneer.
const MEMORY: Color32 = Color32::from_rgb(0xFF, 0x3B, 0x30);
const SELECT: Color32 = Color32::from_rgb(0x1F, 0x4B, 0x78);
/// Your colour and the other DJ's, as chosen by each of you.
static COLORS: [AtomicU32; 2] = [AtomicU32::new(0x4AA8FF), AtomicU32::new(0xD07CFF)];
const PALETTE: [[u8; 3]; 10] = [[0x4A, 0xA8, 0xFF], [0x2E, 0xD8, 0xD0], [0x3C, 0xD6, 0x5A], [0xC6, 0xE8, 0x3A], [0xFF, 0xD2, 0x3C], [0xFF, 0x8C, 0x1A], [0xFF, 0x5A, 0x4A], [0xFF, 0x6E, 0xB4], [0xD0, 0x7C, 0xFF], [0xEC, 0xEC, 0xEC]];
fn color(i: usize) -> Color32 { let [_, r, g, b] = COLORS[i].load(std::sync::atomic::Ordering::Relaxed).to_be_bytes(); Color32::from_rgb(r, g, b) }
fn me() -> Color32 { color(0) }
fn them() -> Color32 { color(1) }
fn apart(a: [u8; 3], b: [u8; 3]) -> i32 { (0..3).map(|i| (a[i] as i32 - b[i] as i32).pow(2)).sum() }
/// Both colours as shown on this screen. Too dark ones are lifted, and if both of
/// you chose about the same, the other DJ gets the most different one here.
fn pair(mine: [u8; 3], theirs: [u8; 3]) -> [[u8; 3]; 2] {
    let lift = |c: [u8; 3]| { let top = c.into_iter().max().unwrap_or(0); if top >= 150 { c } else { c.map(|v| (v as u32 * 150 / top.max(1) as u32).max(60) as u8) } };
    let a = lift(mine);
    let b = if theirs == [0; 3] { [0xD0, 0x7C, 0xFF] } else { lift(theirs) };
    if apart(a, b) >= 6000 { return [a, b]; }
    [a, PALETTE[..9].iter().copied().max_by_key(|p| apart(a, *p)).unwrap()]
}

fn stroke(w: f32, c: Color32) -> Stroke { Stroke::new(w, c) }
fn bold(size: f32) -> FontId { FontId::new(size, FontFamily::Name("bold".into())) }
/// A track's tempo in the list. Your own correction counts first.
fn tempo(r: &Row) -> f64 { crate::analysis::fixed_bpm(&r.path).unwrap_or(r.bpm) }
fn text(size: f32) -> FontId { FontId::proportional(size) }

/// Skips assignments a newer version no longer knows, instead of losing all settings.
fn known<'a, D: serde::Deserializer<'a>>(d: D) -> Result<Vec<Bind>, D::Error> {
    Ok(Vec::<serde_json::Value>::deserialize(d)?.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect())
}
/// One part that cannot be read must not cost all the others.
fn or_default<'a, D: serde::Deserializer<'a>, T: Default + serde::de::DeserializeOwned>(d: D) -> Result<T, D::Error> {
    Ok(serde_json::from_value(serde_json::Value::deserialize(d)?).unwrap_or_default())
}
/// Widths of the browser's columns in points; the title takes a share of the rest.
#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Cols { preview: f32, title: f32, bpm: f32, key: f32, time: f32 }
impl Default for Cols { fn default() -> Self { Self { preview: 0.0, title: 0.58, bpm: 66.0, key: 52.0, time: 66.0 } } }
impl Cols {
    /// Left edges of deck mark, preview, artwork, title, artist, BPM, key and
    /// time in a list `w` wide, with artwork `art` wide. Title and artist always keep some room.
    fn edges(&self, w: f32, art: f32) -> [f32; 8] {
        let c = |v: f32, a: f32, b: f32| if v.is_finite() { v.clamp(a, b) } else { a };
        let (bpm, key, time) = (c(self.bpm, 40.0, 140.0), c(self.key, 30.0, 120.0), c(self.time, 44.0, 140.0));
        let most = (w - 54.0 - art - 8.0 - bpm - key - time - 160.0).max(60.0);
        let pre = if self.preview <= 0.0 { (w * 0.19).clamp(170.0, 280.0) } else { c(self.preview, 60.0, 900.0) }.min(most);
        let x3 = 54.0 + pre + 4.0 + art + 4.0;
        let x5 = w - time - key - bpm;
        [4.0, 54.0, 54.0 + pre + 4.0, x3, x3 + (x5 - x3) * c(self.title, 0.15, 0.85), x5, w - time - key, w - time]
    }
    /// Moves the left edge of column `i` by `dx`.
    fn drag(&mut self, i: usize, dx: f32, w: f32, art: f32) {
        let x = self.edges(w, art);
        match i {
            2 => self.preview = (x[2] - x[1] - 4.0 + dx).max(60.0),
            4 => self.title = ((x[4] - x[3] + dx) / (x[5] - x[3]).max(1.0)).clamp(0.15, 0.85),
            5 => self.bpm = (self.bpm - dx).clamp(40.0, 140.0),
            6 => { let d = dx.clamp(40.0 - self.bpm, self.key - 30.0); self.bpm += d; self.key -= d; }
            _ => { let d = dx.clamp(30.0 - self.key, self.time - 44.0); self.key += d; self.time -= d; }
        }
    }
    fn reset(&mut self, i: usize) { let d = Self::default(); match i { 2 => self.preview = d.preview, 4 => self.title = d.title, _ => (self.bpm, self.key, self.time) = (d.bpm, d.key, d.time) } }
}
/// Where the browser was: playlist, selected track, open folders, sorting, size.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Browser { list: Option<String>, track: String, folders: Vec<String>, sort: Column, down: bool, wide: bool }

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings { pub name: String, /** Your colour in a session. */ pub color: [u8; 3], pub audio: AudioCfg, pub library: String, /** Key of rekordbox's library, for builds without one. */ pub library_key: String, #[serde(deserialize_with = "known")] pub controls: Vec<Bind>, /** Measured wheel steps per turn, per controller. */ #[serde(deserialize_with = "or_default")] pub turns: HashMap<String, f64>, /** Only in files from before 0.8. */ #[serde(skip_serializing)] quant: Option<[bool; DECKS]>, #[serde(skip_serializing)] keylock: Option<[bool; DECKS]>, /** As you left it last time. */ #[serde(deserialize_with = "or_default")] pub booth: Booth, #[serde(deserialize_with = "or_default")] pub pads: Pads, #[serde(deserialize_with = "or_default")] pub browser: Browser, pub zoom: f32, /** Browser columns: preview (0 = automatic), title's share, BPM, key, time. */ #[serde(deserialize_with = "or_default")] pub cols: Cols, /** Ask the router to open a port. */ /** Use the MIDI assignments you changed in rekordbox. */ pub rb_midi: bool, /** Recordings: folder (empty = the usual one), and whether to wait for music. */ pub rec_dir: String, pub rec_wait: bool, /** Seconds of silence that end a recording (0 = never). */ pub rec_stop: u32, pub upnp: bool, /** Listen to an XDJ or CDJ over HID, and the deck it plays. */ pub player_hid: bool, #[serde(deserialize_with = "or_default")] pub player_decks: HashMap<String, usize>, pub jog_waves: bool, /** Draw them the way rekordbox does. */ pub jog_rb: bool, /** Found out by the test: what the display takes for each tempo range. */  /** Hot cues on a paused deck play only while held. */ pub gate: bool, /** Memory cues can't be called while playing. */ pub mem_lock: bool, /** Beats of the 4 BEAT button. */ pub loop_beats: f32, /** How keys are written. */ #[serde(deserialize_with = "or_default")] pub keys: Style, /** Tracks up to this many steps on the wheel from the master are marked; -1 marks none. */ pub key_steps: i32, /** One tempo per track, whatever its library says. */ pub steady: bool, /** Longer tracks (minutes) are not measured; 0 = no limit. */ pub measure_max: u32, /** Size of the whole interface; it never gets larger than the window allows. */ pub ui_zoom: f32, /** Height of the big waveforms, against the usual one. */ pub wave_size: f32, /** Width of the playlists. */ pub tree_width: f32, /** The small waveform stands on its bottom line. */ pub half_wave: bool, pub fx_bar: bool, pub eggs: bool, /** Show the other DJ what you browse and listen to. */ pub share: bool, pub four_decks: bool, pub mixer: bool, pub ring: f64 }
impl Default for Settings {
    fn default() -> Self {
        Self { name: std::env::var("USERNAME").unwrap_or_else(|_| "DJ".into()), color: PALETTE[0], audio: AudioCfg::default(), turns: HashMap::new(), library: String::new(), library_key: String::new(), controls: vec![], quant: None, keylock: None, booth: Booth::default(), pads: Pads::default(), browser: Browser::default(), zoom: 9.0, cols: Cols::default(), rb_midi: true, rec_dir: String::new(), rec_wait: true, rec_stop: 30, upnp: true, player_hid: false, player_decks: HashMap::new(), jog_waves: true, jog_rb: true,  gate: true, mem_lock: true, loop_beats: 4.0, keys: Style::Library, key_steps: 1, steady: true, measure_max: 30, ui_zoom: 1.0, wave_size: 1.0, tree_width: 240.0, half_wave: true, fx_bar: true, eggs: true, share: true, four_decks: false, mixer: true, ring: 1.0 }
    }
}
/// The least room that all controls need, in points.
const ROOM: [f32; 2] = [1180.0, 720.0];
const UI_ZOOM: (f32, f32) = (0.7, 3.0);
/// Narrowest and widest the playlists can be.
const TREE: (f32, f32) = (130.0, 480.0);

fn settings_path() -> Option<PathBuf> { settings_in(NAME) }
fn settings_in(folder: &str) -> Option<PathBuf> { std::env::var_os("APPDATA").or_else(|| std::env::var_os("XDG_CONFIG_HOME")).map(|p| PathBuf::from(p).join(folder).join("settings.json")) }
impl Settings {
    pub fn load() -> Self { [NAME].into_iter().chain(OLD_NAMES).filter_map(settings_in).find_map(|p| std::fs::read(p).ok()).map(|b| Self::parse(&b)).unwrap_or_default() }
    fn parse(b: &[u8]) -> Self {
        let mut s: Self = serde_json::from_slice(b).unwrap_or_default();
        if let Some(q) = s.quant.take() { s.booth.quant = q; }
        if let Some(k) = s.keylock.take() { s.booth.keylock = k; }
        s.booth = s.booth.sane();
        for (x, lo, hi) in [(&mut s.ui_zoom, UI_ZOOM.0, UI_ZOOM.1), (&mut s.wave_size, 0.2, 5.0)] { *x = if x.is_finite() { x.clamp(lo, hi) } else { 1.0 }; }
        s.tree_width = if s.tree_width.is_finite() { s.tree_width.clamp(TREE.0, TREE.1) } else { 240.0 };
        s.zoom = if s.zoom.is_finite() { s.zoom.clamp(1.5, 60.0) } else { 9.0 };
        s
    }
    fn save(&self) {
        let Some(p) = settings_path() else { return };
        let _ = p.parent().map(std::fs::create_dir_all);
        // Written beside the old file and then swapped, so a crash leaves one of them whole.
        let new = p.with_extension("new");
        if let Ok(b) = serde_json::to_vec_pretty(self) { if std::fs::write(&new, b).is_ok() { let _ = std::fs::rename(&new, &p); } }
    }
}

/// Command-line switches used for testing.
#[derive(Default, Clone)]
pub struct Args { pub db: Option<PathBuf>, pub load: [Option<(PathBuf, f64)>; DECKS], pub rows: [Option<usize>; DECKS], pub host_file: Option<PathBuf>, pub join_file: Option<PathBuf>, pub name: Option<String>, pub play: bool, pub settings: bool, pub knobs: bool, pub window: bool, pub example: bool }

/// Tapping along to a track. The first and the last tap tell the tempo, so it gets
/// more exact with every tap.
#[derive(Default)]
struct Tap { first: Option<Instant>, last: Option<Instant>, n: u32 }
impl Tap {
    /// A pause this long begins anew, or, after enough taps, ends the tapping.
    const PAUSE: Duration = Duration::from_millis(1600);
    fn hit(&mut self, now: Instant) {
        if self.last.map_or(true, |l| now.duration_since(l) > Self::PAUSE) { *self = Self { first: Some(now), last: Some(now), n: 1 }; } else { self.last = Some(now); self.n += 1; }
    }
    /// Beats per minute, as heard.
    fn bpm(&self) -> Option<f64> { let (a, b) = self.first.zip(self.last)?; (self.n >= 4).then(|| 60.0 * (self.n - 1) as f64 / b.duration_since(a).as_secs_f64().max(1e-3)) }
    /// The result, once.
    fn done(&mut self, now: Instant) -> Option<f64> {
        if self.last.map_or(true, |l| now.duration_since(l) < Self::PAUSE) { return None; }
        let b = self.bpm().filter(|_| self.n >= 8);
        *self = Self::default();
        b
    }
}

#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
enum Column { #[default] List, Title, Artist, Bpm, Key, Time }

pub struct App {
    node: Node, set: Settings, args: Args, files: Files,
    lib: Option<Box<dyn Source>>, marks: HashMap<String, Vec<library::Mark>>, lib_error: String, tree: Vec<Playlist>, open_list: Option<String>, rows: Vec<Row>, search: String, shown: Vec<usize>, sel: usize, scroll_to: bool,
    /// Browser cursor: in the tree (as with Back) or in the track list.
    in_tree: bool, open_folders: HashSet<String>, tree_sel: usize, tree_scroll: bool,
    sort: (Column, bool), wide: bool, thumbs: Thumbs,
    /// Which library row a loaded track came from, for its artwork.
    row_of: HashMap<u64, String>, loading_row: [Option<(u64, String)>; DECKS],
    overview: [(u64, Vec<[u8; 4]>, Option<TextureHandle>); DECKS],
    /** The pads show the beat grid's controls instead. */ grid_tab: [bool; DECKS], /** The interface's size as it is, and while the slider is held. */ zoomed: f32, zooming: Option<f32>, /** Where a playing deck will jump when the mouse lets go of its small waveform. */ aim: [Option<f64>; DECKS], tap: [Tap; DECKS], /** When corrected beat grids were last written down. */ kept: Instant,
    defaults_in: bool, began: Instant, /** When something to remember last changed. */ unsaved: Option<Instant>,
    /// A surprise playing on a deck, and its pictures.
    egg: [Option<(Egg, Instant)>; DECKS], film: Vec<(Egg, Vec<TextureHandle>)>,
    code: String, joining: bool, notice: Option<(String, Instant)>, /** The recording the notice is about. */ saved: Option<PathBuf>, /** There was no sound a moment ago. */ mute: bool, /** The last press of a LOAD button. */ pressed_load: Option<(usize, Instant)>, show_settings: bool, devices: Vec<(String, String)>, /** The track being dragged out of the list, and where it can go. */ drag: Option<Row>, drops: Vec<(Rect, usize)>, /** Asked to end the recording. */ stopping: bool, /** Asked to close while something plays. */ closing: bool, sure: bool, /** The deck whose waveform the mouse holds. */ grab: Option<usize>, learn: usize, tab: usize, /** Scroll position and height of the tree and the track list. */ scrolled: [(f32, f32); 2], copied: Option<Instant>, zoom: f32,
    /// Which deck the left and right panel show, as with the controller's deck buttons.
    shown_decks: [usize; 2],
    /// What the other DJ was last told you are looking at.
    told: Option<(Look, Instant)>,
    /// The example of a partner at work, from the preferences.
    example: Option<Instant>,
    /// Which CUE buttons were on a moment ago; the last one is MASTER CUE.
    had_cue: [bool; DECKS + 1],
    /// Interruptions counted so far and when, and when we last said so.
    gaps: (u32, Instant), warned: Option<Instant>,
}

/// Why there is no sound in the headphones, and what to do.
fn no_phones(controllers: &[String], devices: &[(String, String)], now: &AudioCfg) -> String {
    let model = |n: &str| n.split([' ', '(', ')', ':']).find(|w| w.starts_with("DDJ") || w.starts_with("XDJ")).map(String::from);
    let own = controllers.iter().filter_map(|n| model(n)).find_map(|m| devices.iter().find(|d| d.0.starts_with("asio:") && d.1.contains(&m)).or(devices.iter().find(|d| d.1.contains(&m))));
    match own {
        Some(d) if d.0 == now.device && !now.exclusive => "No headphone output: switch on Exclusive mode under Preferences, Audio.".into(),
        Some(d) if d.0 != now.device => format!("The sound device in use has no headphone output. Choose “{}” under Preferences, Audio.", d.1),
        _ => "The sound device in use has no headphone output. Choose your controller under Preferences, Audio.".into(),
    }
}

fn learnable() -> Vec<(String, Action)> {
    use Action::*;
    let mut v = vec![];
    for d in 0..DECKS {
        let n = d + 1;
        for (s, a) in [("play", Play(d)), ("cue", Cue(d)), ("back to the start", ToStart(d)), ("sync", Sync(d)), ("master", Leader(d)), ("select", Layer(d)), ("load", LoadSelected(d)), ("headphone cue", Pfl(d)), ("tempo fader", Tempo(d)), ("tempo range", TempoRange(d)), ("tempo reset", TempoReset(d)), ("quantize", Quantize(d)), ("master tempo", KeyLock(d)),
            ("jog wheel touch", JogTouch(d)), ("jog wheel top", JogScratch(d)), ("jog wheel side", JogBend(d)), ("loop in", LoopIn(d)), ("loop out", LoopOut(d)), ("4-beat loop / exit", LoopToggle(d)),
            ("memory cue back", MemCall(d, -1)), ("memory cue forward", MemCall(d, 1)), ("save memory cue", MemSet(d)), ("delete memory cue", MemDelete(d)), ("reloop", Reloop(d)), ("halve loop", LoopScale(d, 0.5)), ("double loop", LoopScale(d, 2.0)), ("gain", Mix(mix_id(d, Param::Gain))), ("high", Mix(mix_id(d, Param::High))), ("mid", Mix(mix_id(d, Param::Mid))), ("low", Mix(mix_id(d, Param::Low))), ("filter", Mix(mix_id(d, Param::Filter))), ("channel fader", Mix(mix_id(d, Param::Fader)))] {
            v.push((format!("Deck {n} {s}"), a));
        }
        for i in 0..8 { v.push((format!("Deck {n} hot cue {}", (b'A' + i as u8) as char), HotCue(d, i))); }
    }
    v.extend([("Crossfader".into(), Mix(XFADER)), ("Headphone mix".into(), CueMix), ("Headphone level".into(), Phones), ("Headphone master cue".into(), MasterCue), ("Master level".into(), Master), ("Beat FX on/off".into(), FxOn), ("Beat FX level".into(), Mix(FX_LEVEL)), ("Beat FX next".into(), FxNext(1)), ("Beat FX shorter".into(), FxBeat(-1)), ("Beat FX longer".into(), FxBeat(1)), ("Browse knob".into(), Browse), ("Browse press".into(), Enter), ("Back".into(), Back), ("View".into(), View), ("Preview selected track".into(), Preview), ("Preview: 30 seconds ahead".into(), PreviewSkip), ("Browse up".into(), BrowseStep(-1)), ("Browse down".into(), BrowseStep(1)), ("Waveform zoom".into(), Zoom)]);
    v
}

/// One visible line of the playlist tree.
struct Branch { depth: usize, id: Option<String>, name: String, folder: bool, smart: bool, open: bool }

impl App {
    pub fn new(cc: &eframe::CreationContext, args: Args) -> Self {
        style(&cc.egui_ctx);
        let mut set = Settings::load();
        if let Some(p) = settings_path() { if let Some(f) = p.parent() { crate::analysis::open(f); } }
        if let Some(n) = &args.name { set.name = n.clone(); }
        let node = Node::start(set.audio.clone(), set.controls.clone(), set.turns.clone(), set.rb_midi, true);
        *node.name.lock() = set.name.clone();
        node.upnp.store(set.upnp, std::sync::atomic::Ordering::Relaxed);
        let _ = node.cmd.send(Cmd::Defaults(Box::new(set.booth.clone())));
        let _ = node.cmd.send(Cmd::Ring(set.ring));
        let _ = node.cmd.send(Cmd::Gate(set.gate));
        let _ = node.cmd.send(Cmd::MemLock(set.mem_lock));
        let _ = node.cmd.send(Cmd::AutoLoop(set.loop_beats));
        crate::analysis::STEADY.store(set.steady, std::sync::atomic::Ordering::Relaxed);
        crate::analysis::LIMIT.store(set.measure_max, std::sync::atomic::Ordering::Relaxed);
        node.midi.lock().camelot = set.keys != Style::Musical;
        node.midi.lock().set_pads(&set.pads);
        node.midi.lock().decks = set.player_decks.iter().filter(|x| *x.1 < DECKS || *x.1 == midi::BY_CHANNEL).map(|x| (x.0.clone(), *x.1)).collect();
        node.players.want.store(set.player_hid, std::sync::atomic::Ordering::Relaxed);
        crate::log::note(format!("Settings: player over HID {}, jog displays {}, like rekordbox {}, assignments from rekordbox {}", set.player_hid, set.jog_waves, set.jog_rb, set.rb_midi));
        node.screens.want.store(set.jog_waves, std::sync::atomic::Ordering::Relaxed);
        node.screens.rekordbox.store(set.jog_rb, std::sync::atomic::Ordering::Relaxed);
        let mut a = Self {
            node, set, files: Files::start(), lib: None, marks: HashMap::new(), lib_error: String::new(), tree: vec![], open_list: None, rows: vec![], search: String::new(), shown: vec![], sel: 0, scroll_to: false,
            in_tree: false, open_folders: HashSet::new(), tree_sel: 0, tree_scroll: false, sort: (Column::List, true), wide: false, thumbs: Thumbs::new(&cc.egui_ctx),
            row_of: HashMap::new(), loading_row: Default::default(), overview: Default::default(), grid_tab: [false; DECKS], zoomed: 1.0, zooming: None, aim: [None; DECKS], tap: Default::default(), kept: Instant::now(), defaults_in: false, began: Instant::now(), unsaved: None, mute: false, pressed_load: None, egg: [None; DECKS], film: vec![],
            code: String::new(), joining: false, notice: None, saved: None, show_settings: args.settings, devices: audio::devices(), drag: None, drops: vec![], stopping: false, closing: false, sure: false, grab: None, learn: 0, tab: 0, scrolled: [(0.0, 300.0); 2], copied: None, zoom: 0.0, shown_decks: [0, 1], told: None, had_cue: [false; DECKS + 1], gaps: (0, Instant::now()), warned: None, example: args.example.then(Instant::now), args,
        };
        (a.zoom, a.wide) = (a.set.zoom, a.set.browser.wide);
        a.open_library();
        a.resume();
        for d in 0..DECKS {
            if let Some((p, bpm)) = a.args.load[d].clone() {
                let mut j = Job::for_file(&p);
                j.row.bpm = bpm;
                if bpm > 0.0 { j.grid = Some(Grid::constant(bpm, 0.0, 600.0)); }
                let _ = a.node.cmd.send(Cmd::Load(d, j));
            }
            if let Some(i) = a.args.rows[d] { a.sel = i; a.load(d); }
        }
        if a.args.rows.iter().any(|r| r.is_some()) { a.sel = 0; }
        if a.args.host_file.is_some() { let _ = a.node.net.send(net::Cmd::Host); }
        a
    }

    fn open_library(&mut self) {
        let p = self.args.db.clone().unwrap_or_else(|| if self.set.library.trim().is_empty() { library::default_db() } else { PathBuf::from(self.set.library.trim()) });
        self.lib = None; self.tree.clear(); self.rows.clear(); self.shown.clear(); self.lib_error.clear();
        match library::open(&p, &self.set.library_key).and_then(|l| Ok((l.playlists()?, l))) {
            Ok((t, l)) => { self.tree = t; self.marks = l.all_cues().unwrap_or_default(); *self.node.own.lock() = l.tracks(None).unwrap_or_default().iter().map(|r| net::Own::new(&r.title, &r.artist, r.bpm, &r.path)).collect(); self.lib = Some(l); self.show_list(None); }
            Err(e) => self.lib_error = format!("{e:#}"),
        }
    }
    /// Opens the browser where it was last time.
    fn resume(&mut self) {
        fn has(l: &[Playlist], id: &str) -> bool { l.iter().any(|p| p.id == id && !p.folder && !p.smart || has(&p.children, id)) }
        let b = self.set.browser.clone();
        self.open_folders = b.folders.into_iter().collect();
        if b.list.as_ref().map_or(false, |l| has(&self.tree, l)) { self.show_list(b.list); } else if b.list.is_some() { return; }
        self.sort = (b.sort, !b.down);
        self.filter();
        if let Some(i) = self.shown.iter().position(|i| self.rows[*i].id == b.track) { self.sel = i; }
        self.tree_sel = self.branches().iter().position(|x| !x.folder && x.id == self.open_list).unwrap_or(0);
        self.tree_scroll = true;
    }
    /// Remembers what you changed. Writes a second after the last change, so a
    /// turning knob does not keep the disk busy.
    fn remember(&mut self, v: &View) {
        let booth = Booth::read(&v.decks, &v.mix, &v.local);
        if booth == self.set.booth || self.began.elapsed() > Duration::from_secs(2) { self.defaults_in = true; }
        // In a session the booth may be the other DJ's work.
        let booth = if self.defaults_in && !v.connected { booth } else { self.set.booth.clone() };
        let pads = self.node.midi.lock().pads();
        let browser = if self.lib.is_none() { self.set.browser.clone() } else {
            let mut folders: Vec<String> = self.open_folders.iter().cloned().collect();
            folders.sort();
            Browser { list: self.open_list.clone(), track: self.shown.get(self.sel).map_or(String::new(), |i| self.rows[*i].id.clone()), folders, sort: self.sort.0, down: !self.sort.1, wide: self.wide }
        };
        if booth != self.set.booth || pads != self.set.pads || browser != self.set.browser || self.zoom != self.set.zoom {
            (self.set.booth, self.set.pads, self.set.browser, self.set.zoom) = (booth, pads, browser, self.zoom);
            self.unsaved = Some(Instant::now());
        }
        if self.unsaved.map_or(false, |t| t.elapsed() > Duration::from_secs(1)) { self.unsaved = None; self.set.save(); }
        if self.kept.elapsed() > Duration::from_secs(1) { self.kept = Instant::now(); crate::analysis::save(); }
    }
    fn show_list(&mut self, id: Option<String>) {
        if let Some(l) = &self.lib {
            match l.tracks(id.as_deref()) { Ok(r) => { self.rows = r; self.own_tempos(); } Err(e) => self.say(format!("{e:#}")) }
        }
        self.files.check(self.rows.iter().map(|r| r.path.clone()).collect());
        self.open_list = id; self.sel = 0; self.scroll_to = true; self.sort = (Column::List, true);
        self.filter();
    }
    fn filter(&mut self) {
        let q = self.search.to_lowercase();
        let r = &self.rows;
        self.shown = (0..r.len()).filter(|i| q.split_whitespace().all(|w| r[*i].title.to_lowercase().contains(w) || r[*i].artist.to_lowercase().contains(w))).collect();
        let (c, up) = self.sort;
        match c {
            Column::List => {}
            Column::Title => self.shown.sort_by_cached_key(|i| r[*i].title.to_lowercase()),
            Column::Artist => self.shown.sort_by_cached_key(|i| r[*i].artist.to_lowercase()),
            Column::Bpm => self.shown.sort_by_cached_key(|i| (tempo(&r[*i]) * 1000.0) as i64),
            Column::Time => self.shown.sort_by_key(|i| r[*i].length),
            Column::Key => self.shown.sort_by_cached_key(|i| { let k = &r[*i].key; (Tone::read(k, 0).map_or((99, false), |x| (x.n, x.minor)), k.clone()) }),
        }
        if !up { self.shown.reverse(); }
        self.sel = self.sel.min(self.shown.len().saturating_sub(1));
    }
    fn surprise(&mut self, ctx: &Context, d: usize, e: Egg) {
        if !self.set.eggs { return; }
        if !self.film.iter().any(|f| f.0 == e) {
            let f = (0..eggs::length(e)).map(|n| ctx.load_texture("egg", ColorImage::from_rgb([eggs::SIZE; 2], &eggs::draw(e, n)), TextureOptions::LINEAR)).collect();
            self.film.push((e, f));
        }
        self.egg[d] = Some((e, Instant::now()));
        self.node.screens.eggs.lock().push((d, e));
    }
    fn say(&mut self, s: String) { self.notice = Some((s, Instant::now())); self.saved = None; }
    fn act(&self, a: Action) { let _ = self.node.input.send(Input::Act(a, 1.0)); }
    fn send(&self, a: Action, v: f64) { let _ = self.node.input.send(Input::Act(a, v)); }
    fn load(&mut self, d: usize) {
        let Some(r) = self.shown.get(self.sel).map(|i| self.rows[*i].clone()) else { return };
        let v = self.node.view.lock().decks[d];
        if v.playing { return self.say(format!("Deck {} is playing. Stop it before loading another track.", d + 1)); }
        match self.lib.as_ref().map(|l| l.prepare(&r)) {
            Some(Ok(j)) => { self.node.preview.stop(); self.thumb(&r); self.loading_row[d] = Some((v.track, r.id.clone())); let _ = self.node.cmd.send(Cmd::Load(d, j));
                // Never load out of sight: PLAY on the controller would start another deck.
                // A single player has its deck to itself and covers no other.
                if !self.shown_decks.contains(&d) && !self.node.midi.lock().decks.values().any(|x| *x == d) {
                    self.shown_decks[d % 2] = d;
                    if !self.node.midi.lock().names.is_empty() { self.say(format!("Loading on deck {}. Your controller is on deck {}: press its DECK button to play this one.", d + 1, (d ^ 2) + 1)); }
                }
            }
            Some(Err(e)) => self.say(format!("{e:#}")),
            None => {}
        }
    }
    /// Instant doubles, as with Pioneer: LOAD pressed twice.
    fn double(&mut self, d: usize) {
        let o = self.shown_decks[(d + 1) % 2];
        let v = self.node.view.lock().clone();
        let Some(from) = [o, o ^ 2].into_iter().find(|o| v.tracks[*o].is_some()) else { return self.say(format!("Instant doubles: deck {} has no track.", o + 1)) };
        if v.decks[d].playing { return self.say(format!("Deck {} is playing. Stop it before loading another track.", d + 1)); }
        self.loading_row[d] = None;
        let _ = self.node.cmd.send(Cmd::Double(d, from));
        self.say(format!("Instant doubles: deck {} plays along with deck {}.", d + 1, from + 1));
    }
    /// Holding the large waveform is holding the record: drag it and the deck follows,
    /// let go and it plays on, or stays where you put it.
    fn hold_wave(&mut self, ui: &Ui, r: Rect, v: &View, d: usize) {
        if v.tracks[d].is_none() && self.grab != Some(d) { return; }
        let resp = ui.interact(r, ui.id().with(("hold", d)), Sense::drag()).on_hover_cursor(CursorIcon::Grab);
        let say = |a, x| { let _ = self.node.input.send(Input::Act(a, x)); };
        if resp.drag_started_by(PointerButton::Primary) { say(Action::JogTouch(d), 1.0); self.grab = Some(d); }
        if self.grab == Some(d) {
            let secs = -resp.drag_delta().x as f64 * self.zoom as f64 / r.width() as f64 * v.decks[d].tempo;
            if secs != 0.0 { let _ = self.node.input.send(Input::Act(Action::JogScratch(d), crate::control::ticks(secs))); }
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            if !resp.dragged() { let _ = self.node.input.send(Input::Act(Action::JogTouch(d), 0.0)); self.grab = None; }
        }
    }
    /// A track dragged out of the list: shows where it would go, and loads it there.
    fn drop_track(&mut self, ctx: &Context, v: &View) {
        let Some(row) = self.drag.clone() else { return };
        let (at, down, esc) = ctx.input(|i| (i.pointer.latest_pos(), i.pointer.primary_down(), i.key_pressed(Key::Escape)));
        let to = at.and_then(|p| self.drops.iter().copied().find(|(r, _)| r.contains(p)));
        if esc { self.drag = None; return; }
        if !down { self.drag = None; if let Some((_, d)) = to { self.load(d); } return; }
        let Some(p) = at else { return };
        let g = ctx.layer_painter(LayerId::new(Order::Tooltip, Id::new("drag")));
        let mut words = short_text(&row.title, 42);
        let mut c = INK;
        if let Some((_, d)) = to {
            let busy = v.decks[d].playing;
            c = if busy { Color32::from_rgb(0xFF, 0x4B, 0x40) } else { PLAY };
            for (r, _) in self.drops.iter().filter(|x| x.1 == d) { g.rect(r.shrink(1.5), 0.0, c.gamma_multiply(0.14), stroke(3.0, c), StrokeKind::Inside); }
            words = if busy { format!("Deck {} is playing", d + 1) } else { format!("Load on deck {}: {words}", d + 1) };
        }
        let t = g.layout_no_wrap(words, bold(15.0), Color32::BLACK);
        let b = Rect::from_min_size(p + vec2(14.0, 10.0), t.size() + vec2(16.0, 8.0));
        g.rect_filled(b, 4.0, c);
        g.galley(b.min + vec2(8.0, 4.0), t, Color32::BLACK);
        ctx.set_cursor_icon(CursorIcon::Grabbing);
    }
    /// Where recordings go.
    fn rec_dir(&self) -> PathBuf { if self.set.rec_dir.trim().is_empty() { crate::record::folder() } else { PathBuf::from(self.set.rec_dir.trim()) } }
    /// The recording button: arms, disarms, and asks before it ends a recording.
    fn rec_button(&mut self, ui: &mut Ui) {
        use crate::record::{State, WAIT};
        const RED: Color32 = Color32::from_rgb(0xE5, 0x2B, 0x2B);
        let s = self.node.recorder.state();
        let blink = ui.input(|i| i.time) % 1.0 < 0.6;
        let (words, hint) = match &s {
            State::Off => ("REC".to_string(), if self.set.rec_wait { "Record the master. It waits until a track has played for 10 seconds, and includes those." } else { "Record the master" }.to_string()),
            State::Armed(h) if *h < 0.2 => ("REC waits".into(), "Waiting for music. The recording begins once a track has played for 10 seconds, and includes those. Click to cancel.".into()),
            State::Armed(h) => (format!("REC in {:.0}", (WAIT - h).max(0.0).ceil()), "Keeps this if the music goes on. Click to cancel.".into()),
            State::On(t, p) => (format!("REC {}", rec_time(*t)), format!("Recording to {}\nClick to stop", p.display())),
        };
        let on = matches!(s, State::On(..));
        let t = ui.painter().layout_no_wrap(words, bold(14.0), if on { Color32::WHITE } else { INK });
        let (r, resp) = ui.allocate_exact_size(vec2(t.size().x + 32.0, 22.0), Sense::click());
        ui.painter().rect_filled(r, 3.0, if on { RED } else if resp.hovered() { HOVER } else { RAISED });
        if matches!(s, State::Armed(_)) { ui.painter().rect_stroke(r, 3.0, stroke(1.5, RED), StrokeKind::Inside); }
        let dot = if on { Color32::WHITE } else { RED };
        let c = pos2(r.left() + 13.0, r.center().y);
        if s == State::Off { ui.painter().circle_stroke(c, 4.5, stroke(1.8, dot)); } else if blink || on { ui.painter().circle_filled(c, 5.0, dot); }
        ui.painter().galley(pos2(r.left() + 24.0, r.center().y - t.size().y / 2.0), t, INK);
        if resp.on_hover_text(hint).clicked() {
            match s { State::Off => self.node.recorder.arm(self.rec_dir(), !self.set.rec_wait, self.set.rec_stop), State::Armed(_) => self.node.recorder.stop(), State::On(..) => self.stopping = true }
        }
    }
    fn ask_to_stop(&mut self, ctx: &Context) {
        if !self.stopping { return; }
        let crate::record::State::On(t, _) = self.node.recorder.state() else { self.stopping = false; return };
        let out = Modal::new(Id::new("stop recording")).frame(Frame::new().fill(RAISED).corner_radius(6.0).inner_margin(Margin::same(20))).show(ctx, |ui| {
            ui.set_width(340.0);
            ui.label(RichText::new(format!("Stop recording after {}?", rec_time(t))).font(bold(20.0)));
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                let go = ui.add_sized([150.0, 32.0], Button::new(RichText::new("Keep recording").color(Color32::BLACK)).fill(INK));
                if go.clicked() { self.stopping = false; }
                let end = ui.add_sized([150.0, 32.0], Button::new("Stop and save"));
                // The keyboard belongs to the question, not to the button that raised it.
                if !go.has_focus() && !end.has_focus() { go.request_focus(); }
                if end.clicked() { self.stopping = false; self.node.recorder.stop(); }
            });
        });
        if out.should_close() { self.stopping = false; }
    }
    /// Closing the window by mistake must never end the music.
    fn ask_to_close(&mut self, ctx: &Context, v: &View) {
        let on: Vec<String> = (0..DECKS).filter(|d| v.decks[*d].playing && v.tracks[*d].is_some()).map(|d| (d + 1).to_string()).collect();
        if ctx.input(|i| i.viewport().close_requested()) && !on.is_empty() && !self.sure {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.closing = true;
        }
        if !self.closing { return; }
        // Everything has stopped meanwhile: nothing left to protect, but close only when asked again.
        if on.is_empty() { self.closing = false; return; }
        let mut close = false;
        let out = Modal::new(Id::new("closing")).frame(Frame::new().fill(RAISED).corner_radius(6.0).inner_margin(Margin::same(20))).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.label(RichText::new(match &on[..] { [d] => format!("Deck {d} is still playing"), [a @ .., z] => format!("Decks {} and {z} are still playing", a.join(", ")), [] => String::new() }).font(bold(20.0)));
            ui.add_space(4.0);
            let rec = matches!(self.node.recorder.state(), crate::record::State::On(..));
            if rec { ui.label("Your recording will be saved."); }
            ui.label(if v.connected { "Closing SpectreDeck stops your sound and ends the session with your partner." } else { "Closing SpectreDeck stops the music." });
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                let stay = ui.add_sized([150.0, 32.0], Button::new(RichText::new("Keep playing").color(Color32::BLACK)).fill(INK));
                if ui.memory(|m| m.focused().is_none()) { stay.request_focus(); }
                if stay.clicked() { self.closing = false; }
                if ui.add_sized([150.0, 32.0], Button::new("Close anyway")).clicked() { close = true; }
            });
        });
        if out.should_close() { self.closing = false; }
        if close { self.sure = true; ctx.send_viewport_cmd(ViewportCommand::Close); }
    }
    /// Plays a track from the browser in the headphones.
    fn preview(&mut self, r: &Row, from: f64) {
        match self.files.gone(&r.path) {
            Some(Gone::Streaming) => return self.say("This track comes from a streaming service and can't be played here.".into()),
            Some(Gone::Missing) => return self.say("The file of this track is missing.".into()),
            None => {}
        }
        let a = self.node.audio.lock().clone();
        if !a.headphones { return self.say("Preview plays in your headphones, but the sound device in use has no headphone output. Choose your controller under Preferences, Audio.".into()); }
        if self.node.view.lock().local.phones < 0.02 { self.say("The headphone level is at zero. Turn it up to hear the preview.".into()); }
        self.node.preview.play(crate::preview::Now { id: r.id.clone(), title: r.title.clone() }, PathBuf::from(&r.path), from);
    }
    /// The controller's preview buttons: play the selected track or stop, and jump ahead.
    fn preview_key(&mut self, skip: bool) {
        let now = self.node.preview.now();
        let Some(r) = self.shown.get(self.sel).map(|i| self.rows[*i].clone()) else { return if !skip { self.node.preview.stop() } };
        match now {
            Some(n) if skip => {
                let r = self.rows.iter().find(|r| r.id == n.id).cloned();
                let to = self.node.preview.pos() + 30.0;
                match r { Some(r) if r.length <= 0 || to < r.length as f64 - 1.0 => self.preview(&r, to), _ => self.node.preview.stop() }
            }
            Some(n) if n.id == r.id => self.node.preview.stop(),
            _ => self.preview(&r, 0.0),
        }
    }
    /// Tempos we measured, for tracks whose library has none.
    fn own_tempos(&mut self) { for r in self.rows.iter_mut().filter(|r| r.bpm <= 0.0 && crate::analysis::wanted(r.length as f64)) { if let Some(b) = crate::analysis::bpm(&r.path) { r.bpm = b; } } }
    fn thumb(&mut self, r: &Row) { let l = &self.lib; self.thumbs.get(&r.id, || match l { Some(l) => l.thumb(r), None => (crate::thumbs::WaveSrc::None, None) }); }
    /// Everything that helps to find a sound problem from afar. No names, codes or titles.
    fn report(&self, v: &View) -> String {
        use std::sync::atomic::Ordering::Relaxed;
        let (a, m, now) = (self.node.audio.lock().clone(), &self.node.meters, self.node.clock.session());
        let mut t = format!("SpectreDeck {}\nSound: {}{}\n", env!("CARGO_PKG_VERSION"), a.text, a.error.as_ref().map_or(String::new(), |e| format!(" ({e})")));
        t += &format!("Rate {} Hz, block {:.2} ms, delay {:.1} ms, buffer setting {} ms, interruptions {}, load {:.0}%\n", m.rate.load(Relaxed), a.block_s * 1000.0, a.latency_ms, self.set.audio.ms, m.dropouts.load(Relaxed), m.load.load(Relaxed) as f32 / 10.0);
        t += &format!("Headphone output: {}, pairs {:?}, outputs {:?}\n", a.headphones, a.pair, a.outs);
        let l = &v.local;
        t += &format!("CUE {:?}, MASTER CUE {}, headphone mix {:.2}, headphone level {:.2}, master level {:.2}\n", l.pfl, l.master_cue, l.cue_mix, l.phones, l.master);
        t += &format!("Controllers: {:?}, decks in front {:?}\n", self.node.midi.lock().names, self.shown_decks.map(|d| d + 1));
        let beat = |d: usize| v.tracks[d].as_ref().filter(|t| !t.meta.grid.is_empty()).map(|t| t.meta.grid.beat_at(v.decks[d].pos_at(now)));
        for d in 0..DECKS {
            let s = &v.decks[d];
            let Some(k) = &v.tracks[d] else { continue };
            t += &format!("Deck {}: playing {}, sync {}, quantize {}, tempo {:.4}, rate {:.4}, {} Hz, grid {}, file offset {:.0} ms", d + 1, s.playing, s.synced, s.quantize, s.tempo, s.rate, k.rate, !k.meta.grid.is_empty(), k.wave_off * 1000.0);
            for o in (0..DECKS).filter(|o| *o != d && s.playing && v.decks[*o].playing) {
                if let (Some(x), Some(y), Some(b)) = (beat(d), beat(o), v.bpm[d]) { t += &format!(", {:+.1} ms against deck {}", ((x - y + 0.5).rem_euclid(1.0) - 0.5) * 60_000.0 / b, o + 1); }
            }
            t.push('\n');
        }
        t + "\nLog, newest last:\n" + &crate::log::tail()
    }
    /// Interruptions of the sound: says what helps, once in a while.
    fn check_sound(&mut self) {
        let n = self.node.meters.dropouts.load(std::sync::atomic::Ordering::Relaxed);
        if self.gaps.1.elapsed() < Duration::from_secs(10) { return; }
        let new = n.wrapping_sub(self.gaps.0);
        let gap = self.node.meters.gap.swap(0, std::sync::atomic::Ordering::Relaxed);
        if new > 0 { crate::log::note(format!("Sound interrupted {new} times in ten seconds, at most {gap} ms, load {:.0}%", self.node.meters.load.load(std::sync::atomic::Ordering::Relaxed) as f32 / 10.0)); }
        self.gaps = (n, Instant::now());
        // The first ones come with starting up.
        if new < 4 || self.began.elapsed() < Duration::from_secs(25) || self.warned.map_or(false, |t| t.elapsed() < Duration::from_secs(180)) { return; }
        self.warned = Some(Instant::now());
        self.say(format!("The sound was interrupted {new} times in ten seconds. Raise the buffer under Preferences, Audio{}.", if self.set.audio.device.starts_with("asio:") { ", or try the device without ASIO" } else { "" }));
    }
    /// CUE was pressed, but the chosen sound device has no headphone output: says
    /// so, and which device to take.
    fn check_phones(&mut self, v: &View) {
        let pressed = (0..DECKS).any(|d| v.local.pfl[d] && !self.had_cue[d]) || v.local.master_cue && !self.had_cue[DECKS];
        for d in 0..DECKS { self.had_cue[d] = v.local.pfl[d]; }
        self.had_cue[DECKS] = v.local.master_cue;
        let a = self.node.audio.lock().clone();
        if !pressed || a.error.is_some() || a.block_s <= 0.0 { return; }
        if a.headphones {
            // The way is there, but a knob keeps it silent.
            if v.local.phones < 0.02 { self.say("The headphone level is at zero. Turn it up to hear CUE.".into()); }
            else if v.local.cue_mix > 0.97 && !v.local.master_cue { self.say("The headphone mix is all the way to MASTER, so CUE is silent. Turn it towards CUE.".into()); }
            return;
        }
        self.devices = audio::devices();
        let names = self.node.midi.lock().names.clone();
        let text = no_phones(&names, &self.devices, &self.set.audio);
        self.say(text);
    }
    /// Tells the other DJ what you browse and which decks you listen to, a few
    /// times per second at most.
    fn tell(&mut self, v: &View) {
        if !v.connected { self.told = None; return; }
        let mut l = Look { color: self.set.color, ..Default::default() };
        if self.set.share {
            if let Some(r) = self.shown.get(self.sel).map(|i| &self.rows[*i]) { (l.title, l.artist) = (r.title.chars().take(200).collect(), r.artist.chars().take(200).collect()); }
            l.pfl = v.local.pfl;
        }
        if self.told.as_ref().map_or(false, |(o, t)| *o == l || t.elapsed() < Duration::from_millis(200)) { return; }
        let _ = self.node.input.send(Input::Look(l.clone()));
        self.told = Some((l, Instant::now()));
    }
    /// Whose colour a control shows. On your own there is nobody to tell apart.
    fn who(&self, v: &View, peer: u8) -> Color32 { if !v.connected { INK } else if peer == v.me || peer == 0 { me() } else { them() } }

    // --- browser cursor, moved by the controller, the keyboard or the mouse
    fn branches(&self) -> Vec<Branch> {
        fn add(v: &mut Vec<Branch>, l: &[Playlist], depth: usize, open: &HashSet<String>) {
            for p in l {
                let o = open.contains(&p.id);
                v.push(Branch { depth, id: Some(p.id.clone()), name: p.name.clone(), folder: p.folder, smart: p.smart, open: o });
                if p.folder && o { add(v, &p.children, depth + 1, open); }
            }
        }
        let mut v = vec![Branch { depth: 0, id: None, name: "Collection".into(), folder: false, smart: false, open: false }];
        add(&mut v, &self.tree, 0, &self.open_folders);
        v
    }
    fn browse(&mut self, n: i32) {
        let (i, len) = if self.in_tree { (self.tree_sel, self.branches().len()) } else { (self.sel, self.shown.len()) };
        let i = (i as i64 + n as i64).clamp(0, len.saturating_sub(1) as i64) as usize;
        if self.in_tree { self.tree_sel = i; self.tree_scroll = true; } else { self.sel = i; self.scroll_to = true; }
    }
    fn enter(&mut self) {
        if !self.in_tree { return; }
        let v = self.branches();
        let Some(b) = v.get(self.tree_sel) else { return };
        match (&b.id, b.folder, b.smart) {
            (Some(id), true, _) => if !self.open_folders.remove(id) { self.open_folders.insert(id.clone()); },
            (_, _, true) => self.say("Smart playlists aren't supported yet.".into()),
            (id, _, _) => { self.show_list(id.clone()); self.in_tree = false; }
        }
    }
    fn back(&mut self) {
        self.in_tree = !self.in_tree;
        if self.in_tree { self.tree_scroll = true; } else { self.scroll_to = true; }
    }
}

fn style(ctx: &Context) {
    let mut f = FontDefinitions::default();
    f.font_data.insert("m".into(), FontData::from_static(include_bytes!("../assets/BarlowSemiCondensed-Medium.ttf")).into());
    f.font_data.insert("b".into(), FontData::from_static(include_bytes!("../assets/BarlowSemiCondensed-SemiBold.ttf")).into());
    let rest = f.families[&FontFamily::Proportional].clone();
    f.families.get_mut(&FontFamily::Proportional).unwrap().insert(0, "m".into());
    f.families.insert(FontFamily::Name("bold".into()), std::iter::once("b".into()).chain(rest).collect());
    ctx.set_fonts(f);
    ctx.set_theme(Theme::Dark);
    ctx.all_styles_mut(|s| {
        for (k, z) in [(TextStyle::Body, 14.5), (TextStyle::Button, 14.5), (TextStyle::Small, 13.0), (TextStyle::Heading, 19.0)] { s.text_styles.insert(k, text(z)); }
        let v = &mut s.visuals;
        v.panel_fill = BG; v.window_fill = PANEL; v.extreme_bg_color = WELL; v.override_text_color = Some(INK);
        v.window_stroke = stroke(1.0, HOVER);
        v.window_corner_radius = CornerRadius::same(3);
        v.selection.bg_fill = SELECT;
        v.selection.stroke = stroke(1.0, INK);
        for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] { w.corner_radius = CornerRadius::same(2); }
        v.widgets.inactive.weak_bg_fill = RAISED; v.widgets.inactive.bg_fill = RAISED;
        v.widgets.hovered.weak_bg_fill = HOVER; v.widgets.hovered.bg_stroke = Stroke::NONE;
        v.widgets.open.weak_bg_fill = RAISED;
        v.widgets.active.weak_bg_fill = Color32::from_rgb(0x50, 0x50, 0x50);
        s.spacing.item_spacing = vec2(6.0, 4.0);
        s.spacing.button_padding = vec2(9.0, 3.0);
        s.interaction.selectable_labels = false;
    });
}

fn label(ui: &Ui, pos: Pos2, a: Align2, s: impl ToString, f: FontId, c: Color32) -> Rect { ui.painter().text(pos, a, s, f, c) }
fn short(ui: &Ui, s: &str, f: FontId, c: Color32, w: f32) -> std::sync::Arc<Galley> {
    let mut j = epaint::text::LayoutJob::simple_singleline(s.into(), f, c);
    j.wrap = epaint::text::TextWrapping::truncate_at_width(w.max(1.0));
    ui.painter().layout_job(j)
}
/// Text cut to a width, its middle at `y`.
fn cell(ui: &Ui, x: f32, y: f32, w: f32, s: &str, f: FontId, c: Color32) { let g = short(ui, s, f, c, w); ui.painter().galley(pos2(x, y - g.size().y / 2.0), g, c); }
fn clock_text(s: f64) -> String { if s < -0.05 { return format!("-{}", clock_text(-s)); } let s = s.max(0.0); format!("{:02}:{:04.1}", (s / 60.0) as u32, s % 60.0) }
/// Where to scroll so that row `i` shows, with two rows to spare. Moves only as
/// far as needed and never past the end.
fn reveal(i: usize, rows: usize, rh: f32, (off, h): (f32, f32)) -> f32 {
    let (top, bottom) = ((i as f32 - 2.0) * rh, (i as f32 + 3.0) * rh);
    let to = if top < off { top } else if bottom > off + h { bottom - h } else { off };
    to.clamp(0.0, (rows as f32 * rh - h).max(0.0))
}
fn ink_on(c: Color32) -> Color32 { if 0.3 * c.r() as f32 + 0.59 * c.g() as f32 + 0.11 * c.b() as f32 > 110.0 { Color32::BLACK } else { INK } }

/// A key that reacts on press, not on release: timing matters here.
fn key(ui: &mut Ui, r: Rect, name: &str, size: f32, on: Option<Color32>, enabled: bool) -> Response {
    let resp = ui.interact(r, ui.id().with((name, r.min.x as i32, r.min.y as i32)), if enabled { Sense::click_and_drag() } else { Sense::hover() });
    let fill = match on { Some(c) => c, None if resp.is_pointer_button_down_on() => Color32::from_rgb(0x55, 0x55, 0x55), None if resp.hovered() && enabled => HOVER, None => RAISED };
    ui.painter().rect_filled(r, 2.0, if enabled { fill } else { fill.gamma_multiply(0.5) });
    if resp.has_focus() { ui.painter().rect_stroke(r, 2.0, stroke(2.0, INK), StrokeKind::Outside); }
    let c = if on.is_some() { ink_on(fill) } else if enabled { INK } else { Color32::from_gray(0x5A) };
    label(ui, r.center(), Align2::CENTER_CENTER, name, bold(size), c);
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, name));
    resp
}
fn pressed(ui: &Ui, r: &Response) -> bool { (r.is_pointer_button_down_on() || r.clicked()) && ui.input(|i| i.pointer.primary_pressed()) || r.has_focus() && ui.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Space)) }

/// The round Cue and Play buttons, ringed in light like the real ones.
fn round(ui: &mut Ui, c: Pos2, rad: f32, name: &str, col: Color32, lit: bool, enabled: bool) -> Response {
    let r = Rect::from_center_size(c, Vec2::splat(rad * 2.0));
    let resp = ui.interact(r, ui.id().with(name), if enabled { Sense::click_and_drag() } else { Sense::hover() });
    let p = ui.painter();
    p.circle_filled(c, rad, if resp.is_pointer_button_down_on() { HOVER } else { Color32::from_rgb(0x26, 0x26, 0x26) });
    let c2 = if lit { col } else { col.gamma_multiply(if enabled { 0.38 } else { 0.18 }) };
    if lit { p.circle_stroke(c, rad - 0.5, stroke(5.0, col.gamma_multiply(0.22))); }
    p.circle_stroke(c, rad - 2.0, stroke(2.5, c2));
    if resp.has_focus() { p.circle_stroke(c, rad + 2.0, stroke(1.5, INK)); }
    if name == "Play" {
        // Play and pause signs, as printed on every deck.
        let k = rad * 0.27;
        let x = c.x - k * 1.5;
        p.add(Shape::convex_polygon(vec![pos2(x - k * 0.6, c.y - k), pos2(x + k * 0.95, c.y), pos2(x - k * 0.6, c.y + k)], c2, Stroke::NONE));
        for i in 0..2 { p.rect_filled(Rect::from_min_size(pos2(c.x + k * 0.55 + i as f32 * k * 1.0, c.y - k), vec2(k * 0.55, k * 2.0)), 0.0, c2); }
    } else { label(ui, c, Align2::CENTER_CENTER, "CUE", bold(rad * 0.52), c2); }
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, name));
    resp
}

fn knob(ui: &mut Ui, c: Pos2, rad: f32, v: f32, center: bool, col: Color32, name: &str, ghost: Option<f32>) -> Option<f32> {
    let r = Rect::from_center_size(c, Vec2::splat(rad * 2.0 + 6.0));
    let resp = ui.interact(r, ui.id().with(("knob", name, c.x as i32, c.y as i32)), Sense::click_and_drag());
    let ang = |v: f32| (0.75 + v * 1.5) * std::f32::consts::PI;
    let arc = |a: f32, b: f32| -> Vec<Pos2> { (0..=24).map(|i| { let t = ang(a + (b - a) * i as f32 / 24.0); c + vec2(t.cos(), t.sin()) * rad }).collect() };
    let p = ui.painter();
    p.add(Shape::line(arc(0.0, 1.0), stroke(2.0, HOVER)));
    p.circle_filled(c, rad - 3.5, Color32::from_rgb(0x36, 0x36, 0x36));
    let from = if center { 0.5 } else { 0.0 };
    if (v - from).abs() > 0.004 { p.add(Shape::line(arc(from, v), stroke(2.0, if col == INK { SYNC } else { col }))); }
    let d = vec2(ang(v).cos(), ang(v).sin());
    p.line_segment([c + d * (rad * 0.2), c + d * (rad - 3.5)], stroke(2.5, col));
    // Your own knob's position, while it waits to catch this value.
    if let Some(g) = ghost { let d = vec2(ang(g).cos(), ang(g).sin()); p.line_segment([c + d * (rad - 3.0), c + d * (rad + 8.0)], stroke(5.0, CUE)); }
    label(ui, c + vec2(0.0, rad + 1.0), Align2::CENTER_TOP, name, text(12.0), MUTED);
    let resp = resp.on_hover_text(if ghost.is_some() { "The orange mark is your own knob. Turn it to the hand to take over." } else { "Drag up or down. Double-click to reset." });
    if resp.double_clicked() { return Some(if center { 0.5 } else { 0.7 }); }
    let dy = resp.drag_delta().y;
    (resp.dragged() && dy != 0.0).then(|| (v - dy * if ui.input(|i| i.modifiers.shift) { 0.0012 } else { 0.006 }).clamp(0.0, 1.0))
}

fn fader(ui: &mut Ui, r: Rect, v: f32, vertical: bool, col: Color32, id: &str, reset: f32, ghost: Option<f32>) -> Option<f32> {
    let resp = ui.interact(r, ui.id().with(("fader", id)), Sense::click_and_drag());
    let p = ui.painter();
    let (a, b) = if vertical { (r.center_bottom() - vec2(0.0, 7.0), r.center_top() + vec2(0.0, 7.0)) } else { (r.left_center() + vec2(9.0, 0.0), r.right_center() - vec2(9.0, 0.0)) };
    for i in 0..=10 {
        let q = a + (b - a) * (i as f32 / 10.0);
        let w = if i % 5 == 0 { 9.0 } else { 6.0 };
        let o = if vertical { vec2(w, 0.0) } else { vec2(0.0, w) };
        p.line_segment([q - o, q + o], stroke(1.0, LINE));
    }
    p.line_segment([a, b], stroke(3.0, WELL));
    let size = if vertical { vec2(r.width().min(28.0), 14.0) } else { vec2(15.0, r.height().min(26.0)) };
    // Your own fader's position, while it waits to catch this value: an empty outline.
    if let Some(g) = ghost { p.rect_stroke(Rect::from_center_size(a + (b - a) * g, size), 1.0, stroke(3.0, CUE), StrokeKind::Inside); }
    let cap = Rect::from_center_size(a + (b - a) * v, size);
    p.rect_filled(cap, 1.0, Color32::from_rgb(0x5A, 0x5A, 0x5A));
    p.rect_stroke(cap, 1.0, stroke(1.0, Color32::BLACK), StrokeKind::Outside);
    if vertical { p.line_segment([cap.left_center(), cap.right_center()], stroke(2.0, col)); } else { p.line_segment([cap.center_top(), cap.center_bottom()], stroke(2.0, col)); }
    if resp.double_clicked() { return Some(reset); }
    let pt = resp.interact_pointer_pos().filter(|_| resp.dragged() || resp.is_pointer_button_down_on())?;
    let n = (if vertical { (a.y - pt.y) / (a.y - b.y) } else { (pt.x - a.x) / (b.x - a.x) }).clamp(0.0, 1.0);
    (n != v).then_some(n)
}

/// How long a sign of the other DJ stays at full strength, and then fades.
const SHOW: (f64, f64) = (1.5, 0.7);
fn strength(ago: f64) -> f32 { (1.0 - (ago - SHOW.0) / SHOW.1).clamp(0.0, 1.0) as f32 }
/// A coloured sign with large letters, `y` its middle.
fn tag(p: &Painter, x: f32, y: f32, s: &str, size: f32, col: Color32, a: f32, most: f32) -> Rect {
    let ink = ink_on(col);
    let mut j = epaint::text::LayoutJob::simple_singleline(s.into(), bold(size), ink.gamma_multiply(a));
    j.wrap = epaint::text::TextWrapping::truncate_at_width(most.max(20.0));
    let g = p.layout_job(j);
    let r = Rect::from_min_size(pos2(x, y - g.size().y / 2.0 - size * 0.14), g.size() + vec2(size * 0.8, size * 0.28));
    p.rect_filled(r.expand(2.0), 5.0, Color32::from_black_alpha((190.0 * a) as u8));
    p.rect_filled(r, 4.0, col.gamma_multiply(a));
    p.galley(r.min + vec2(size * 0.4, size * 0.14), g, ink);
    r
}
/// The other DJ pressed this: it lights up and a frame runs outwards from it.
fn ping(ui: &Ui, r: Rect, ago: f64) {
    if !(0.0..1.4).contains(&ago) { return; }
    let p = ui.ctx().layer_painter(LayerId::new(Order::Middle, Id::new("partner")));
    let k = (ago / 0.55).min(1.0) as f32;
    let a = (1.0 - (ago - 0.5) / 0.9).clamp(0.0, 1.0) as f32;
    p.rect_filled(r, 3.0, them().gamma_multiply(0.75 * a));
    p.rect_stroke(r, 3.0, stroke(4.0, them().gamma_multiply(a)), StrokeKind::Outside);
    if k < 1.0 { p.rect_stroke(r.expand(4.0 + 22.0 * k), 6.0 + 14.0 * k, stroke(5.0 * (1.0 - k) + 1.0, them().gamma_multiply(1.0 - k)), StrokeKind::Outside); }
}
/// The other DJ moves this control: a thick frame, and its value in large letters.
fn moving(ui: &Ui, r: Rect, ago: f64, value: &str) {
    let a = strength(ago);
    if a <= 0.0 { return; }
    let p = ui.ctx().layer_painter(LayerId::new(Order::Middle, Id::new("partner")));
    p.rect_filled(r, 5.0, them().gamma_multiply(0.28 * a));
    p.rect_stroke(r, 5.0, stroke(4.0, them().gamma_multiply(a)), StrokeKind::Outside);
    if value.is_empty() { return; }
    let w = p.layout_no_wrap(value.into(), bold(19.0), INK).size().x + 15.0;
    tag(&p, (r.center().x - w / 2.0).max(2.0), r.top() - 17.0, value, 19.0, them(), a, 120.0);
}
/// Arrows that run along the platter: clockwise for faster, back for slower.
fn arrows(p: &Painter, c: Pos2, r: f32, way: f32, run: f32, col: Color32, a: f32) {
    use std::f32::consts::{PI, TAU};
    let way = if way < 0.0 { -1.0 } else { 1.0 };
    let at = |x: f32, r: f32| c + vec2(x.cos(), x.sin()) * r;
    for n in 0..2 {
        // About half a turn per second, so the direction is plain to see.
        let head = -PI / 2.0 + way * (run * 3.4) + n as f32 * PI;
        let arc: Vec<Pos2> = (0..=20).map(|i| at(head - way * (i as f32 / 20.0) * TAU * 0.27, r)).collect();
        let tip = [at(head + way * 0.36, r), at(head, r + 15.0), at(head, r - 15.0)];
        for (w, grow, col) in [(17.0, 1.35, Color32::BLACK), (10.0, 1.0, col)] {
            p.add(Shape::line(arc.clone(), stroke(w, col.gamma_multiply(a))));
            let m = pos2((tip[0].x + tip[1].x + tip[2].x) / 3.0, (tip[0].y + tip[1].y + tip[2].y) / 3.0);
            p.add(Shape::convex_polygon(tip.iter().map(|q| m + (*q - m) * grow).collect(), col.gamma_multiply(a), Stroke::NONE));
        }
    }
}
/// What the other DJ's hand does on a platter of radius `q`.
fn hand(p: &Painter, c: Pos2, q: f32, l: &partner::Did, now: f64, col: Color32) {
    let ago = now - l.t;
    let a = (1.0 - (ago - 0.45) / 0.5).clamp(0.0, 1.0) as f32;
    let run = (now - l.since) as f32;
    if a <= 0.0 { return; }
    match l.what {
        partner::What::Nudge(x) => arrows(p, c, q - 10.0, x, run, col, a),
        partner::What::Platter(x) => {
            p.circle_filled(c, q, col.gamma_multiply(0.3 * a));
            p.circle_stroke(c, q - 4.0, stroke(9.0, col.gamma_multiply(a)));
            if x.abs() > 0.03 { arrows(p, c, q - 24.0, x, run, col, a); }
        }
        _ => {}
    }
}
/// The small warning in the middle: your control has to be caught first. Shows
/// where it stands, where it has to go, and which way.
fn catch_sign(ctx: &Context, m: &Miss, ago: f64, mid: Pos2) {
    let a = (1.0 - (ago - if m.caught { 0.5 } else { 1.4 }) / 0.4).clamp(0.0, 1.0) as f32;
    if a <= 0.0 { return; }
    let p = ctx.layer_painter(LayerId::new(Order::Foreground, Id::new("catch")));
    const PART: [&str; 6] = ["TRIM", "HIGH", "MID", "LOW", "COLOR", "FADER"];
    // Name, whether it slides up and down, and whether more means down.
    let (name, slides, down) = match m.what {
        Action::Mix(XFADER) => ("CROSSFADER".to_string(), false, false),
        Action::Mix(FX_LEVEL) => ("BEAT FX LEVEL".into(), false, false),
        Action::Mix(i) if i < XFADER => (format!("DECK {}  {}", i / 6 + 1, PART[i % 6]), i % 6 == Param::Fader as usize, false),
        Action::Tempo(d) => (format!("DECK {}  TEMPO", d + 1), true, true),
        _ => return,
    };
    let c = if m.caught { PLAY } else { CUE };
    let more = m.goal > m.own;
    let r = Rect::from_center_size(mid, vec2(246.0, 98.0));
    p.rect_filled(r.expand(3.0), 8.0, c.gamma_multiply(a));
    p.rect_filled(r, 6.0, Color32::from_rgb(0x14, 0x14, 0x14).gamma_multiply(a));
    let way = if m.caught { "You have it" } else { match (slides, more != down) { (true, true) => "Move it up to catch", (true, false) => "Move it down to catch", (false, true) => "Turn right to catch", (false, false) => "Turn left to catch" } };
    let way = if m.what == Action::Mix(XFADER) && !m.caught { if more { "Move it right to catch" } else { "Move it left to catch" } } else { way };
    p.text(r.center_top() + vec2(0.0, 17.0), Align2::CENTER_CENTER, name, bold(16.0), INK.gamma_multiply(a));
    p.text(r.center_top() + vec2(0.0, 41.0), Align2::CENTER_CENTER, way, bold(21.0), c.gamma_multiply(a));
    // The way as a line: your control as a thick orange mark, the goal as a white gap to hit.
    let (x0, x1, y) = (r.left() + 24.0, r.right() - 24.0, r.bottom() - 24.0);
    let at = |v: f64| x0 + (x1 - x0) * if down { 1.0 - v } else { v }.clamp(0.0, 1.0) as f32;
    p.line_segment([pos2(x0, y), pos2(x1, y)], stroke(4.0, HOVER.gamma_multiply(a)));
    let (own, goal) = (at(m.own), at(m.goal));
    p.line_segment([pos2(own, y), pos2(goal, y)], stroke(6.0, c.gamma_multiply(0.6 * a)));
    p.rect_stroke(Rect::from_center_size(pos2(goal, y), vec2(13.0, 26.0)), 3.0, stroke(3.0, INK.gamma_multiply(a)), StrokeKind::Middle);
    p.rect_filled(Rect::from_center_size(pos2(own, y), vec2(9.0, 22.0)), 2.0, c.gamma_multiply(a));
}
fn short_text(s: &str, n: usize) -> String { if s.chars().count() <= n { s.into() } else { s.chars().take(n - 1).chain(['…']).collect() } }
fn show_folder(d: &std::path::Path) {
    let _ = std::process::Command::new(if cfg!(windows) { "explorer" } else { "xdg-open" }).arg(d).spawn();
}
/// Opens the file manager with this file selected.
fn show_file(p: &std::path::Path) {
    #[cfg(windows)]
    { use std::os::windows::process::CommandExt; let _ = std::process::Command::new("explorer").raw_arg(format!("/select,\"{}\"", p.display())).spawn(); }
    #[cfg(not(windows))]
    if let Some(d) = p.parent() { let _ = std::process::Command::new("xdg-open").arg(d).spawn(); }
}
fn rec_time(s: f64) -> String { let s = s as u64; if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) } }
/// A mixer value as DJs read it.
fn value(i: usize, v: f32) -> String { if i < XFADER && i % 6 == Param::Fader as usize || i == FX_LEVEL { format!("{:.0}%", v * 100.0) } else { match ((v - 0.5) * 200.0).round() as i32 { 0 => "0".into(), n => format!("{n:+}").replace('-', "−") } } }
fn bar(m: &mut Mesh, x: f32, w: f32, y0: f32, y1: f32, c: Color32) { m.add_colored_rect(Rect::from_min_max(pos2(x, y0), pos2(x + w, y1)), c); }
/// A short waveform, one bar per pixel, mirrored around the middle.
fn small_wave(p: &Painter, r: Rect, w: &[[u8; 4]], played: f32) {
    if w.is_empty() { p.line_segment([r.left_center(), r.right_center()], stroke(1.0, LINE)); return; }
    let mut m = Mesh::default();
    let (mid, half) = (r.center().y, r.height() / 2.0);
    for i in 0..r.width() as usize {
        let c = &w[(i * w.len() / r.width() as usize).min(w.len() - 1)];
        let h = (c[3] as f32 / 255.0 * half).max(0.5);
        bar(&mut m, r.left() + i as f32, 1.0, mid - h, mid + h, rgb(c, if (i as f32) < played { 0.36 } else { 1.0 }));
    }
    p.add(Shape::mesh(m));
}
/// The half waveform: it stands on the bottom line and uses the full height.
fn half_wave(p: &Painter, r: Rect, w: &[[u8; 4]], played: f32) {
    let top = w.iter().map(|c| c[3]).max().unwrap_or(0).max(64) as f32;
    if w.is_empty() { return; }
    let mut m = Mesh::default();
    for i in 0..r.width() as usize {
        let c = &w[(i * w.len() / r.width() as usize).min(w.len() - 1)];
        bar(&mut m, r.left() + i as f32, 1.0, r.bottom() - (c[3] as f32 / top * r.height()).max(1.0), r.bottom(), rgb(c, if (i as f32) < played { 0.36 } else { 1.0 }));
    }
    p.add(Shape::mesh(m));
}
fn triangle(p: &Painter, tip: Pos2, s: f32, up: bool, c: Color32) {
    let k = if up { s } else { -s };
    p.add(Shape::convex_polygon(vec![tip, tip + vec2(s * 0.8, k), tip + vec2(-s * 0.8, k)], c, Stroke::NONE));
}

/// Waveform colour, with the darkest tones (deep blue, deep red) lifted so they
/// stand out from the black.
fn lift(c: &[u8; 5], dim: f32) -> Color32 {
    let v = [c[0] as f32, c[1] as f32, c[2] as f32];
    let light = 0.3 * v[0] + 0.59 * v[1] + 0.11 * v[2];
    let up = ((105.0 - light) / 255.0).clamp(0.0, 0.4);
    let f = |x: f32| ((x + (255.0 - x) * up) * dim) as u8;
    Color32::from_rgb(f(v[0]), f(v[1]), f(v[2]))
}

/// The scrolling waveform. All decks share one time scale in *heard* time, so
/// when two beats line up on screen they line up in the room.
fn big_wave(ui: &mut Ui, r: Rect, v: &View, d: usize, now: f64, span: f64) {
    let p = ui.painter_at(r);
    p.rect_filled(r, 0.0, WELL);
    let s = &v.decks[d];
    let cx = r.center().x as f64;
    if let Some(t) = &v.tracks[d] {
        let pos = s.pos_at(now);
        let per_px = span / r.width() as f64 * s.tempo;
        let x_of = |sec: f64| (cx + (sec - pos) / per_px) as f32;
        let (mid, half) = (r.center().y, r.height() / 2.0 - 7.0);
        if let Some((a, b)) = s.looping { p.rect_filled(Rect::from_x_y_ranges(x_of(a)..=x_of(b), r.y_range()), 0.0, Color32::from_rgb(0x4A, 0x33, 0x0C)); }
        // Started with IN: it grows with the playhead until OUT.
        if let Some(a) = v.loop_from[d] { if pos > a { p.rect_filled(Rect::from_x_y_ranges(x_of(a)..=x_of(pos), r.y_range()), 0.0, Color32::from_rgb(0x4A, 0x33, 0x0C)); } }
        // The level whose columns are about a point wide. Each column stays at its
        // own place in the track, so the picture glides instead of flickering.
        let level = ((per_px * FINE_HZ).log2().round().max(0.0) as usize).min(t.fine.len().saturating_sub(1));
        if let Some(w) = t.fine.get(level).filter(|w| w.len() > 1) {
            let hz = FINE_HZ / (1u32 << level) as f64;
            let from = ((pos + (r.left() as f64 - cx) * per_px) * hz - 1.0).max(0.0) as usize;
            let to = (((pos + (r.right() as f64 - cx) * per_px) * hz + 2.0).max(0.0) as usize).min(w.len());
            // Peaks in a darker tone, the body of the sound bright on top.
            let mut m = Mesh::default();
            for (part, dim) in [(3, 0.5f32), (4, 1.0)] {
                let first = m.vertices.len() as u32;
                for (k, c) in w[from.min(to)..to].iter().enumerate() {
                    let x = x_of(((from + k) as f64 + 0.5) / hz);
                    let h = (c[part] as f32 / 255.0 * half).max(0.4);
                    let col = lift(c, dim);
                    // A soft edge of one point, so slopes show no steps.
                    for (y, col) in [(mid - h - 0.9, Color32::TRANSPARENT), (mid - h, col), (mid + h, col), (mid + h + 0.9, Color32::TRANSPARENT)] { m.colored_vertex(pos2(x, y), col); }
                    if k > 0 { let i = first + 4 * k as u32; for q in 0..3 { m.add_triangle(i - 4 + q, i - 3 + q, i + q); m.add_triangle(i - 3 + q, i + q, i + 1 + q); } }
                }
            }
            p.add(Shape::mesh(m));
        }
        let g = &t.meta.grid;
        if !g.is_empty() {
            let first = g.beat_at(pos - span / 2.0 * s.tempo).ceil() as i64;
            // Zoomed far out, only the bars.
            let beats_px = (g.bpm_at(pos) / 60.0 * per_px).recip() as f32;
            for i in first..first + 400 {
                let x = x_of(g.time_of(i as f64));
                if x > r.right() { break; }
                let bar = g.is_downbeat(i);
                if !bar && beats_px < 9.0 { continue; }
                let (h, c) = if bar { (7.0, Color32::from_rgb(0xFF, 0x3B, 0x30)) } else { (5.0, Color32::from_gray(0xD0)) };
                p.line_segment([pos2(x, r.top()), pos2(x, r.top() + h)], stroke(if bar { 2.0 } else { 1.0 }, c));
                p.line_segment([pos2(x, r.bottom() - h), pos2(x, r.bottom())], stroke(if bar { 2.0 } else { 1.0 }, c));
                p.line_segment([pos2(x, r.top()), pos2(x, r.bottom())], stroke(1.0, Color32::from_white_alpha(if bar { 46 } else { 24 })));
            }
        }
        if let Some(a) = v.loop_from[d] {
            let x = x_of(a);
            p.line_segment([pos2(x, r.top()), pos2(x, r.bottom())], stroke(2.0, CUE));
            p.text(pos2(x + 5.0, r.bottom() - 12.0), Align2::LEFT_CENTER, "IN", bold(13.0), CUE);
        }
        for m in v.memory[d].iter() {
            let x = x_of(m.start);
            if !(r.left() - 200.0..r.right() + 10.0).contains(&x) { continue; }
            triangle(&p, pos2(x, r.top() + 7.0), 7.0, false, MEMORY);
            if !m.name.is_empty() { p.text(pos2(x + 8.0, r.bottom() - 15.0), Align2::LEFT_CENTER, &m.name, text(12.5), MEMORY); }
        }
        triangle(&p, pos2(x_of(s.cue), r.bottom() - 9.0), 8.0, true, CUE);
        for (i, h) in v.hot[d].iter().enumerate() {
            let Some(h) = h else { continue };
            let x = x_of(h.start);
            if !(r.left() - 20.0..r.right()).contains(&x) && !(r.left() - 200.0..r.left()).contains(&x) { continue; }
            let c = Color32::from_rgb(h.rgb[0], h.rgb[1], h.rgb[2]);
            p.line_segment([pos2(x, r.top()), pos2(x, r.bottom())], stroke(1.0, c));
            let g = p.layout_no_wrap(format!("{} {}", (b'A' + i as u8) as char, t.meta.cue_name(i, h)).trim_end().into(), bold(12.5), ink_on(c));
            p.rect_filled(Rect::from_min_size(pos2(x, r.top()), vec2(g.size().x + 6.0, 15.0)), 0.0, c);
            p.galley(pos2(x + 3.0, r.top() + 7.5 - g.size().y / 2.0), g, ink_on(c));
        }
    } else {
        p.line_segment([pos2(r.left(), r.center().y), pos2(r.right(), r.center().y)], stroke(1.0, LINE));
        let msg = if v.loading[d] { "Loading…" } else if s.track != 0 { "Waiting for the track from the other DJ" } else { "" };
        p.text(r.center() - vec2(0.0, 12.0), Align2::CENTER_CENTER, msg, text(14.0), MUTED);
    }
    p.line_segment([pos2(cx as f32, r.top()), pos2(cx as f32, r.bottom())], stroke(2.0, Color32::from_rgb(0xFF, 0x2D, 0x2D)));
}

impl eframe::App for App {
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) { self.set.save(); crate::analysis::save(); self.node.close(); crate::log::note("Closed"); crate::log::flush(); }
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.fit_zoom(ctx);
        while let Ok(e) = self.node.ui.try_recv() {
            match e {
                UiEvent::Browse(n) => self.browse(n),
                UiEvent::Zoom(n) => self.zoom = (self.zoom * 0.87f32.powi(n)).clamp(1.5, 60.0),
                UiEvent::Enter => self.enter(),
                UiEvent::Back => self.back(),
                UiEvent::View => self.wide = !self.wide,
                UiEvent::Preview(skip) => self.preview_key(skip),
                // The selector's press opens in the tree and loads in the list.
                // Twice in a row: the other side's track, at the same place.
                UiEvent::Load(d) => if self.in_tree { self.enter() }
                    else if self.pressed_load.take().map_or(false, |(o, t)| o == d && t.elapsed() < Duration::from_millis(500)) { self.double(d) }
                    else { self.pressed_load = Some((d, Instant::now())); self.load(d) },
                UiEvent::Layer(d) => { self.shown_decks[d % 2] = d; if d > 1 { self.set.four_decks = true; } }
                UiEvent::Notice(s) => self.say(s),
                UiEvent::Recorded(s, p) => { self.say(s); self.saved = Some(p); }
                UiEvent::Egg(d, e) => self.surprise(ctx, d, e),
            }
        }
        if self.thumbs.poll(ctx) { self.own_tempos(); }
        let mut v = self.node.view.lock().clone();
        if let Some(e) = self.example.map(|t| t.elapsed().as_secs_f64()) {
            if v.connected || e > partner::EXAMPLE { self.example = None; } else { v.seen = partner::example(e, self.node.clock.session()); }
        }
        let st = self.node.status.lock().clone();
        let now = self.node.clock.session();
        self.remember(&v);
        self.test_hooks(&v, &st);
        for d in 0..DECKS {
            let id = v.tracks[d].as_ref().map_or(0, |t| t.id);
            if let Some((before, row)) = &self.loading_row[d] { if id != 0 && id != *before { self.row_of.insert(id, row.clone()); self.loading_row[d] = None; } }
            if self.overview[d].0 != id { self.overview[d] = (id, v.tracks[d].as_ref().map_or(vec![], |t| shrink(&t.wave, 1200)), v.tracks[d].as_ref().and_then(|t| crate::thumbs::texture(ctx, &t.meta.art))); }
        }
        if !self.set.four_decks {
            // Someone uses deck 3 or 4: show them.
            if v.decks[2].track != 0 || v.decks[3].track != 0 { self.set.four_decks = true; } else {
                // The controller's displays follow as well.
                for d in 0..2 { if v.front[d] != d { self.act(Action::Layer(d)); } }
                self.shown_decks = [0, 1];
            }
        }
        for f in ctx.input(|i| i.raw.dropped_files.clone()) {
            let Some(p) = f.path else { continue };
            let d = self.shown_decks[(ctx.pointer_latest_pos().map_or(0.0, |p| p.x) > ctx.content_rect().center().x) as usize];
            if v.decks[d].playing { self.say(format!("Deck {} is playing. Stop it before loading another track.", d + 1)); } else { let _ = self.node.cmd.send(Cmd::Load(d, Job::for_file(&p))); }
        }
        if ctx.memory(|m| m.focused().is_none()) {
            let k = ctx.input(|i| i.key_pressed(Key::ArrowDown) as i32 - i.key_pressed(Key::ArrowUp) as i32);
            if k != 0 { self.browse(k); }
            // As in rekordbox: SHIFT and an arrow load the left or the right deck.
            let side = ctx.input(|i| if !i.modifiers.shift { None } else if i.key_pressed(Key::ArrowLeft) { Some(0) } else if i.key_pressed(Key::ArrowRight) { Some(1) } else { None });
            if let Some(k) = side { if !self.in_tree { self.load(self.shown_decks[k]); } }
            else {
            let (e, b) = ctx.input(|i| (i.key_pressed(Key::Enter) || i.key_pressed(Key::ArrowRight) && self.in_tree, i.key_pressed(Key::ArrowLeft) && !self.in_tree));
            if e { if self.in_tree { self.enter(); } else { let d = self.free_deck(&v); self.load(d); } } else if b { self.back(); }
            }
        }
        for (c, s) in pair(self.set.color, v.seen.look.color).into_iter().zip(&COLORS) { s.store(u32::from_be_bytes([0, c[0], c[1], c[2]]), std::sync::atomic::Ordering::Relaxed); }
        self.tell(&v);
        self.check_phones(&v);
        self.check_sound();
        TopBottomPanel::top("bar").frame(Frame::new().fill(PANEL).inner_margin(Margin::symmetric(10, 5))).show_separator_line(false).show(ctx, |ui| self.bar(ui, &v, &st));
        if let Some((s, t)) = self.notice.clone() {
            let saved = self.saved.clone();
            if t.elapsed() > Duration::from_secs(if saved.is_some() { 30 } else { 10 }) { self.notice = None; }
            TopBottomPanel::top("notice").frame(Frame::new().fill(if saved.is_some() { Color32::from_rgb(0x14, 0x4A, 0x26) } else { Color32::from_rgb(0x5C, 0x36, 0x08) }).inner_margin(Margin::symmetric(10, 3))).show_separator_line(false).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(s);
                    if let Some(p) = &saved { if ui.button("Open folder").clicked() { show_file(p); } }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| if ui.button("Close").clicked() { self.notice = None; });
                });
            });
        }
        CentralPanel::default().frame(Frame::new().fill(BG)).show(ctx, |ui| {
            let full = ui.available_rect_before_wrap();
            let four = self.set.four_decks;
            let rows = if four { DECKS } else { 2 };
            // VIEW shrinks the decks to give the browser room.
            let dh = if self.wide { 124.0 } else { 336.0 };
            let fx = if self.set.fx_bar && !self.wide { 33.0 } else { 0.0 };
            let usual = (full.height() * if four { 0.082 } else { 0.125 }).clamp(50.0, if four { 92.0 } else { 140.0 });
            // Some rows of the browser always stay.
            let most = ((full.height() - dh - fx - 130.0) / rows as f32 - 1.0).max(usual.min(50.0));
            let wh = (usual * self.set.wave_size).clamp(26.0, most).round();
            let mut y = full.top() + 1.0;
            self.drops.clear();
            for d in 0..rows {
                let r = Rect::from_min_size(pos2(full.left() + 26.0, y), vec2(full.width() - 26.0, wh));
                let n = Rect::from_min_size(pos2(full.left(), y), vec2(25.0, wh));
                let seen = self.shown_decks.contains(&d);
                ui.painter().rect_filled(n, 0.0, PANEL);
                label(ui, n.center(), Align2::CENTER_CENTER, d + 1, bold(16.0), if seen { INK } else { MUTED });
                if v.connected && v.decks[d].track != 0 { ui.painter().rect_filled(Rect::from_min_size(n.min, vec2(3.0, wh)), 0.0, self.who(&v, v.decks[d].peer)); }
                big_wave(ui, r, &v, d, now, self.zoom as f64);
                self.drops.push((r, d));
                self.hold_wave(ui, r, &v, d);
                if let Some(l) = v.seen.on(d).filter(|l| now - l.t < SHOW.0 + SHOW.1) {
                    // Slides in from the left, where the sound has already been.
                    let a = strength(now - l.t);
                    let k = 1.0 - (1.0 - ((now - l.since) / 0.16).clamp(0.0, 1.0) as f32).powi(3);
                    let p = ui.painter_at(r);
                    p.rect_stroke(r.shrink(1.0), 0.0, stroke(4.0, them().gamma_multiply(a)), StrokeKind::Inside);
                    let name = if st.phase == Phase::Live && !st.partner.is_empty() { st.partner.chars().take(14).collect() } else { "Partner".to_string() };
                    tag(&p, r.left() + 16.0 - 160.0 * (1.0 - k), r.center().y, &format!("{name}: {}", l.words()), if wh > 80.0 { 27.0 } else { 21.0 }, them(), a, r.width() * 0.46);
                }
                y += wh + 1.0;
            }
            let z = ui.interact(Rect::from_min_max(full.min, pos2(full.right(), y)), ui.id().with("wave"), Sense::hover());
            if z.hovered() { let s = ui.input(|i| i.smooth_scroll_delta.y); if s != 0.0 { self.zoom = (self.zoom * (1.0 - s * 0.004)).clamp(1.5, 60.0); } }
            for (i, (s, k)) in [("+", 0.75f32), ("–", 1.0 / 0.75)].into_iter().enumerate() {
                let r = Rect::from_min_size(pos2(full.right() - 24.0, full.top() + 5.0 + i as f32 * 21.0), vec2(20.0, 19.0));
                if key(ui, r, s, 15.0, None, true).on_hover_text("Zoom the waveforms (SHIFT + browse knob)").clicked() { self.zoom = (self.zoom * k).clamp(1.5, 60.0); }
            }
            // The lower edge of the waveforms: what they give up goes to the browser.
            let edge = ui.interact(Rect::from_min_max(pos2(full.left(), y - 5.0), pos2(full.right(), y + 3.0)), ui.id().with("wave height"), Sense::click_and_drag()).on_hover_cursor(CursorIcon::ResizeVertical);
            let on = edge.hovered() || edge.dragged();
            if on { ui.painter().line_segment([pos2(full.left(), y - 1.0), pos2(full.right(), y - 1.0)], stroke(2.0, INK)); }
            if let (true, Some(p)) = (edge.dragged(), edge.interact_pointer_pos()) { self.set.wave_size = (((p.y - full.top()) / rows as f32 - 1.0).clamp(26.0, most) / usual).clamp(0.2, 5.0); }
            if edge.double_clicked() { self.set.wave_size = 1.0; }
            if edge.drag_stopped() || edge.double_clicked() { self.set.save(); }
            edge.on_hover_text("Drag to change the height of the waveforms, double-click to reset");
            if self.set.fx_bar && !self.wide { let b = Rect::from_min_size(pos2(full.left(), y), vec2(full.width(), 32.0)); self.fx_bar(ui, b, &v); y += 33.0; }
            let mw = if !self.set.mixer || self.wide { 0.0 } else if four { 440.0 } else { 252.0 };
            let side = ((full.width() - mw - if mw > 0.0 { 2.0 } else { 1.0 }) / 2.0).floor();
            let left = Rect::from_min_size(pos2(full.left(), y), vec2(side, dh));
            let right = Rect::from_min_max(pos2(full.right() - side, y), pos2(full.right(), y + dh));
            self.drops.extend([(left, self.shown_decks[0]), (right, self.shown_decks[1])]);
            self.deck(ui, left, &v, &st, self.shown_decks[0], now);
            if mw > 0.0 { self.mixer(ui, Rect::from_min_max(pos2(left.right() + 1.0, y), pos2(right.left() - 1.0, y + dh)), &v); }
            self.deck(ui, right, &v, &st, self.shown_decks[1], now);
            let lib = Rect::from_min_max(pos2(full.left(), y + dh + 1.0), full.max);
            ui.scope_builder(UiBuilder::new().max_rect(lib), |ui| self.library(ui, &v));
        });
        self.drop_track(ctx, &v);
        self.ask_to_close(ctx, &v);
        self.ask_to_stop(ctx);
        let sample = Miss { what: Action::Mix(crate::model::mix_id(1, Param::Low)), own: 0.68, goal: 0.31, t: now, caught: false };
        if let Some(m) = v.miss.as_ref().or(self.example.map(|_| &sample)) { let w = ctx.content_rect(); catch_sign(ctx, m, now - m.t, pos2(w.center().x, w.top() + w.height() * 0.40)); }
        self.settings(ctx);
        ctx.request_repaint();
    }
}

impl App {
    /// Sound Color FX on the left, Beat FX on the right.
    fn fx_bar(&mut self, ui: &mut Ui, r: Rect, v: &View) {
        ui.painter().rect_filled(r, 0.0, PANEL);
        let h = 22.0;
        let y = r.center().y;
        let at = |x: f32, w: f32| Rect::from_min_size(pos2(x, y - h / 2.0), vec2(w, h));
        let mut x = r.left() + 10.0;
        x = label(ui, pos2(x, y), Align2::LEFT_CENTER, "COLOR FX", text(12.5), MUTED).right() + 10.0;
        let color = pick(v.mix[CFX].v, 8.0);
        for (i, n) in fx::COLORS.into_iter().enumerate() {
            let w = [58.0, 82.0, 58.0, 54.0, 56.0, 60.0][i];
            let p = key(ui, at(x, w), n, 12.5, (color == i).then_some(SYNC), true).on_hover_text("For the COLOR knobs of all channels. Press again to switch off.");
            if pressed(ui, &p) { self.act(Action::ColorFx(i as u8)); }
            x += w + 4.0;
        }
        if color >= fx::COLORS.len() { label(ui, pos2(x + 6.0, y), Align2::LEFT_CENTER, "All off", text(12.5), CUE); }
        // From the right edge inwards.
        let kind = pick(v.mix[FX_TYPE].v, 16.0).min(fx::NAMES.len() - 1);
        let on = v.mix[FX_ON].v > 0.5;
        let blink = (self.node.clock.session() * 2.0).rem_euclid(1.0) < 0.5;
        let mut x = r.right() - 10.0 - 58.0;
        let p = key(ui, at(x, 58.0), if on { "ON" } else { "OFF" }, 13.0, on.then_some(if blink { CUE } else { Color32::from_rgb(0xB0, 0x60, 0x12) }), true).on_hover_text("Beat FX on or off");
        if pressed(ui, &p) { self.act(Action::FxOn); }
        x -= 128.0;
        moving(ui, at(x, 118.0), self.node.clock.session() - v.seen.moved[FX_LEVEL], &value(FX_LEVEL, v.seen.value(FX_LEVEL).unwrap_or(v.mix[FX_LEVEL].v)));
        if let Some(n) = fader(ui, at(x, 118.0), v.mix[FX_LEVEL].v, false, self.who(v, v.mix[FX_LEVEL].peer), "fx level", 0.5, v.ghost[FX_LEVEL]) { self.send(Action::Mix(FX_LEVEL), n as f64); }
        x = label(ui, pos2(x - 6.0, y), Align2::RIGHT_CENTER, "LEVEL", text(12.5), MUTED).left() - 14.0;
        for (s, n) in [("▶", 1i8), ("", 0), ("◀", -1)] {
            if n == 0 {
                x -= 78.0;
                let t = fx::beat_text(kind, pick(v.mix[FX_BEAT + kind].v, 32.0));
                let t = if kind == 4 { format!("SIZE {t}") } else if t == "1" || t.contains('/') || t.ends_with("+1") || t.ends_with("-1") { format!("{t} beat") } else { format!("{t} beats") };
                label(ui, at(x, 78.0).center(), Align2::CENTER_CENTER, t, bold(14.0), INK);
                continue;
            }
            x -= 24.0;
            let p = key(ui, at(x, 24.0), s, 11.0, None, true).on_hover_text(if kind == 4 { "Reverb size: how long it rings, from 0.3 to 9 seconds. BEAT buttons on the controller. LEVEL is how loud." } else { "Length in beats" });
            if pressed(ui, &p) { self.act(Action::FxBeat(n)); }
        }
        x -= 88.0;
        let ch = pick(v.mix[FX_CH].v, 8.0);
        let names = ["CH 1", "CH 2", "CH 3", "CH 4", "MASTER"];
        let mut pick_ch = ch;
        let combo = |ui: &mut Ui, r: Rect, id: &str, now: &str, list: &[&str], out: &mut usize| {
            ui.scope_builder(UiBuilder::new().max_rect(r), |ui| {
                ui.spacing_mut().interact_size.y = h;
                ui.spacing_mut().button_padding.y = 1.0;
                ComboBox::from_id_salt(id).selected_text(RichText::new(now).font(bold(12.5))).width(r.width() - 8.0).height(420.0).show_ui(ui, |ui| for (i, n) in list.iter().enumerate() { ui.selectable_value(out, i, *n); });
            });
        };
        combo(ui, at(x, 80.0), "fx ch", names.get(ch).copied().unwrap_or("MIC"), &names, &mut pick_ch);
        if pick_ch != ch { self.act(Action::FxCh(pick_ch as u8)); }
        x -= 134.0;
        let mut k = kind;
        combo(ui, at(x, 126.0), "fx type", fx::NAMES[kind], &fx::NAMES, &mut k);
        if k != kind { self.act(Action::FxType(k as u8)); }
        label(ui, pos2(x - 8.0, y), Align2::RIGHT_CENTER, "BEAT FX", text(12.5), MUTED);
    }

    fn free_deck(&self, v: &View) -> usize {
        let [l, r] = self.shown_decks;
        let order = if self.set.four_decks { vec![l, r, l ^ 2, r ^ 2] } else { vec![l, r] };
        // An empty deck first, then one that is not playing.
        order.iter().find(|d| v.decks[**d].track == 0).or(order.iter().find(|d| !v.decks[**d].playing)).copied().unwrap_or(l)
    }

    fn deck(&mut self, ui: &mut Ui, whole: Rect, v: &View, st: &net::Status, d: usize, now: f64) {
        ui.push_id(("deck", d), |ui| {
            let s = &v.decks[d];
            let track = v.tracks[d].as_ref();
            let on = track.is_some();
            let leader = (v.mix[LEADER].v * 8.0).round() as usize;
            let pos = s.pos_at(now);
            ui.painter().rect_filled(whole, 0.0, PANEL);
            let mut r = whole.shrink2(vec2(8.0, 6.0));

            // With four decks, the one behind this panel stays visible as a line.
            if self.set.four_decks && !self.wide {
                let o = d ^ 2;
                // Below, so that the number at the top is always the deck you have in your hands.
                let line = Rect::from_min_size(whole.left_bottom() - vec2(0.0, 24.0), vec2(whole.width(), 24.0));
                let resp = ui.interact(line, ui.id().with("other"), Sense::click()).on_hover_text(format!("Show deck {}", o + 1));
                ui.painter().rect_filled(line, 0.0, if resp.hovered() { RAISED } else { Color32::from_rgb(0x13, 0x13, 0x13) });
                let y = line.center().y;
                label(ui, pos2(line.left() + 12.0, y), Align2::CENTER_CENTER, o + 1, text(13.5), MUTED);
                if v.connected && v.decks[o].track != 0 { ui.painter().rect_filled(Rect::from_min_size(line.min, vec2(3.0, 24.0)), 0.0, self.who(v, v.decks[o].peer)); }
                if let Some(t) = &v.tracks[o] {
                    let os = &v.decks[o];
                    if os.playing { let c = pos2(line.left() + 29.0, y); ui.painter().add(Shape::convex_polygon(vec![c + vec2(-3.0, -5.0), c + vec2(5.0, 0.0), c + vec2(-3.0, 5.0)], PLAY, Stroke::NONE)); }
                    let end = format!("{}   -{}", v.bpm[o].map_or(String::new(), |b| format!("{b:.2}")), clock_text((t.len_s() - os.pos_at(now)) / os.tempo.max(0.01)));
                    let e = label(ui, pos2(line.right() - 8.0, y), Align2::RIGHT_CENTER, end, text(13.5), INK);
                    cell(ui, line.left() + 41.0, y, e.left() - line.left() - 52.0, &t.meta.title, text(13.5), MUTED);
                } else { cell(ui, line.left() + 41.0, y, 200.0, "Empty", text(13.5), Color32::from_gray(0x5A)); }
                if resp.clicked() { self.shown_decks[d % 2] = o; self.act(Action::Layer(o)); }
                r.max.y -= 24.0;
            }

            // The other DJ's hands: which deck, and on what.
            let did = v.seen.on(d).copied().filter(|l| now - l.t < SHOW.0 + SHOW.1);
            if let Some(l) = &did {
                ui.painter().rect_filled(whole, 0.0, them().gamma_multiply(0.10 * strength(now - l.t)));
                ui.painter().rect_stroke(whole, 0.0, stroke(5.0, them().gamma_multiply(strength(now - l.t))), StrokeKind::Inside);
            }
            let hit = |w: fn(&partner::What) -> bool| did.filter(|l| w(&l.what)).map_or(-1.0, |l| now - l.t);
            // Header: number, artwork, title, key and BPM.
            let hh = 42.0;
            let num = Rect::from_min_size(r.min, vec2(22.0, hh));
            let nc = if s.playing { INK } else { RAISED };
            ui.painter().rect_filled(num, 1.0, nc);
            label(ui, num.center(), Align2::CENTER_CENTER, d + 1, bold(18.0), ink_on(nc));
            if v.connected && s.track != 0 { ui.painter().rect_filled(Rect::from_min_max(num.left_bottom() - vec2(0.0, 4.0), num.max), 0.0, self.who(v, s.peer)); }
            let art = Rect::from_min_size(pos2(num.right() + 4.0, r.top()), Vec2::splat(hh));
            let tex = self.overview[d].2.clone().filter(|_| on);
            self.art(ui, art, tex.as_ref());
            let bpm = v.bpm[d].map_or("–".into(), |b| format!("{b:.2}"));
            let b = label(ui, r.right_top() + vec2(0.0, -4.0), Align2::RIGHT_TOP, bpm, bold(28.0), if on { INK } else { Color32::from_gray(0x5A) });
            // Below the key and the tempo as they are now: how the track is by itself.
            let low = r.top() + hh + 1.0;
            let mut end = b.left().min(r.right() - 62.0);
            if let Some(t) = track {
                let p = label(ui, pos2(r.right(), low), Align2::RIGHT_BOTTOM, format!("{:+.2}%", (s.tempo - 1.0) * 100.0), text(13.5), if s.synced && leader != d { SYNC } else { MUTED });
                let own = if t.meta.grid.is_empty() { t.meta.bpm } else { t.meta.grid.bpm_at(pos) };
                if own > 0.0 { end = end.min(label(ui, pos2(p.left() - 7.0, low), Align2::RIGHT_BOTTOM, format!("{own:.2}"), text(13.5), MUTED).left()); }
                end -= 12.0;
                if !t.meta.key.is_empty() {
                    let k = label(ui, pos2(end, r.top() - 1.0), Align2::RIGHT_TOP, keys::text(&t.meta.key, self.set.keys, s.key as i32), bold(17.0), Color32::from_rgb(0x7F, 0xD6, 0x8A));
                    let mut own = label(ui, pos2(end, low), Align2::RIGHT_BOTTOM, keys::text(&t.meta.key, self.set.keys, 0), text(13.5), MUTED);
                    if s.key != 0 { own = label(ui, pos2(own.left() - 5.0, low), Align2::RIGHT_BOTTOM, format!("{:+}", s.key), text(13.5), CUE); }
                    end = k.left().min(own.left()) - 10.0;
                }
            }
            let tx = art.right() + 8.0;
            let title = track.map_or(if v.loading[d] { "Loading…" } else if s.track != 0 { "Waiting for the track" } else { "No track loaded" }.to_string(), |t| t.meta.title.clone());
            cell(ui, tx, r.top() + 10.0, end - tx, &title, bold(17.0), if on { INK } else { MUTED });
            cell(ui, tx, r.top() + 31.0, end - tx, track.map_or("", |t| &t.meta.artist), text(14.0), MUTED);

            // Whole track: click or drag to jump.
            let o = Rect::from_min_size(pos2(r.left(), r.top() + hh + 5.0), vec2(r.width(), 46.0));
            ui.painter().rect_filled(o, 0.0, WELL);
            let ty = o.bottom() + 9.0;
            if let Some(t) = track {
                let len = t.len_s();
                let x = o.left() + (pos / len).clamp(0.0, 1.0) as f32 * o.width();
                // Cue names on top, the half waveform below them.
                let low = Rect::from_min_max(pos2(o.left(), o.top() + 15.0), o.max);
                if self.set.half_wave { half_wave(&ui.painter_at(low), low, &self.overview[d].1, x - o.left()); } else { small_wave(&ui.painter_at(low), low, &self.overview[d].1, x - o.left()); }
                let at = |s: f64| o.left() + (s / len) as f32 * o.width();
                for m in v.memory[d].iter() { triangle(ui.painter(), pos2(at(m.start), low.top() + 6.0), 5.0, false, MEMORY); }
                let mut cues: Vec<(usize, HotCue)> = v.hot[d].iter().enumerate().filter_map(|(i, h)| h.map(|h| (i, h))).collect();
                cues.sort_by(|a, b| a.1.start.total_cmp(&b.1.start));
                for (n, (i, h)) in cues.iter().enumerate() {
                    let c = Color32::from_rgb(h.rgb[0], h.rgb[1], h.rgb[2]);
                    let x = at(h.start).clamp(o.left(), o.right() - 13.0);
                    // A name takes the room up to the next cue.
                    let end = cues.get(n + 1).map_or(o.right(), |c| at(c.1.start) - 1.0).max(x + 5.0).min(o.right());
                    let p = ui.painter_at(Rect::from_min_max(pos2(x, o.top()), pos2(end, o.bottom())));
                    p.line_segment([pos2(at(h.start), o.top()), pos2(at(h.start), o.bottom())], stroke(2.0, c));
                    let name = format!("{} {}", (b'A' + *i as u8) as char, t.meta.cue_name(*i, h));
                    let g = short(ui, name.trim_end(), bold(12.5), ink_on(c), (end - x - 5.0).max(9.0));
                    p.rect_filled(Rect::from_min_size(pos2(x, o.top()), vec2(g.size().x + 6.0, 14.0)), 0.0, c);
                    p.galley(pos2(x + 3.0, o.top() + 7.0 - g.size().y / 2.0), g, ink_on(c));
                }
                triangle(ui.painter(), pos2(at(s.cue), o.bottom() - 6.0), 6.0, true, CUE);
                ui.painter().line_segment([pos2(x, o.top()), pos2(x, o.bottom())], stroke(2.0, INK));
                // Dragging takes a paused deck along. A playing one goes on, and jumps
                // once, when the mouse lets go: anything else would be heard as stutter.
                let resp = ui.interact(o, ui.id().with("seek"), Sense::click_and_drag());
                let place = resp.interact_pointer_pos().map(|p| (((p.x - o.left()) / o.width()) as f64).clamp(0.0, 1.0) * len);
                let away = resp.interact_pointer_pos().map_or(false, |p| (p.y - o.center().y).abs() > 70.0);
                let mut go = place.filter(|_| resp.clicked());
                if resp.dragged_by(PointerButton::Primary) {
                    if s.playing { self.aim[d] = place.filter(|_| !away); } else { self.aim[d] = None; if resp.drag_delta().x != 0.0 { go = place; } }
                } else { let aim = self.aim[d].take(); if resp.drag_stopped() { go = aim; } }
                if let Some(t) = go { let _ = self.node.input.send(Input::Seek(d, t)); }
                if let Some(t) = self.aim[d] {
                    let x = at(t);
                    ui.painter().line_segment([pos2(x, o.top()), pos2(x, o.bottom())], stroke(2.0, CUE));
                    let g = ui.painter().layout_no_wrap(clock_text(t), bold(13.5), Color32::BLACK);
                    let left = if x + g.size().x + 10.0 > o.right() { x - g.size().x - 8.0 } else { x };
                    let tag = Rect::from_min_size(pos2(left, o.bottom() - 17.0), vec2(g.size().x + 8.0, 17.0));
                    ui.painter().rect_filled(tag, 0.0, CUE);
                    ui.painter().galley(pos2(tag.left() + 4.0, tag.center().y - g.size().y / 2.0), g, Color32::BLACK);
                }
                let left = (len - pos) / s.tempo.max(0.01);
                label(ui, pos2(r.left(), ty), Align2::LEFT_CENTER, clock_text(pos), text(13.5), MUTED);
                let blink = left < 30.0 && s.playing && (now * 2.0).rem_euclid(1.0) < 0.5;
                label(ui, pos2(r.right(), ty), Align2::RIGHT_CENTER, format!("-{}", clock_text(left)), text(13.5), if blink { Color32::from_rgb(0xFF, 0x4B, 0x40) } else { INK });
                let c = pos2(r.center().x, ty);
                match st.sending {
                    Some((id, p)) if id == t.id => { label(ui, c, Align2::CENTER_CENTER, format!("Sending to {}, {:.0}%", st.partner, p * 100.0), text(13.5), them()); }
                    _ if t.meta.grid.is_empty() => { label(ui, c, Align2::CENTER_CENTER, "No beat grid. Give it one under GRID.", text(13.5), MUTED); }
                    _ => {
                        // Memory cues: previous, next, save, delete.
                        let x = c.x - 88.0;
                        label(ui, pos2(x, c.y), Align2::LEFT_CENTER, "MEMORY", text(12.0), MUTED);
                        let any = !v.memory[d].is_empty();
                        let call = any && !(self.set.mem_lock && s.playing);
                        let mut x = x + 52.0;
                        for (n, w, ok, a, tip) in [("◀", 24.0, call, Action::MemCall(d, -1), "Previous memory cue"), ("▶", 24.0, call, Action::MemCall(d, 1), "Next memory cue"), ("SAVE", 38.0, true, Action::MemSet(d), "Save the cue point or the running loop as a memory cue (in SpectreDeck only, not in rekordbox)"), ("DEL", 32.0, any, Action::MemDelete(d), "Delete the memory cue you just called up (in SpectreDeck only)")] {
                            let p = key(ui, Rect::from_min_size(pos2(x, c.y - 8.0), vec2(w, 16.0)), n, 11.5, None, ok).on_hover_text(tip);
                            if ok && pressed(ui, &p) { self.act(a); }
                            x += w + 3.0;
                        }
                    }
                }
                if !self.wide {
                    let on = self.grid_tab[d];
                    let p = key(ui, Rect::from_min_size(pos2(r.right() - 104.0, ty - 8.0), vec2(38.0, 16.0)), "GRID", 11.5, on.then_some(MEMORY), true).on_hover_text("Correct this track's beat grid and tempo, in place of the pads");
                    if pressed(ui, &p) { self.grid_tab[d] = !on; }
                }
            } else if let Some((id, p)) = st.receiving {
                if id == s.track {
                    ui.painter().rect_filled(Rect::from_min_size(o.min, vec2(o.width() * p, o.height())), 0.0, them().gamma_multiply(0.35));
                    label(ui, o.center(), Align2::CENTER_CENTER, format!("Receiving from {}, {:.0}%", st.partner, p * 100.0), text(14.0), INK);
                }
            }
            if self.wide { return; }

            // Lower part: Cue and Play, jog display, pads, sync, tempo.
            let area = Rect::from_min_max(pos2(r.left(), ty + 12.0), r.max);
            let h = area.height();
            let rad = ((h - 8.0) / 4.0).min(35.0);
            let cx = area.left() + rad;
            let blink = (now * 2.0).rem_euclid(1.0) < 0.5;
            let at_cue = (pos - s.cue).abs() < 0.002;
            let c = round(ui, pos2(cx, area.bottom() - rad * 3.0 - 6.0), rad, "Cue", CUE, on && (s.playing || at_cue || blink), on);
            ping(ui, c.rect, hit(|w| matches!(w, partner::What::Cue | partner::What::CuePoint)));
            if on {
                let back = ui.input(|i| i.modifiers.shift);
                if pressed(ui, &c) { self.act(if back { Action::ToStart(d) } else { Action::Cue(d) }); }
                if c.drag_stopped() || c.clicked() { self.send(Action::Cue(d), 0.0); }
            }
            let c = round(ui, pos2(cx, area.bottom() - rad), rad, "Play", PLAY, on && (s.playing || blink), on);
            ping(ui, c.rect, hit(|w| matches!(w, partner::What::Play | partner::What::Pause)));
            if on && pressed(ui, &c) { self.act(Action::Play(d)); }
            let mut x = cx + rad + 12.0;
            if area.width() >= 520.0 {
                let q = (h / 2.0).min(74.0);
                self.jog(ui, pos2(x + q, area.center().y), q, v, d, pos, leader);
                if let Some(l) = &did { hand(ui.painter(), pos2(x + q, area.center().y), q, l, now, them()); }
                x += q * 2.0 + 12.0;
            }
            // Tempo fader: down is faster, as on the hardware.
            let f = Rect::from_min_max(pos2(area.right() - 30.0, area.top()), pos2(area.right(), area.bottom() - 17.0));
            let k = ((s.tempo - 1.0) / s.range).clamp(-1.0, 1.0) as f32;
            moving(ui, f, now - v.seen.moved[MIX_COUNT + d], &format!("{:+.1}%", (s.tempo - 1.0) * 100.0).replace('-', "−"));
            if let Some(n) = fader(ui, f, 0.5 - k * 0.5, true, self.who(v, s.peer), "tempo", 0.5, v.ghost[MIX_COUNT + d].map(|g| 0.5 - g * 0.5)) { self.send(Action::Tempo(d), 1.0 - 2.0 * n as f64); }
            let rr = Rect::from_min_max(pos2(f.left() - 8.0, area.bottom() - 15.0), pos2(area.right() + 4.0, area.bottom()));
            let resp = ui.interact(rr, ui.id().with("range"), Sense::click()).on_hover_text("Tempo range. Click to change.");
            label(ui, rr.center(), Align2::CENTER_CENTER, if s.range > 0.5 { "Wide".into() } else { format!("±{:.0}", s.range * 100.0) }, text(13.0), if resp.hovered() { INK } else { MUTED });
            if resp.clicked() { self.act(Action::TempoRange(d)); }
            let sw = 60.0;
            let sx = f.left() - 10.0 - sw;
            let kh = (h - 12.0) / 4.0;
            let slot = |i: f32, half: f32| Rect::from_min_size(pos2(sx + half * (sw + 4.0) / 2.0, area.top() + i * (kh + 4.0)), vec2(if i == 2.0 { (sw - 4.0) / 2.0 } else { sw }, kh));
            let red = Color32::from_rgb(0xE0, 0x3A, 0x30);
            for (r, name, lit, ok, a, tip) in [
                (slot(0.0, 0.0), "MASTER", (leader == d && on).then_some(CUE), on, Action::Leader(d), "Make this the deck the others sync to"),
                (slot(1.0, 0.0), "SYNC", s.synced.then_some(SYNC), on, Action::Sync(d), "Follow the master's tempo and beat, until you switch it off"),
                (slot(2.0, 0.0), "Q", s.quantize.then_some(red), true, Action::Quantize(d), "Quantize: jumps, loops and cues on this deck stay on the beat"),
                (slot(2.0, 1.0), "MT", s.keylock.then_some(red), true, Action::KeyLock(d), "Master Tempo: the key stays when the tempo changes (hold KEY SYNC on the DDJ-FLX10)"),
                (slot(3.0, 0.0), "RESET", None, on && s.tempo != 1.0, Action::TempoReset(d), "Back to the track's own tempo"),
            ] {
                let p = key(ui, r, name, 13.5, lit, ok).on_hover_text(tip);
                match name {
                    "SYNC" => ping(ui, r, hit(|w| matches!(w, partner::What::Sync(_)))),
                    "Q" => ping(ui, r, hit(|w| matches!(w, partner::What::Quantize(_)))),
                    "MT" => ping(ui, r, hit(|w| matches!(w, partner::What::MasterTempo(_)))),
                    _ => {}
                }
                if ok && pressed(ui, &p) { self.act(a); }
            }

            // Pads: two rows of four, then loops.
            let w = sx - 10.0 - x;
            let gap = 4.0;
            let pw = (w - 3.0 * gap) / 4.0;
            let lh = 25.0;
            let th = 19.0;
            let ph = (h - 2.0 * lh - th - 4.0 * gap) / 2.0;
            let (mode, page) = self.node.midi.lock().pad_mode(d);
            let pages = crate::midi::pad_pages(mode).0 as usize;
            // The pad menu. Modes SpectreDeck can't do yet only show up when the controller picks them.
            let mut tabs = vec![0, 2, 6, 7];
            if !tabs.contains(&mode) { tabs.push(mode); }
            let pager = if pages > 1 { 62.0 } else { 0.0 };
            let editing = self.grid_tab[d] && on;
            let tw = (w - pager - (tabs.len() - 1) as f32 * gap) / tabs.len() as f32;
            if pages > 1 && !editing {
                let r = Rect::from_min_size(pos2(x + w - pager + 4.0, area.top()), vec2(pager - 4.0, th));
                label(ui, r.center(), Align2::CENTER_CENTER, format!("{}/{pages}", page + 1), text(12.5), MUTED);
                for (k, side) in [(-1i32, r.left()), (1, r.right() - 17.0)] {
                    let b = Rect::from_min_size(pos2(side, r.top()), vec2(17.0, th));
                    let ok = (0..pages as i32).contains(&(page as i32 + k));
                    let p = key(ui, b, if k < 0 { "◀" } else { "▶" }, 11.0, None, ok).on_hover_text("Page, as with PAGE on the controller");
                    if ok && p.clicked() { self.node.midi.lock().set_page(d, page as i32 + k); }
                }
            }
            for (i, m) in tabs.iter().enumerate() {
                let r = Rect::from_min_size(pos2(x + i as f32 * (tw + gap), area.top()), vec2(tw, th));
                let resp = ui.interact(r, ui.id().with(("mode", i)), Sense::click());
                let sel = *m == mode && !editing;
                if sel || resp.hovered() { ui.painter().rect_filled(r, 2.0, if sel { HOVER } else { RAISED }); }
                if sel { ui.painter().rect_filled(Rect::from_min_max(pos2(r.left(), r.bottom() - 2.0), r.max), 0.0, SYNC); }
                let name = if tw < 72.0 { ["CUE", "FX 1", "JUMP", "SAMP", "KEYB", "FX 2", "LOOP", "KEY"][*m] } else { crate::midi::PAD_NAMES[*m] };
                let g = short(ui, name, bold(12.0), if sel { INK } else { MUTED }, tw - 2.0);
                ui.painter().galley(r.center() - g.size() / 2.0 - vec2(0.0, 1.0), g, INK);
                resp.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, sel, name));
                if resp.clicked() { self.grid_tab[d] = false; let mut s = self.node.midi.lock(); s.modes[d] = *m as u8; s.relight(); }
            }
            if editing { self.grid_keys(ui, Rect::from_min_size(pos2(x, area.top() + th + gap), vec2(w, 2.0 * ph + gap)), d, track, s.tempo); }
            else { for i in 0..8 {
                let pr = Rect::from_min_size(pos2(x + (i % 4) as f32 * (pw + gap), area.top() + th + gap + (i / 4) as f32 * (ph + gap)), vec2(pw, ph));
                if mode == 0 { self.pad(ui, pr, v, d, page * 8 + i, on); } else { self.mode_pad(ui, pr, v, d, i, on, mode, page); }
                if let Some(partner::Did { what: partner::What::HotCue(n), t, .. }) = did { if mode == 0 && n == page * 8 + i { ping(ui, pr, now - t); } }
            } }
            let active = s.looping.map(|(a, b)| track.filter(|t| !t.meta.grid.is_empty()).map_or(0.0, |t| t.meta.grid.beat_at(b) - t.meta.grid.beat_at(a)));
            let y = area.bottom() - 2.0 * lh - gap;
            let w5 = (w - 4.0 * gap) / 5.0;
            for (i, n) in [1.0f32, 2.0, 4.0, 8.0, 16.0].into_iter().enumerate() {
                let pr = Rect::from_min_size(pos2(x + i as f32 * (w5 + gap), y), vec2(w5, lh));
                let lit = active.map_or(false, |x| (x - n as f64).abs() < 0.05);
                let p = key(ui, pr, &format!("{n}"), 14.0, lit.then_some(CUE), on).on_hover_text(format!("Loop {n} beats"));
                if on && pressed(ui, &p) { self.act(Action::BeatLoop(d, n)); }
            }
            let y = y + lh + gap;
            for (i, (name, a, tip)) in [if s.looping.is_some() { ("1/2X", Action::LoopScale(d, 0.5), "Halve the loop") } else { ("IN", Action::LoopIn(d), "Loop start") }, if s.looping.is_some() { ("2X", Action::LoopScale(d, 2.0), "Double the loop") } else { ("OUT", Action::LoopOut(d), "Loop end") }, ("EXIT", Action::LoopExit(d), "Leave the loop"), ("◀ 4", Action::BeatJump(d, -4.0), "Jump 4 beats back"), ("4 ▶", Action::BeatJump(d, 4.0), "Jump 4 beats forward")].into_iter().enumerate() {
                let pr = Rect::from_min_size(pos2(x + i as f32 * (w5 + gap), y), vec2(w5, lh));
                let begun = v.loop_from[d].is_some();
                let p = key(ui, pr, name, 13.0, (i == 0 && begun).then_some(CUE), on && (i != 2 || begun || s.looping.is_some())).on_hover_text(tip);
                if on && pressed(ui, &p) { self.act(a); }
            }
        });
    }

    /// The largest size at which the window still has room for everything.
    fn most_zoom(ctx: &Context) -> f32 {
        let w = ctx.content_rect().size() * ctx.zoom_factor();
        (w.x / ROOM[0]).min(w.y / ROOM[1]).clamp(UI_ZOOM.0, UI_ZOOM.1)
    }
    fn fit_zoom(&mut self, ctx: &Context) {
        let now = ctx.zoom_factor();
        // Ctrl with + − 0 changes it as well.
        if (now - self.zoomed).abs() > 0.001 { self.set.ui_zoom = now.clamp(UI_ZOOM.0, UI_ZOOM.1); self.unsaved = Some(Instant::now()); }
        // A window made smaller than it can be, at the edge of the screen for
        // instance, is no reason to shrink what you left at its usual size.
        let z = self.set.ui_zoom.min(Self::most_zoom(ctx).max(1.0));
        if (now - z).abs() > 0.004 { ctx.set_zoom_factor(z); self.zoomed = z; } else { self.zoomed = now; }
    }

    /// The beat grid's controls, in place of the pads.
    fn grid_keys(&mut self, ui: &mut Ui, area: Rect, d: usize, track: Option<&TrackRef>, speed: f64) {
        let gap = 4.0;
        let h = (area.height() - 3.0 * gap) / 4.0;
        let on = track.is_some();
        let has = track.map_or(false, |t| !t.meta.grid.is_empty());
        let fixed = track.map_or(false, |t| t.meta.base.is_some());
        let id = track.map_or(0, |t| t.id);
        let cell = |row: f32, i: usize, of: usize| { let w = (area.width() - (of - 1) as f32 * gap) / of as f32; Rect::from_min_size(area.min + vec2(i as f32 * (w + gap), row * (h + gap)), vec2(w, h)) };
        let mut edit = None;
        let rows: [&[(&str, bool, Edit, &str)]; 4] = [
            &[("◀◀", has, Edit::Move(-0.010), "Grid 10 ms earlier"), ("◀", has, Edit::Move(-0.001), "Grid 1 ms earlier"), ("▶", has, Edit::Move(0.001), "Grid 1 ms later"), ("▶▶", has, Edit::Move(0.010), "Grid 10 ms later")],
            &[("BEAT", has, Edit::Beat, "Puts the nearest beat at the playhead. Pause on a kick first."), ("ONE", has, Edit::One, "Makes the beat nearest to the playhead the first of its bar (red line)"), ("+1/2", has, Edit::Half, "Moves the grid by half a beat, if it sits on the off-beat")],
            &[],
            &[],
        ];
        for (n, row) in rows.iter().enumerate() {
            for (i, (name, ok, e, tip)) in row.iter().enumerate() {
                let p = key(ui, cell(n as f32, i, row.len()), name, 12.5, None, *ok).on_hover_text(*tip);
                if *ok && pressed(ui, &p) { edit = Some(e.clone()); }
            }
        }
        // The tempo itself: drag or type, halve, double.
        let r = cell(2.0, 0, 2);
        let now = track.filter(|_| has).map_or(0.0, |t| Slim::of(&t.meta.grid).bpm);
        let mut bpm = now;
        ui.scope_builder(UiBuilder::new().max_rect(r), |ui| {
            ui.spacing_mut().interact_size = r.size();
            ui.spacing_mut().button_padding = vec2(2.0, 0.0);
            ui.style_mut().override_font_id = Some(bold(14.0));
            ui.add_enabled(on, DragValue::new(&mut bpm).speed(0.01).range(if has { 20.0..=400.0 } else { 0.0..=400.0 }).fixed_decimals(2).update_while_editing(false))
        }).inner.on_hover_text("The track's own BPM. Click to type it, or drag. The beat you placed last with BEAT or ONE stays where it is.");
        if (bpm - now).abs() > 1e-4 && bpm >= 20.0 { edit = Some(Edit::Bpm(bpm)); }
        for (i, name, e, tip) in [(2, "1/2X", Edit::Halve, "Half the BPM"), (3, "2X", Edit::Double, "Twice the BPM")] {
            let p = key(ui, cell(2.0, i, 4), name, 12.5, None, has).on_hover_text(tip);
            if has && pressed(ui, &p) { edit = Some(e); }
        }
        // Tap, fit, reset.
        let heard = self.tap[d].bpm();
        let name = heard.map_or(if self.tap[d].n > 0 { "TAP…".into() } else { "TAP".into() }, |b| format!("{:.0}", b / speed.max(0.01)));
        let p = key(ui, cell(3.0, 0, 3), &name, 12.5, heard.map(|_| CUE), on).on_hover_text("Tap along to the beat, at least 8 times. Then SpectreDeck looks for the exact tempo and the beats near it.");
        if on && pressed(ui, &p) { self.tap[d].hit(Instant::now()); }
        for (i, name, ok, e, tip) in [
            (1, "FIT", has, Edit::Fit, "Corrects a tempo that is slightly off: put a beat in place with BEAT near the start, pause on a kick much later, and press FIT. The grid is stretched to match both."),
            (2, "RESET", fixed, Edit::Reset, "Back to the grid the track came with"),
        ] {
            let p = key(ui, cell(3.0, i, 3), name, 12.5, None, ok).on_hover_text(tip);
            if ok && pressed(ui, &p) { edit = Some(e); }
        }
        if let (Some(b), Some(t)) = (self.tap[d].done(Instant::now()), track) {
            // Measuring takes a moment, so it must not hold up the window.
            let (t, input, near) = (t.clone(), self.node.input.clone(), b / speed.max(0.01));
            std::thread::spawn(move || {
                let g = crate::beats::near(&crate::beats::Envelope::of(&t.audio, t.rate), near);
                let _ = input.send(Input::Grid(d, t.id, g.map_or(Edit::Bpm(near), |g| Edit::Set(Slim::of(&g)))));
            });
        }
        if let Some(e) = edit { let _ = self.node.input.send(Input::Grid(d, id, e)); }
    }

    fn art(&self, ui: &Ui, r: Rect, t: Option<&TextureHandle>) {
        match t {
            Some(t) => { ui.painter().image(t.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE); }
            None => { ui.painter().rect_filled(r, 0.0, RAISED); ui.painter().circle_stroke(r.center(), r.width() * 0.3, stroke(1.0, HOVER)); ui.painter().circle_filled(r.center(), r.width() * 0.07, HOVER); }
        }
    }

    /// The jog display: the needle turns with the record.
    fn jog(&self, ui: &Ui, c: Pos2, q: f32, v: &View, d: usize, pos: f64, leader: usize) {
        let p = ui.painter();
        let s = &v.decks[d];
        p.circle_filled(c, q, WELL);
        p.circle_stroke(c, q - 1.0, stroke(2.0, HOVER));
        if let Some((e, at)) = self.egg[d] {
            let n = (at.elapsed().as_secs_f32() / eggs::FRAME.as_secs_f32()) as usize;
            if let Some(t) = self.film.iter().find(|f| f.0 == e).and_then(|f| f.1.get(n)) {
                // Cut to a circle, like the display.
                let mut m = Mesh::with_texture(t.id());
                let r = q - 3.0;
                m.vertices.push(epaint::Vertex { pos: c, uv: pos2(0.5, 0.5), color: Color32::WHITE });
                for i in 0..=48u32 { let a = i as f32 / 48.0 * std::f32::consts::TAU; let u = vec2(a.cos(), a.sin()); m.vertices.push(epaint::Vertex { pos: c + u * r, uv: pos2(0.5, 0.5) + u * 0.5, color: Color32::WHITE }); if i > 0 { m.add_triangle(0, i, i + 1); } }
                p.add(Shape::mesh(m));
                return;
            }
        }
        let Some(t) = &v.tracks[d] else { return };
        let dir = |sec: f64, r: f32| { let a = (sec / 1.8).rem_euclid(1.0) as f32 * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2; c + vec2(a.cos(), a.sin()) * r };
        let done = (pos / t.len_s()).clamp(0.0, 1.0) as f32;
        let n = (done * 72.0).ceil() as usize;
        let ring: Vec<Pos2> = (0..=n).map(|i| { let a = (i as f32 / 72.0).min(done) * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2; c + vec2(a.cos(), a.sin()) * (q - 6.0) }).collect();
        if ring.len() > 1 { p.add(Shape::line(ring, stroke(3.0, Color32::from_gray(0x70)))); }
        p.line_segment([dir(s.cue, q - 14.0), dir(s.cue, q - 9.0)], stroke(3.0, CUE));
        p.line_segment([dir(pos, q * 0.62), dir(pos, q - 2.0)], stroke(3.0, INK));
        label(ui, c - vec2(0.0, 9.0), Align2::CENTER_CENTER, v.bpm[d].map_or("–".into(), |b| format!("{b:.1}")), bold(q * 0.33), INK);
        label(ui, c + vec2(0.0, 10.0), Align2::CENTER_CENTER, format!("-{}", clock_text((t.len_s() - pos) / s.tempo.max(0.01))), text(q * 0.2), MUTED);
        if leader == d { label(ui, c + vec2(0.0, 25.0), Align2::CENTER_CENTER, "MASTER", bold(q * 0.16), CUE); } else if s.synced { label(ui, c + vec2(0.0, 25.0), Align2::CENTER_CENTER, "SYNC", bold(q * 0.16), SYNC); }
    }

    fn pad(&mut self, ui: &mut Ui, r: Rect, v: &View, d: usize, i: usize, on: bool) {
        let h = v.hot[d][i];
        let resp = ui.interact(r, ui.id().with(("pad", i)), if on { Sense::click_and_drag() } else { Sense::hover() });
        let down = resp.is_pointer_button_down_on();
        let letter = (b'A' + i as u8) as char;
        let p = ui.painter();
        match h {
            Some(h) => {
                let c = Color32::from_rgb(h.rgb[0], h.rgb[1], h.rgb[2]);
                p.rect_filled(r, 2.0, if down { INK } else if resp.hovered() { c.gamma_multiply(0.9) } else { c });
                let k = ink_on(c);
                p.text(r.min + vec2(6.0, 2.0), Align2::LEFT_TOP, letter, bold(15.0), k);
                let name = v.tracks[d].as_ref().map_or("", |t| t.meta.cue_name(i, &h)).to_string();
                // On a small pad the name takes the place of the time.
                let tight = r.width() < 84.0 && !name.is_empty();
                if tight { let g = short(ui, &name, text(12.5), k, r.width() - 8.0); p.galley(pos2(r.left() + 5.0, r.bottom() - 2.0 - g.size().y), g, k); }
                else { p.text(r.right_bottom() - vec2(5.0, 2.0), Align2::RIGHT_BOTTOM, format!("{:02}:{:02}", (h.start / 60.0) as u32, (h.start % 60.0) as u32), text(12.5), k); }
                if !name.is_empty() && !tight { let g = short(ui, &name, text(13.0), k, r.width() - 26.0 - if h.end.is_some() { 24.0 } else { 0.0 }); p.galley(r.min + vec2(20.0, 3.0), g, k); }
                if h.end.is_some() { p.text(r.right_top() + vec2(-5.0, 3.0), Align2::RIGHT_TOP, "loop", text(12.0), k); }
            }
            None => {
                p.rect_filled(r, 2.0, if down { HOVER } else if resp.hovered() && on { Color32::from_rgb(0x30, 0x30, 0x30) } else { Color32::from_rgb(0x26, 0x26, 0x26) });
                p.text(r.min + vec2(6.0, 2.0), Align2::LEFT_TOP, letter, bold(15.0), Color32::from_gray(if on { 0x80 } else { 0x4A }));
            }
        }
        if !on { return; }
        if pressed(ui, &resp) { self.act(Action::HotCue(d, i)); }
        if resp.drag_stopped() || resp.clicked() { self.send(Action::HotCue(d, i), 0.0); }
        if resp.secondary_clicked() { self.act(Action::ClearHotCue(d, i)); }
        resp.on_hover_text(if h.is_some() { "Right-click to delete" } else { "Set a hot cue here" });
    }

    /// A pad outside Hot Cue mode: the same functions and places as on the controller.
    fn mode_pad(&mut self, ui: &mut Ui, r: Rect, v: &View, d: usize, i: usize, on: bool, mode: usize, page: usize) {
        let s = &v.decks[d];
        let beats = |b: f64| if b < 1.0 { format!("1/{:.0}", 1.0 / b) } else { format!("{b:.0}") };
        let violet = Color32::from_rgb(180, 50, 255);
        let pad = crate::midi::pad_action(mode, page, d, i).map(|a| {
            let (name, c, active, tip) = match a {
                Action::BeatJump(_, b) => {
                    let (back, n) = (b < 0.0, if b.abs() == crate::midi::FINE { "FINE".into() } else { beats(b.abs() as f64) });
                    (if back { format!("◀ {n}") } else { format!("{n} ▶") }, Color32::from_rgb(0, 200, 255), false, if b.abs() == crate::midi::FINE { "A tiny step (1/32 beat)".into() } else { format!("Jump {n} beats {}", if back { "back" } else { "forward" }) })
                }
                Action::BeatLoop(_, n) => {
                    let g = v.tracks[d].as_ref().map(|t| &t.meta.grid).filter(|g| !g.is_empty());
                    let active = s.looping.zip(g).map_or(false, |((a, b), g)| ((g.beat_at(b) - g.beat_at(a)) / n as f64 - 1.0).abs() < 0.02);
                    (beats(n as f64), CUE, active, format!("Loop {} beats", beats(n as f64)))
                }
                Action::KeyShift(_, 0) if page == 4 => ("RESET".into(), PLAY, false, "Original key".to_string()),
                Action::KeyShift(_, k) => (format!("{k:+}").replace("+0", "0"), if k == 0 { PLAY } else { violet }, s.key == k, if k == 0 { "Original key".into() } else { format!("Shift the key by {k:+} semitones") }),
                Action::KeyStep(_, k) => (if k > 0 { "UP".into() } else { "DOWN".to_string() }, SYNC, false, "One semitone".into()),
                _ => ("KEY SYNC".into(), SYNC, s.key != 0, "Shift to the nearest key that goes with the master's; press again to go back".into()),
            };
            (name, a, c, active, tip)
        });
        let Some((name, a, c, active, tip)) = pad else {
            ui.painter().rect_filled(r, 2.0, Color32::from_rgb(0x22, 0x22, 0x22));
            if i == 0 && matches!(mode, 1 | 3 | 4 | 5) { cell(ui, r.left() + 6.0, r.center().y, r.width() * 4.0, "Not in SpectreDeck yet", text(13.5), MUTED); }
            return;
        };
        let resp = ui.interact(r, ui.id().with(("mpad", mode, i)), if on { Sense::click_and_drag() } else { Sense::hover() });
        let full = active || resp.is_pointer_button_down_on();
        let p = ui.painter();
        p.rect_filled(r, 2.0, if full && on { c } else if resp.hovered() && on { HOVER } else { RAISED });
        if on { p.rect_filled(Rect::from_min_max(pos2(r.left(), r.bottom() - 4.0), r.max), 0.0, c); }
        p.text(r.center() - vec2(0.0, 2.0), Align2::CENTER_CENTER, &name, bold(if name.chars().count() > 5 && r.width() < 84.0 { 12.0 } else { 16.0 }), if !on { Color32::from_gray(0x5A) } else if full { ink_on(c) } else { INK });
        resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, on, &tip));
        if on && pressed(ui, &resp) { self.act(a); }
        resp.on_hover_text(tip);
    }

    fn mixer(&mut self, ui: &mut Ui, r: Rect, v: &View) {
        ui.push_id("mixer", |ui| {
            ui.painter().rect_filled(r, 0.0, PANEL);
            let four = self.set.four_decks;
            let now = self.node.clock.session();
            // The colour knobs carry the name of what they do, and are dimmed when that is nothing.
            let color = ["SPACE", "D.ECHO", "CRUSH", "PITCH", "NOISE", "FILTER"].get(pick(v.mix[CFX].v, 8.0)).copied();
            let (color, color_on) = (color.unwrap_or("OFF"), color.is_some());
            // Four channels in the order of the hardware: 3 1 2 4.
            let strips: &[(usize, f32, f32)] = if four { &[(2, 0.0, 1.0), (0, 94.0, 1.0), (1, 94.0, -1.0), (3, 0.0, -1.0)] } else { &[(0, 0.0, 1.0), (1, 0.0, -1.0)] };
            for &(d, inset, sx) in strips {
                let edge = if sx > 0.0 { r.left() + inset } else { r.right() - inset };
                if inset > 0.0 { ui.painter().line_segment([pos2(edge, r.top() + 8.0), pos2(edge, r.bottom() - 8.0)], stroke(1.0, LINE)); }
                let kx = edge + sx * 26.0;
                for (i, (p, name)) in [(Param::Gain, "TRIM"), (Param::High, "HI"), (Param::Mid, "MID"), (Param::Low, "LOW"), (Param::Filter, color)].into_iter().enumerate() {
                    let id = mix_id(d, p);
                    moving(ui, Rect::from_center_size(pos2(kx, r.top() + 24.0 + i as f32 * 57.0), Vec2::splat(34.0)), now - v.seen.moved[id], &value(id, v.seen.value(id).unwrap_or(v.mix[id].v)));
                    if let Some(x) = knob(ui, pos2(kx, r.top() + 24.0 + i as f32 * 57.0), 14.0, v.mix[id].v, true, self.who(v, v.mix[id].peer), name, v.ghost[id]) { self.send(Action::Mix(id), x as f64); }
                }
                if !color_on { ui.painter().rect_filled(Rect::from_center_size(pos2(kx, r.top() + 24.0 + 4.0 * 57.0 - 2.0), vec2(44.0, 36.0)), 0.0, Color32::from_rgba_unmultiplied(0x1C, 0x1C, 0x1C, 190)); }
                let fx = edge + sx * if four { 66.0 } else { 74.0 };
                label(ui, pos2(fx, r.top() + 13.0), Align2::CENTER_CENTER, d + 1, bold(16.0), if v.decks[d].playing { INK } else { MUTED });
                let p = key(ui, Rect::from_center_size(pos2(fx, r.top() + 37.0), vec2(42.0, 22.0)), "CUE", 13.0, v.local.pfl[d].then_some(CUE), true).on_hover_text("Hear this deck in your headphones. Only you hear it.");
                if pressed(ui, &p) { self.act(Action::Pfl(d)); }
                if v.seen.look.pfl[d] {
                    let m = Rect::from_center_size(pos2(fx - sx * 25.0, r.top() + 37.0), vec2(4.0, 22.0));
                    ui.painter().rect_filled(m, 1.0, them());
                    ui.interact(m.expand(3.0), ui.id().with(("theirs", d)), Sense::hover()).on_hover_text("The other DJ has this deck in their headphones.");
                }
                // Level in segments, like the meters on the unit.
                let lv = f32::from_bits(self.node.meters.level[d].load(std::sync::atomic::Ordering::Relaxed)).min(1.0).sqrt();
                let m = Rect::from_center_size(pos2(fx + sx * 21.0, r.top() + 137.0), vec2(6.0, 156.0));
                for i in 0..24 {
                    let y = m.bottom() - (i as f32 + 1.0) * 6.5;
                    let c = if i >= 22 { Color32::from_rgb(0xFF, 0x3B, 0x30) } else if i >= 18 { CUE } else { PLAY };
                    ui.painter().rect_filled(Rect::from_min_size(pos2(m.left(), y), vec2(6.0, 5.0)), 0.0, if lv * 24.0 > i as f32 + 0.5 { c } else { Color32::from_rgb(0x10, 0x10, 0x10) });
                }
                let id = mix_id(d, Param::Fader);
                let f = Rect::from_center_size(pos2(fx - sx * 2.0, r.top() + 137.0), vec2(30.0, 168.0));
                moving(ui, f, now - v.seen.moved[id], &value(id, v.seen.value(id).unwrap_or(v.mix[id].v)));
                if let Some(x) = fader(ui, f, v.mix[id].v, true, self.who(v, v.mix[id].peer), ["f1", "f2", "f3", "f4"][d], 1.0, v.ghost[id]) { self.send(Action::Mix(id), x as f64); }
                let a = v.mix[ASSIGN + d];
                let (name, next) = if a.v < 0.25 { ("A", 0.5) } else if a.v > 0.75 { ("B", 0.0) } else { ("THRU", 1.0) };
                let p = key(ui, Rect::from_center_size(pos2(fx, r.top() + 237.0), vec2(42.0, 20.0)), name, 12.5, None, true).on_hover_text("Crossfader side. Click to change.");
                if pressed(ui, &p) { self.act(Action::Assign(d, next)); }
            }
            let cx = r.center().x;
            if let Some(x) = knob(ui, pos2(cx, r.top() + 24.0), 14.0, v.local.master, false, INK, "MASTER", None) { self.send(Action::Master, x as f64); }
            let p = key(ui, Rect::from_center_size(pos2(cx, r.top() + 69.0), vec2(42.0, 20.0)), "CUE", 12.5, v.local.master_cue.then_some(CUE), true).on_hover_text("MASTER CUE: hear the master in your headphones. CUE MIX blends it with the decks you listen to.");
            if pressed(ui, &p) { self.act(Action::MasterCue); }
            if let Some(x) = knob(ui, pos2(cx, r.top() + 104.0), 14.0, v.local.cue_mix, false, INK, "CUE MIX", None) { self.send(Action::CueMix, x as f64); }
            if let Some(x) = knob(ui, pos2(cx, r.top() + 157.0), 14.0, v.local.phones, false, INK, "PHONES", None) { self.send(Action::Phones, x as f64); }
            let x = Rect::from_center_size(pos2(cx, r.bottom() - 27.0), vec2(if four { 150.0 } else { 132.0 }, 28.0));
            moving(ui, x, now - v.seen.moved[XFADER], &value(XFADER, v.seen.value(XFADER).unwrap_or(v.mix[XFADER].v)));
            if let Some(n) = fader(ui, x, v.mix[XFADER].v, false, self.who(v, v.mix[XFADER].peer), "x", 0.5, v.ghost[XFADER]) { self.send(Action::Mix(XFADER), n as f64); }
        });
    }

    fn library(&mut self, ui: &mut Ui, v: &View) {
        let full = ui.available_rect_before_wrap();
        ui.painter().rect_filled(full, 0.0, PANEL);
        if self.lib.is_none() {
            ui.scope_builder(UiBuilder::new().max_rect(full.shrink(18.0)), |ui| {
                ui.label(RichText::new("Set up your music library").font(bold(19.0)));
                ui.label(RichText::new(&self.lib_error).color(MUTED));
                ui.add_space(4.0);
                ui.label("A one-time step. SpectreDeck reads your tracks, cues and playlists from rekordbox or VirtualDJ — only reading, never changing them. rekordbox is found automatically; for VirtualDJ, paste the path to its database.xml (one per drive, e.g. E:\\VirtualDJ\\database.xml). Or just drop music files onto a deck to start without a library.");
                ui.horizontal(|ui| {
                    ui.add(TextEdit::singleline(&mut self.set.library).hint_text(library::default_db().display().to_string()).desired_width(430.0));
                    if library::needs_key() { ui.add(TextEdit::singleline(&mut self.set.library_key).password(true).hint_text("library key").desired_width(200.0)); }
                    if ui.button("Open library").clicked() { self.args.db = None; self.set.save(); self.open_library(); }
                });
            });
            return;
        }
        let tw = self.set.tree_width.round();
        let tree = Rect::from_min_size(full.min, vec2(tw, full.height()));
        ui.painter().rect_filled(tree, 0.0, Color32::from_rgb(0x15, 0x15, 0x15));
        let branches = self.branches();
        self.tree_sel = self.tree_sel.min(branches.len() - 1);
        let mut click = None;
        ui.scope_builder(UiBuilder::new().max_rect(tree.shrink2(vec2(0.0, 4.0))), |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let rh = 23.0;
            let mut sa = ScrollArea::vertical().id_salt("tree").auto_shrink(false);
            if std::mem::take(&mut self.tree_scroll) { sa = sa.vertical_scroll_offset(reveal(self.tree_sel, branches.len(), rh, self.scrolled[0])); }
            let out = sa.show_rows(ui, rh, branches.len(), |ui, range| for i in range {
                let b = &branches[i];
                let (r, resp) = ui.allocate_exact_size(vec2(tw, rh), Sense::click());
                let cur = i == self.tree_sel && self.in_tree;
                let open = !b.folder && b.id == self.open_list;
                if cur { ui.painter().rect_filled(r, 0.0, SELECT); } else if open { ui.painter().rect_filled(r, 0.0, HOVER); } else if resp.hovered() { ui.painter().rect_filled(r, 0.0, RAISED); }
                let x = r.left() + 10.0 + b.depth as f32 * 14.0;
                let y = r.center().y;
                let col = if b.smart { Color32::from_gray(0x5A) } else { INK };
                let p = ui.painter();
                if b.folder {
                    let t = if b.open { vec![pos2(x, y - 2.5), pos2(x + 8.0, y - 2.5), pos2(x + 4.0, y + 3.0)] } else { vec![pos2(x + 1.5, y - 4.0), pos2(x + 7.0, y), pos2(x + 1.5, y + 4.0)] };
                    p.add(Shape::convex_polygon(t, MUTED, Stroke::NONE));
                    p.rect_filled(Rect::from_min_size(pos2(x + 13.0, y - 5.5), vec2(6.0, 3.0)), 1.0, MUTED);
                    p.rect_filled(Rect::from_min_size(pos2(x + 13.0, y - 4.0), vec2(13.0, 9.5)), 1.0, MUTED);
                } else {
                    for k in 0..3 { p.line_segment([pos2(x + 13.0, y - 4.0 + k as f32 * 4.0), pos2(x + if k == 2 { 20.0 } else { 26.0 }, y - 4.0 + k as f32 * 4.0)], stroke(1.5, MUTED)); }
                }
                cell(ui, x + 33.0, y, r.right() - x - 40.0, &b.name, text(14.5), col);
                if resp.clicked() { click = Some(i); }
            });
            self.scrolled[0] = (out.state.offset.y, out.inner_rect.height());
        });
        let edge = ui.interact(Rect::from_min_max(pos2(tree.right() - 4.0, full.top()), pos2(tree.right() + 4.0, full.bottom())), ui.id().with("tree width"), Sense::click_and_drag()).on_hover_cursor(CursorIcon::ResizeHorizontal);
        let wide = edge.hovered() || edge.dragged();
        if let (true, Some(p)) = (edge.dragged(), edge.interact_pointer_pos()) { self.set.tree_width = (p.x - full.left()).clamp(TREE.0, TREE.1); }
        if edge.double_clicked() { self.set.tree_width = 240.0; }
        if edge.drag_stopped() || edge.double_clicked() { self.set.save(); }
        edge.on_hover_text("Drag to change the width of the playlists, double-click to reset");
        if wide { ui.painter().line_segment([tree.right_top(), tree.right_bottom()], stroke(2.0, INK)); }
        if let Some(i) = click { self.tree_sel = i; self.in_tree = true; self.enter(); }

        let area = Rect::from_min_max(pos2(tree.right() + 1.0, full.top()), full.max);
        ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
            let top = Rect::from_min_size(area.min, vec2(area.width(), 32.0));
            ui.scope_builder(UiBuilder::new().max_rect(top.shrink2(vec2(8.0, 4.0))), |ui| ui.horizontal(|ui| {
                let name = branches.iter().find(|b| !b.folder && b.id == self.open_list).map_or("Playlist", |b| &b.name);
                ui.label(RichText::new(name).font(bold(15.5)));
                ui.label(RichText::new(format!("{} {}", self.shown.len(), if self.shown.len() == 1 { "track" } else { "tracks" })).color(MUTED));
                let gone = self.rows.iter().filter(|r| self.files.gone(&r.path) == Some(Gone::Missing)).count();
                if gone > 0 { ui.label(RichText::new(if gone == 1 { "1 file missing".into() } else { format!("{gone} files missing") }).color(CUE)).on_hover_text("These tracks are marked with ! in the list.\nIs a USB stick or drive not connected? They come back by themselves once the files are there.\nMoved files: use rekordbox's Relocate, then open the playlist again."); }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(TextEdit::singleline(&mut self.search).hint_text("Search title or artist").desired_width(230.0)).changed() {
                        self.sel = 0; self.filter();
                        if self.search.trim().eq_ignore_ascii_case("acid") { for d in self.shown_decks { self.surprise(ui.ctx(), d, Egg::Acid); } }
                    }
                    let l = &v.seen.look;
                    let theirs = (!l.title.is_empty()).then(|| if l.artist.is_empty() { l.title.clone() } else { format!("{}, {}", l.title, l.artist) });
                    for d in [self.shown_decks[1], self.shown_decks[0]] { if ui.add_enabled(!self.shown.is_empty(), Button::new(format!("Load {}", d + 1))).on_hover_text(format!("Load the selected track to deck {}", d + 1)).clicked() { self.load(d); } }
                    if let Some(n) = self.node.preview.now() {
                        ui.add_space(10.0);
                        if ui.add(Button::new(RichText::new("Stop").color(Color32::BLACK)).fill(INK)).on_hover_text("Stop the preview").clicked() { self.node.preview.stop(); }
                        let g = short(ui, &format!("Preview: {}", n.title), text(14.5), INK, (ui.available_width() - 60.0).clamp(40.0, 300.0));
                        let (r, _) = ui.allocate_exact_size(vec2(g.size().x + 4.0, 20.0), Sense::hover());
                        ui.painter().galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, INK);
                    } else if let Some(t) = theirs {
                        ui.add_space(10.0);
                        let g = short(ui, &t, text(14.5), INK, (ui.available_width() - 110.0).min(360.0));
                        if g.size().x > 40.0 {
                            let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 86.0, 20.0), Sense::hover());
                            ui.painter().rect_filled(Rect::from_min_size(r.min + vec2(0.0, 2.0), vec2(4.0, 16.0)), 2.0, them());
                            label(ui, r.left_center() + vec2(10.0, 0.0), Align2::LEFT_CENTER, "Looking at", text(14.5), MUTED);
                            ui.painter().galley(pos2(r.left() + 78.0, r.center().y - g.size().y / 2.0), g, INK);
                            resp.on_hover_text("What the other DJ has selected in their browser");
                        }
                    }
                });
            }));
            let w = area.width();
            // Left edges: deck mark, preview, artwork, title, artist, BPM, key, time, and the number after the mark.
            let rh = 32.0;
            // What the crowd hears decides which keys fit: the master, or any loaded deck.
            let lead = pick(v.mix[LEADER].v, 8.0).min(DECKS - 1);
            let master_key = std::iter::once(lead).chain((0..DECKS).filter(|d| v.decks[*d].playing)).find_map(|d| v.tracks[d].as_ref().and_then(|t| Tone::read(&t.meta.key, v.decks[d].key as i32)));
            let x = self.set.cols.edges(w, rh - 2.0);
            let pw = x[2] - x[1] - 4.0;
            let head = Rect::from_min_size(pos2(area.left(), top.bottom()), vec2(w, 20.0));
            ui.painter().rect_filled(head, 0.0, Color32::from_rgb(0x26, 0x26, 0x26));
            for (i, name, c) in [(0, "#", Some(Column::List)), (1, "Preview", None), (3, "Track title", Some(Column::Title)), (4, "Artist", Some(Column::Artist)), (5, "BPM", Some(Column::Bpm)), (6, "Key", Some(Column::Key)), (7, "Time", Some(Column::Time))] {
                let r = Rect::from_min_max(pos2(area.left() + x[i] + if i == 0 { 22.0 } else { 0.0 }, head.top()), pos2(area.left() + x.get(i + 1).copied().unwrap_or(w), head.bottom()));
                let hov = c.map_or(false, |c| {
                    let resp = ui.interact(r, ui.id().with(name), Sense::click());
                    if resp.clicked() { self.sort = if self.sort.0 != c { (c, true) } else if self.sort.1 { (c, false) } else { (Column::List, true) }; self.filter(); }
                    resp.hovered()
                });
                let t = label(ui, r.left_center(), Align2::LEFT_CENTER, name, text(13.0), if hov { INK } else { MUTED });
                if c == Some(self.sort.0) { triangle(ui.painter(), pos2(t.right() + 9.0, head.center().y + if self.sort.1 { -3.0 } else { 3.0 }), 6.0, self.sort.1, INK); }
            }
            // Drag the lines between the headings to change the widths.
            for i in [2, 4, 5, 6, 7] {
                let line = pos2(area.left() + x[i] - 5.0, head.center().y);
                let resp = ui.interact(Rect::from_center_size(line, vec2(9.0, 20.0)), ui.id().with(("width", i)), Sense::click_and_drag()).on_hover_cursor(CursorIcon::ResizeHorizontal);
                let on = resp.hovered() || resp.dragged();
                ui.painter().line_segment([line - vec2(0.0, 7.0), line + vec2(0.0, 7.0)], stroke(if on { 2.0 } else { 1.0 }, if on { INK } else { Color32::from_gray(0x55) }));
                if resp.dragged() { self.set.cols.drag(i, resp.drag_delta().x, w, rh - 2.0); }
                if resp.double_clicked() { self.set.cols.reset(i); }
                if resp.drag_stopped() || resp.double_clicked() { self.set.save(); }
                resp.on_hover_text("Drag to change the width, double-click to reset");
            }
            let body = Rect::from_min_max(head.left_bottom(), area.max);
            let (mut load, mut listen) = (None, None);
            let playing = self.node.preview.now().map(|n| (n.id, self.node.preview.pos()));
            ui.scope_builder(UiBuilder::new().max_rect(body), |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let mut sa = ScrollArea::vertical().id_salt("rows").auto_shrink(false);
                if std::mem::take(&mut self.scroll_to) { sa = sa.vertical_scroll_offset(reveal(self.sel, self.shown.len(), rh, self.scrolled[1])); }
                let out = sa.show_rows(ui, rh, self.shown.len(), |ui, range| for i in range {
                    let row = self.rows[self.shown[i]].clone();
                    let (r, resp) = ui.allocate_exact_size(vec2(w, rh), Sense::click_and_drag());
                    if i != self.sel && master_key.zip(Tone::read(&row.key, 0)).map_or(false, |(a, b)| a.far(b) <= self.set.key_steps) { ui.painter().rect_filled(r, 0.0, Color32::from_rgb(0x14, 0x2C, 0x1A)); }
                    if i == self.sel { ui.painter().rect_filled(r, 0.0, if self.in_tree { HOVER } else { SELECT }); } else if resp.hovered() { ui.painter().rect_filled(r, 0.0, RAISED); }
                    ui.painter().line_segment([r.left_bottom(), r.right_bottom()], stroke(1.0, Color32::from_rgb(0x26, 0x26, 0x26)));
                    let cy = r.center().y;
                    let at = |i: usize| r.left() + x[i];
                    self.thumb(&row);
                    let gone = self.files.gone(&row.path);
                    let (wave, art) = self.thumbs.ready(&row.id).map_or((vec![], None), |t| (t.wave.clone(), t.art.clone()));
                    let pr = Rect::from_min_size(pos2(at(1), r.top() + 2.0), vec2(pw, rh - 4.0));
                    ui.painter().rect_filled(pr, 0.0, WELL);
                    // Dimmed, so the cues stand out.
                    let low = Rect::from_min_max(pos2(pr.left(), pr.top() + 14.0), pr.max);
                    half_wave(&ui.painter_at(low), low, &wave, 0.0);
                    ui.painter().rect_filled(low, 0.0, Color32::from_black_alpha(105));
                    // Cue points on the preview; on a deck, as they are there now.
                    let deck = (0..DECKS).find(|d| v.tracks[*d].as_ref().and_then(|t| self.row_of.get(&t.id)) == Some(&row.id));
                    let live = deck.and_then(|d| Some((d, v.tracks[d].as_ref()?))).map(|(d, t)| {
                        let mut m: Vec<library::Mark> = v.hot[d].iter().enumerate().filter_map(|(i, h)| h.map(|h| library::Mark { slot: Some(i), start: h.start, rgb: h.rgb, name: t.meta.cue_name(i, &h).into() })).collect();
                        m.extend(v.memory[d].iter().map(|x| library::Mark { slot: None, start: x.start, rgb: [255, 59, 48], name: x.name.clone() }));
                        m.sort_by(|a, b| a.start.total_cmp(&b.start));
                        m
                    });
                    if let Some(m) = live.as_ref().or(self.marks.get(&row.id)).filter(|m| !m.is_empty() && row.length > 0) {
                        let p = ui.painter_at(pr);
                        let at = |c: &library::Mark| pr.left() + (c.start / row.length as f64).clamp(0.0, 1.0) as f32 * (pr.width() - 2.0) + 1.0;
                        for c in m.iter().filter(|c| c.slot.is_none()) { triangle(&p, pos2(at(c), low.top() + 6.0), 6.0, false, MEMORY); }
                        let hot: Vec<&library::Mark> = m.iter().filter(|c| c.slot.is_some()).collect();
                        for (n, c) in hot.iter().enumerate() {
                            let col = Color32::from_rgb(c.rgb[0], c.rgb[1], c.rgb[2]);
                            p.rect_filled(Rect::from_min_max(pos2(at(c) - 1.0, pr.top()), pos2(at(c) + 1.0, pr.bottom())), 0.0, col);
                            // The name takes the room up to the next cue.
                            let left = at(c).min(pr.right() - 13.0) - 1.0;
                            let end = hot.get(n + 1).map_or(pr.right(), |c| at(c) - 2.0).max(left + 6.0).min(pr.right());
                            let q = p.with_clip_rect(Rect::from_min_max(pos2(left, pr.top()), pos2(end, pr.bottom())).intersect(p.clip_rect()));
                            let name = format!("{} {}", (b'A' + c.slot.unwrap_or(0) as u8) as char, c.name);
                            let g = short(ui, name.trim_end(), bold(12.5), ink_on(col), (end - left - 5.0).max(9.0));
                            q.rect_filled(Rect::from_min_size(pos2(left, pr.top()), vec2(g.size().x + 6.0, 14.0)), 0.0, col);
                            q.galley(pos2(left + 3.0, pr.top() + 7.0 - g.size().y / 2.0), g, ink_on(col));
                        }
                        if ui.rect_contains_pointer(pr) {
                            let list = m.iter().map(|c| format!("{}  {:02}:{:02}  {}", c.slot.map_or("Memory".into(), |i| ((b'A' + i as u8) as char).to_string()), (c.start.max(0.0) / 60.0) as u32, (c.start.max(0.0) % 60.0) as u32, c.name)).collect::<Vec<_>>().join("\n");
                            resp.clone().on_hover_text_at_pointer(list);
                        }
                    }
                    // Preview: click where you want to listen; the button plays from the start or stops.
                    if gone.is_none() {
                        let pre = ui.interact(pr, ui.id().with(("listen", &row.id)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                        let here = playing.as_ref().filter(|p| p.0 == row.id).map(|p| p.1);
                        let len = row.length.max(1) as f64;
                        let x_of = |t: f64| pr.left() + (t / len).clamp(0.0, 1.0) as f32 * pr.width();
                        if let Some(t) = here {
                            let x = x_of(t);
                            ui.painter().rect_filled(Rect::from_min_max(pr.min, pos2(x, pr.bottom())), 0.0, Color32::from_white_alpha(38));
                            ui.painter().rect_filled(Rect::from_center_size(pos2(x, pr.center().y), vec2(3.0, pr.height())), 0.0, INK);
                        }
                        let b = Rect::from_min_size(pos2(pr.left(), pr.top()), vec2(20.0, pr.height()));
                        let mouse = pre.hover_pos();
                        if here.is_some() || mouse.is_some() {
                            let on_b = mouse.map_or(false, |m| b.contains(m));
                            if let Some(m) = mouse.filter(|_| !on_b) { ui.painter().rect_filled(Rect::from_center_size(pos2(m.x, pr.center().y), vec2(1.0, pr.height())), 0.0, INK); }
                            ui.painter().rect_filled(b, 0.0, if on_b { INK } else { Color32::from_rgb(0x30, 0x30, 0x30) });
                            let c = if on_b { Color32::BLACK } else { INK };
                            if here.is_some() { ui.painter().rect_filled(Rect::from_center_size(b.center(), vec2(9.0, 9.0)), 0.0, c); }
                            else { let m = b.center(); ui.painter().add(Shape::convex_polygon(vec![m + vec2(-4.0, -6.0), m + vec2(6.0, 0.0), m + vec2(-4.0, 6.0)], c, Stroke::NONE)); }
                            if pre.clicked() { listen = Some((i, row.clone(), if on_b { here.is_none().then_some(0.0) } else { mouse.map(|m| ((m.x - pr.left()) / pr.width()) as f64 * len) })); }
                        }
                    }
                    self.art(ui, Rect::from_min_size(pos2(at(2), r.top() + 1.0), Vec2::splat(rh - 2.0)), art.as_ref());
                    if let Some(g) = gone {
                        // Dimmed, with the same sign as in rekordbox.
                        ui.painter().rect_filled(Rect::from_min_max(pos2(at(1), r.top()), pos2(at(3) - 4.0, r.bottom() - 1.0)), 0.0, Color32::from_black_alpha(150));
                        let c = pos2(at(2) + (rh - 2.0) / 2.0, cy);
                        ui.painter().circle_filled(c, 9.0, if g == Gone::Missing { CUE } else { MUTED });
                        label(ui, c, Align2::CENTER_CENTER, "!", bold(15.0), Color32::BLACK);
                        if ui.rect_contains_pointer(r) && !ui.rect_contains_pointer(pr) {
                            resp.clone().on_hover_text_at_pointer(match g { Gone::Missing => format!("File missing\n{}", if row.path.is_empty() { "No file is known for this track." } else { &row.path }), Gone::Streaming => "From a streaming service. SpectreDeck can only play files on this computer.".into() });
                        }
                    }
                    let (ink, muted) = if gone.is_some() { (Color32::from_gray(0x80), Color32::from_gray(0x66)) } else { (INK, MUTED) };
                    label(ui, pos2(at(1) - 8.0, cy), Align2::RIGHT_CENTER, self.shown[i] + 1, text(14.0), MUTED);
                    if let Some(d) = deck {
                        let b = Rect::from_center_size(pos2(at(0) + 8.0, cy), vec2(15.0, 17.0));
                        ui.painter().rect_filled(b, 1.0, if v.decks[d].playing { PLAY } else { MUTED });
                        label(ui, b.center(), Align2::CENTER_CENTER, d + 1, bold(13.0), Color32::BLACK);
                    }
                    cell(ui, at(3), cy, x[4] - x[3] - 12.0, &row.title, text(15.0), ink);
                    cell(ui, at(4), cy, x[5] - x[4] - 12.0, &row.artist, text(15.0), muted);
                    let bpm = tempo(&row);
                    if bpm > 0.0 { label(ui, pos2(at(5), cy), Align2::LEFT_CENTER, format!("{bpm:.2}"), text(15.0), ink); }
                    let name = keys::text(&row.key, self.set.keys, 0);
                    match master_key.zip(Tone::read(&row.key, 0)).map(|(a, b)| a.far(b)).filter(|n| *n <= self.set.key_steps) {
                        Some(n) => {
                            // The closer, the stronger: solid for the same key.
                            let c = Color32::from_rgb(0x4C, 0xE0, 0x6A);
                            let g = ui.painter().layout_no_wrap(name, bold(15.0), if n == 0 { Color32::BLACK } else { INK });
                            let b = Rect::from_min_size(pos2(at(6) - 6.0, cy - 10.0), vec2(g.size().x + 12.0, 20.0));
                            ui.painter().rect_filled(b, 4.0, c.gamma_multiply(match n { 0 => 1.0, 1 => 0.55, 2 => 0.32, _ => 0.2 }));
                            ui.painter().galley(pos2(at(6), cy - g.size().y / 2.0), g, INK);
                        }
                        None => { label(ui, pos2(at(6), cy), Align2::LEFT_CENTER, name, text(15.0), if master_key.is_some() && self.set.key_steps >= 0 { Color32::from_gray(0x92) } else { Color32::from_rgb(0x7F, 0xD6, 0x8A) }); }
                    }
                    label(ui, pos2(at(7), cy), Align2::LEFT_CENTER, format!("{:02}:{:02}", row.length / 60, row.length % 60), text(15.0), MUTED);
                    if resp.clicked() { self.sel = i; self.in_tree = false; }
                    if resp.drag_started_by(PointerButton::Primary) { self.sel = i; self.in_tree = false; self.drag = Some(row.clone()); }
                    if resp.double_clicked() { load = Some(i); }
                });
                self.scrolled[1] = (out.state.offset.y, out.inner_rect.height());
                if self.shown.is_empty() { label(ui, body.center_top() + vec2(0.0, 24.0), Align2::CENTER_CENTER, if self.search.is_empty() { "This playlist is empty." } else { "No track matches that search." }, text(14.5), MUTED); }
            });
            if let Some((i, row, from)) = listen {
                (self.sel, self.in_tree) = (i, false);
                match from { Some(t) => self.preview(&row, t), None => self.node.preview.stop() }
            }
            if let Some(i) = load { self.sel = i; let d = self.free_deck(v); self.load(d); }
        });
    }

    fn bar(&mut self, ui: &mut Ui, v: &View, st: &net::Status) {
        ui.horizontal(|ui| {
            ui.label(RichText::new(NAME).font(bold(18.0)));
            ui.label(RichText::new(VERSION).color(MUTED));
            ui.add_space(10.0);
            let used = v.decks[2].track != 0 || v.decks[3].track != 0;
            for (n, four) in [("2 decks", false), ("4 decks", true)] {
                if ui.add(Button::selectable(self.set.four_decks == four, n)).clicked() {
                    if !four && used { self.say("Decks 3 and 4 have tracks loaded, so they stay visible.".into()); } else { self.set.four_decks = four; self.set.save(); }
                }
            }
            if ui.add(Button::selectable(self.set.mixer, "Mixer")).clicked() { self.set.mixer = !self.set.mixer; self.set.save(); }
            if ui.add(Button::selectable(self.set.fx_bar, "FX")).on_hover_text("Show the effects").clicked() { self.set.fx_bar = !self.set.fx_bar; self.set.save(); }
            if ui.add(Button::selectable(self.wide, "Large browser")).on_hover_text("Also with VIEW on the controller").clicked() { self.wide = !self.wide; }
            ui.add_space(8.0);
            self.rec_button(ui);
            ui.add_space(14.0);
            let swatch = |ui: &mut Ui, c: Color32, s: &str| { let (r, _) = ui.allocate_exact_size(vec2(9.0, 16.0), Sense::hover()); ui.painter().rect_filled(r, 2.0, c); ui.label(RichText::new(s).font(bold(15.0))); };
            match st.phase {
                Phase::Off if self.joining => {
                    let e = ui.add(TextEdit::singleline(&mut self.code).hint_text("Paste the invite code").desired_width(330.0));
                    if self.code.is_empty() { e.request_focus(); }
                    let enter = e.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    if (ui.add_enabled(!self.code.trim().is_empty(), Button::new("Join session")).clicked() || enter) && !self.code.trim().is_empty() { let _ = self.node.net.send(net::Cmd::Join(self.code.clone())); self.joining = false; }
                    if ui.button("Cancel").clicked() { self.joining = false; }
                }
                Phase::Off => {
                    if ui.add(Button::new(RichText::new("Start a session").color(ink_on(me()))).fill(me())).clicked() { let _ = self.node.net.send(net::Cmd::Host); }
                    if ui.button("Join a session").clicked() { self.joining = true; self.code.clear(); }
                }
                Phase::Opening => { ui.spinner(); ui.label("Opening your session…"); }
                Phase::Waiting => {
                    ui.label("Send this invite code to the other DJ:");
                    let mut s = st.invite.clone();
                    ui.add(TextEdit::singleline(&mut s).desired_width(210.0));
                    let done = self.copied.map_or(false, |t| t.elapsed() < Duration::from_secs(2));
                    if ui.add(Button::new(RichText::new(if done { "Copied" } else { "Copy code" }).color(ink_on(me()))).fill(me())).clicked() { ui.ctx().copy_text(st.invite.clone()); self.copied = Some(Instant::now()); }
                    if ui.button("Close session").clicked() { let _ = self.node.net.send(net::Cmd::Leave); }
                }
                Phase::Joining => { ui.spinner(); ui.label("Joining. If this is a new connection it can take a few seconds…"); if ui.button("Cancel").clicked() { let _ = self.node.net.send(net::Cmd::Leave); } }
                Phase::Live => {
                    swatch(ui, me(), "You");
                    ui.add_space(6.0);
                    swatch(ui, them(), &st.partner);
                    self.doing(ui, v);
                    ui.add_space(6.0);
                    ui.label(RichText::new(format!("{:.0} ms away, {}", st.rtt_ms / 2.0, if st.direct { "direct" } else { "through a relay" })).color(MUTED))
                        .on_hover_text("How long your moves take to reach the other DJ. Your own decks react at once.");
                    if ui.button("Leave").clicked() { let _ = self.node.net.send(net::Cmd::Leave); }
                }
            }
            if self.example.is_some() && st.phase != Phase::Live { ui.add_space(14.0); swatch(ui, them(), "Example"); self.doing(ui, v); }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Preferences").clicked() { self.show_settings = !self.show_settings; if self.show_settings { self.devices = audio::devices(); } }
                let a = self.node.audio.lock().clone();
                let ctl = self.node.midi.lock().names.clone();
                // The DJ controller first, should there be other MIDI devices.
                let dj = ctl.iter().find(|n| ["DDJ", "XDJ", "OPUS", "OMNIS"].iter().any(|w| n.to_uppercase().contains(w))).or(ctl.first());
                ui.label(RichText::new(dj.cloned().unwrap_or("No controller".into())).color(MUTED)).on_hover_text(ctl.join("\n"));
                ui.add_space(8.0);
                match &a.error {
                    Some(e) => {
                        self.mute = true;
                        if ui.button("Try again").on_hover_text("Happens by itself when the device is connected").clicked() { let _ = self.node.cmd.send(Cmd::Audio(self.set.audio.clone())); }
                        ui.add(Label::new(RichText::new(e).color(CUE)).truncate()).on_hover_text(e);
                    }
                    None => { if self.mute && a.block_s > 0.0 && a.text != "Starting sound…" { self.mute = false; self.say(format!("The sound is on again: {}.", a.text)); } ui.label(RichText::new(if a.latency_ms > 0.0 { format!("Sound delay {:.1} ms", a.latency_ms) } else { a.text.clone() }).color(MUTED)).on_hover_text(format!("{}\nInterruptions: {}", a.text, self.node.meters.dropouts.load(std::sync::atomic::Ordering::Relaxed))); }
                }
            });
        });
    }

    /// What the other DJ is doing right now; the last few things on hover.
    fn doing(&self, ui: &mut Ui, v: &View) {
        let now = self.node.clock.session();
        let (r, resp) = ui.allocate_exact_size(vec2(300.0, 20.0), Sense::hover());
        let mut x = r.left();
        for l in v.seen.last.iter().filter(|l| now - l.t < partner::NOW).take(3) {
            let a = (partner::NOW - (now - l.t)).clamp(0.25, 1.0) as f32;
            let g = short(ui, &l.text(), text(14.5), INK.gamma_multiply(a), r.right() - x);
            let w = g.size().x;
            // Cut short only if there is nothing else to show.
            if g.elided && x > r.left() { break; }
            ui.painter().galley(pos2(x, r.center().y - g.size().y / 2.0), g, INK);
            x += w + 14.0;
            if x > r.right() - 50.0 { break; }
        }
        if v.seen.last.is_empty() { return; }
        resp.on_hover_ui(|ui| for l in &v.seen.last {
            ui.horizontal(|ui| { ui.label(l.text()); ui.label(RichText::new(match now - l.t { a if a < 1.5 => "now".into(), a if a < 60.0 => format!("{a:.0} s ago"), a => format!("{:.0} min ago", a / 60.0) }).color(MUTED)); });
        });
    }

    fn settings(&mut self, ctx: &Context) {
        let mut open = self.show_settings;
        // The wheels turn nothing while they are measured, so that must end with the page.
        if !open || self.tab != 1 { let mut m = self.node.midi.lock(); if m.counting.is_some() { m.counting = None; } }
        let (mut save, mut close, mut reopen) = (false, false, false);
        Window::new(RichText::new("Preferences").font(bold(16.0))).open(&mut open).collapsible(false).resizable(false).default_pos(pos2(ctx.content_rect().center().x - 330.0, 90.0)).show(ctx, |ui| {
            ui.set_width(660.0);
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(118.0);
                    ui.set_min_height(330.0);
                    for (i, n) in [(0, "Audio"), (1, "Controller"), (2, "Deck"), (6, "Analysis"), (3, "View"), (4, "General"), (5, "Recording")] {
                        if ui.add_sized([118.0, 27.0], Button::selectable(self.tab == i, n)).clicked() { self.tab = i; }
                    }
                });
                ui.separator();
                Grid2::new(("prefs", self.tab)).num_columns(2).min_col_width(110.0).spacing([16.0, 11.0]).show(ui, |ui| match self.tab {
                    0 => {
                ui.label("Sound device");
                let mut a = self.set.audio.clone();
                let cur = self.devices.iter().find(|d| d.0 == a.device).map_or("Windows default".to_string(), |d| d.1.clone());
                ComboBox::from_id_salt("dev").selected_text(cur).width(330.0).show_ui(ui, |ui| {
                    ui.selectable_value(&mut a.device, String::new(), "Windows default");
                    for (id, n) in &self.devices { ui.selectable_value(&mut a.device, id.clone(), n); }
                });
                ui.end_row();
                ui.label("");
                if a.device.starts_with("asio:") {
                    #[cfg(windows)]
                    if ui.button("Open the driver's own settings").clicked() { crate::asio::show_panel(); }
                } else { ui.checkbox(&mut a.exclusive, "Exclusive mode (lowest delay, other apps go silent)"); }
                ui.end_row();
                ui.label("Buffer");
                ui.horizontal(|ui| for ms in [1.5f32, 3.0, 5.0, 10.0] { ui.selectable_value(&mut a.ms, ms, format!("{ms} ms")); });
                ui.end_row();
                let i = self.node.audio.lock().clone();
                ui.label("");
                ui.vertical(|ui| {
                    ui.label(RichText::new(i.error.clone().unwrap_or(if i.latency_ms > 0.0 { format!("{}, {:.1} ms delay", i.text, i.latency_ms) } else { i.text.clone() })).color(MUTED));
                    if i.error.is_none() && i.block_s > 0.0 { ui.label(RichText::new(if i.headphones { "Headphone output found" } else { "This device has no separate headphone output" }).color(if i.headphones { PLAY } else { CUE })); }
                    if a.device.starts_with("asio:") && i.outs.len() > 2 {
                        // Which of the driver's outputs is which. Found by name, but some drivers have none.
                        let pair = |c: i32| i.outs.get(c as usize).map_or("None".into(), |n| format!("{}/{}  {}", c + 1, c + 2, n.to_lowercase()));
                        for (what, id, now, to) in [("Master", "asio main", i.pair.0, &mut a.main), ("Headphones", "asio phones", i.pair.1, &mut a.phones)] {
                            ui.horizontal(|ui| {
                                ui.add_sized([84.0, 20.0], Label::new(what));
                                ComboBox::from_id_salt(id).selected_text(pair(now)).width(240.0).show_ui(ui, |ui| {
                                    ui.selectable_value(to, -1, "Find automatically");
                                    for c in (0..i.outs.len() as i32 - 1).step_by(2) { ui.selectable_value(to, c, pair(c)); }
                                });
                            });
                        }
                    }
                    let gaps = self.node.meters.dropouts.load(std::sync::atomic::Ordering::Relaxed);
                    let load = self.node.meters.load.load(std::sync::atomic::Ordering::Relaxed) as f32 / 10.0;
                    ui.label(RichText::new(format!("Interruptions: {gaps}, processor time used for sound: {load:.0}%")).color(MUTED));
                    ui.label(RichText::new("Lower is faster. Raise the buffer if you hear crackling.").color(MUTED));
                    if ui.button("Copy report").on_hover_text("Copies your sound settings, how the decks line up, and what happened since the start, to send to someone who can help. No track names.").clicked() { let v = self.node.view.lock().clone(); let t = self.report(&v); ui.ctx().copy_text(t); self.say("The report is copied. Paste it into a message.".into()); }
                });
                ui.end_row();
                ui.label("PC master out");
                ui.vertical(|ui| {
                    let name = |id: &str| if id.is_empty() { "Off".to_string() } else if id == "default" { "Windows default".into() } else { self.devices.iter().find(|d| d.0 == id).map_or("Not connected".into(), |d| d.1.clone()) };
                    ComboBox::from_id_salt("second").selected_text(name(&a.second)).width(330.0).show_ui(ui, |ui| {
                        for id in ["", "default"] { ui.selectable_value(&mut a.second, id.into(), name(id)); }
                        for (id, n) in self.devices.iter().filter(|d| !d.0.starts_with("asio:")) { ui.selectable_value(&mut a.second, id.clone(), n); }
                    });
                    let s = self.node.second.lock().clone();
                    ui.label(RichText::new(if a.second.is_empty() || s.is_empty() { "Plays the master on a second device too, such as your PC speakers.".into() } else { s }).color(MUTED));
                });
                ui.end_row();
                if a != self.set.audio { self.set.audio = a.clone(); let _ = self.node.cmd.send(Cmd::Audio(a)); save = true; }
                    }
                    1 => {
                ui.label("Controller");
                let midi = self.node.midi.clone();
                let mut m = midi.lock();
                ui.label(if m.names.is_empty() { "None found. Plug it in, and close rekordbox if it is open.".to_string() } else { m.names.join(", ") });
                ui.end_row();
                if !m.names.is_empty() {
                    ui.label("");
                    ui.vertical(|ui| for n in &m.names {
                        ui.label(RichText::new(match midi::codes(n) {
                            midi::Codes::Official => format!("{n}: button codes from the official list in your rekordbox"),
                            midi::Codes::Own => format!("{n}: built-in button codes"),
                            midi::Codes::None => format!("{n}: does nothing until you assign its controls below"),
                            midi::Codes::Guess => format!("{n}: built-in button codes. More buttons may work with rekordbox 6 or 7 installed"),
                        }).color(MUTED));
                    });
                    ui.end_row();
                }
                ui.label("");
                ui.horizontal(|ui| {
                    if ui.add_enabled(!m.names.is_empty(), Button::new("Test pad lights")).on_hover_text("Lights the hot cue pads for ten seconds: red, orange, yellow, green / cyan, blue, purple, white").clicked() { m.test = Some(Instant::now() + Duration::from_secs(10)); m.relight(); }
                    ui.label(RichText::new(if m.lit.is_empty() && !m.names.is_empty() { "Lights: this controller took no connection".into() } else { m.log.iter().rev().take(4).rev().cloned().collect::<Vec<_>>().join("   ") }).color(MUTED)).on_hover_text("The last messages from your controller");
                });
                ui.end_row();
                ui.label("Jog wheel displays");
                ui.vertical(|ui| {
                    if ui.checkbox(&mut self.set.jog_waves, "Show the waveform (DDJ-FLX10)").changed() { self.node.screens.want.store(self.set.jog_waves, std::sync::atomic::Ordering::Relaxed); save = true; }
                    if self.set.jog_waves {
                        use std::sync::atomic::Ordering::Relaxed;
                        if ui.checkbox(&mut self.set.jog_rb, "Like in rekordbox").on_hover_text("Tempo range, loop, MT and key as rekordbox shows them. If the displays stay blank, switch this off; if that does not help, turn the controller off and on.").changed() { self.node.screens.rekordbox.store(self.set.jog_rb, Relaxed); save = true; }
                    }
                    ui.label(RichText::new(self.node.screens.text.lock().clone()).color(MUTED));
                });
                ui.end_row();
                ui.label("XDJ or CDJ player");
                ui.vertical(|ui| {
                    use std::sync::atomic::Ordering::Relaxed;
                    for n in m.names.clone().into_iter().filter(|n| midi::is_player(n)) {
                        ui.horizontal(|ui| {
                            ui.label(format!("{n} plays deck"));
                            let mut d = m.decks.get(&n).copied().unwrap_or(midi::BY_CHANNEL);
                            let was = d;
                            for i in 0..DECKS { ui.selectable_value(&mut d, i, format!(" {} ", i + 1)); }
                            ui.selectable_value(&mut d, midi::BY_CHANNEL, "as its MIDI channel says");
                            if d != was { m.decks.insert(n, d); }
                        });
                    }
                    if ui.checkbox(&mut self.set.player_hid, "Finer wheel and tempo slider (HID)").on_hover_text("Reads the exact wheel position and 2000 tempo steps, besides the player's USB MIDI. SpectreDeck only listens and sends nothing to the player.").changed() { self.node.players.want.store(self.set.player_hid, Relaxed); crate::log::note(format!("Player over HID: {}", self.set.player_hid)); save = true; }
                    if self.set.player_hid {
                        ui.add(Label::new(RichText::new(self.node.players.text.lock().clone()).color(MUTED)).wrap());
                    }
                });
                ui.end_row();
                ui.label("Outer jog ring");
                if ui.add(Slider::new(&mut self.set.ring, 0.25..=4.0).logarithmic(true).suffix("×")).on_hover_text("How strongly turning the side of the wheel speeds up or slows down").changed() { let _ = self.node.cmd.send(Cmd::Ring(self.set.ring)); save = true; }
                ui.end_row();
                ui.label("Wheel size");
                ui.vertical(|ui| {
                    match m.counting.clone() {
                        None => if ui.add_enabled(!m.names.is_empty() || self.set.player_hid, Button::new("Measure")).on_hover_text("If scratching or turning the wheel moves the track too far or not far enough").clicked() { m.counting = Some(Default::default()); },
                        Some((port, n)) => {
                            ui.label(RichText::new("Put a finger on the edge of one wheel and turn it 5 full turns in one direction. The decks stand still meanwhile.").color(CUE));
                            ui.horizontal(|ui| {
                                let per = (n.abs() / 5.0).round();
                                if ui.add_enabled(per >= 50.0, Button::new("Done, 5 turns")).clicked() { crate::log::note(format!("Wheel of {port} measured: {per} steps per turn")); m.turns.insert(port, per); m.counting = None; m.mark_changed(); }
                                if ui.button("Cancel").clicked() { m.counting = None; }
                                ui.label(RichText::new(format!("{} steps so far", n.abs())).color(MUTED));
                            });
                        }
                    }
                    if m.counting.is_none() { for (p, n) in m.turns.clone() {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("{p}: {n} steps per turn, measured")).color(MUTED));
                            if ui.button("Use the usual size").clicked() { m.turns.remove(&p); m.mark_changed(); }
                        });
                    } }
                });
                ui.end_row();
                ui.label("Assign a control");
                let all = learnable();
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ComboBox::from_id_salt("learn").selected_text(&all[self.learn].0).width(200.0).height(300.0).show_ui(ui, |ui| for (i, (n, _)) in all.iter().enumerate() { ui.selectable_value(&mut self.learn, i, n); });
                        if m.learn.is_some() { if ui.button("Cancel").clicked() { m.learn = None; } } else if ui.add_enabled(!m.names.is_empty(), Button::new("Assign")).clicked() { m.last.clear(); m.learn = Some(all[self.learn].1); }
                    });
                    if m.learn.is_some() { ui.label(RichText::new(if m.last.is_empty() { "Now press or move it on your controller…".to_string() } else { format!("Heard {}. Keep moving it…", m.last) }).color(CUE)); }
                    if !m.custom.is_empty() {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("{} of your own assignments", m.custom.len())).color(MUTED));
                            if ui.button("Remove them").clicked() { m.custom.clear(); m.mark_changed(); }
                        });
                    }
                });
                ui.end_row();
                ui.label("From rekordbox");
                ui.vertical(|ui| {
                    if ui.checkbox(&mut self.set.rb_midi, "Use the MIDI assignments I changed there").changed() { m.rb_on = self.set.rb_midi; m.mark_changed(); save = true; }
                    if self.set.rb_midi {
                        if m.rb.is_empty() { ui.label(RichText::new("None found for the connected controllers.").color(MUTED)); }
                        for (port, _, i) in &m.rb {
                            let n = i.used();
                            ui.label(RichText::new(format!("{port}: {n} {} in use", if n == 1 { "assignment" } else { "assignments" })).color(MUTED));
                            if !i.unknown.is_empty() { ui.label(RichText::new(format!("Not available here: {}", i.unknown.join(", "))).color(MUTED)); }
                        }
                    }
                });
                ui.end_row();
                if m.decks != self.set.player_decks { self.set.player_decks = m.decks.clone(); save = true; }
                if m.turns != self.set.turns { self.set.turns = m.turns.clone(); save = true; }
                if m.custom != self.set.controls { self.set.controls = m.custom.clone(); save = true; }
                    }
                    2 => {
                ui.label("Hot cues");
                ui.vertical(|ui| {
                    ui.label("When the deck is paused, a hot cue");
                    let mut g = self.set.gate;
                    ui.radio_value(&mut g, true, "plays while you hold the pad (gate)");
                    ui.radio_value(&mut g, false, "starts the deck and keeps playing");
                    if g != self.set.gate { self.set.gate = g; let _ = self.node.cmd.send(Cmd::Gate(g)); save = true; }
                });
                ui.end_row();
                ui.label("Memory cues");
                if ui.checkbox(&mut self.set.mem_lock, "Don't call them while the deck plays").on_hover_text("Like rekordbox's Memory Cue Call Lock: calling one stops the deck, so a stray press can't do that during a set.").changed() { let _ = self.node.cmd.send(Cmd::MemLock(self.set.mem_lock)); save = true; }
                ui.end_row();
                ui.label("4 BEAT button");
                ui.horizontal(|ui| {
                    for b in [1.0f32, 2.0, 4.0, 8.0, 16.0, 32.0] { if ui.selectable_value(&mut self.set.loop_beats, b, format!("{b}")).clicked() { let _ = self.node.cmd.send(Cmd::AutoLoop(b)); save = true; } }
                    ui.label(RichText::new("beats").color(MUTED));
                }).response.on_hover_text("Length of the loop that the 4 BEAT/EXIT button on the controller starts");
                ui.end_row();
                ui.label("Each deck");
                ui.label(RichText::new("Quantize (Q) and Master Tempo (MT) are on the decks. SpectreDeck remembers them.").color(MUTED));
                ui.end_row();
                    }
                    3 => {
                ui.label("Interface size");
                ui.vertical(|ui| {
                    ui.set_width(390.0);
                    let most = (Self::most_zoom(ui.ctx()).max(1.0) * 100.0).floor();
                    let mut z = (self.zooming.unwrap_or(self.set.ui_zoom) * 100.0).round().min(most);
                    ui.spacing_mut().slider_width = 230.0;
                    let r = ui.horizontal(|ui| {
                        let r = ui.add(Slider::new(&mut z, UI_ZOOM.0 * 100.0..=most).integer().suffix(" %"));
                        if ui.button("Reset").clicked() { self.set.ui_zoom = 1.0; save = true; }
                        r
                    }).inner;
                    // The slider would run away from under the mouse, so it counts when let go.
                    if r.dragged() { self.zooming = Some(z / 100.0); }
                    else if self.zooming.take().is_some() || r.changed() { self.set.ui_zoom = z / 100.0; save = true; }
                    ui.label(RichText::new(format!("Also Ctrl with + and −, and Ctrl 0 to reset. This window has room for up to {most:.0} %.")).color(MUTED));
                    ui.label(RichText::new("Drag the lower edge of the big waveforms, or the line beside the playlists, to give one part more room.").color(MUTED));
                });
                ui.end_row();
                ui.label("Small waveform");
                ui.horizontal(|ui| for (n, h) in [("Half", true), ("Full", false)] { if ui.selectable_value(&mut self.set.half_wave, h, n).clicked() { save = true; } });
                ui.end_row();
                ui.label("Decks");
                ui.horizontal(|ui| for (n, h) in [("2 decks", false), ("4 decks", true)] { if ui.selectable_value(&mut self.set.four_decks, h, n).clicked() { save = true; } });
                ui.end_row();
                ui.label("Key display");
                ui.horizontal(|ui| for (n, k) in [("As in rekordbox", Style::Library), ("Camelot (8A)", Style::Camelot), ("Musical (Am)", Style::Musical)] {
                    if ui.selectable_value(&mut self.set.keys, k, n).clicked() { let mut m = self.node.midi.lock(); m.camelot = k != Style::Musical; m.relight(); save = true; }
                });
                ui.end_row();
                ui.label("Matching keys");
                ui.vertical(|ui| {
                    ui.horizontal(|ui| for (n, k) in [("Off", -1), ("Same key", 0), ("1 step", 1), ("2 steps", 2), ("3 steps", 3)] { if ui.selectable_value(&mut self.set.key_steps, k, n).clicked() { save = true; } });
                    let near: Vec<String> = [(7, true), (9, true), (8, false), (6, true), (10, true), (7, false), (9, false), (5, true), (11, true), (6, false), (10, false)].into_iter().map(|(n, minor)| Tone { n, minor }).filter(|x| x.far(Tone { n: 8, minor: true }) <= self.set.key_steps).map(|x| keys::text(&x.camelot(), if self.set.keys == Style::Musical { Style::Musical } else { Style::Camelot }, 0)).collect();
                    let me = keys::text("8A", if self.set.keys == Style::Musical { Style::Musical } else { Style::Camelot }, 0);
                    ui.label(RichText::new(match self.set.key_steps { -1 => "No tracks are marked in the browser.".into(), 0 => format!("Marks tracks in the master's own key: {me} with {me}."), _ => format!("Marks tracks that go with the master. {me} with {}.", near.join(", ")) }).color(MUTED));
                });
                ui.end_row();
                ui.label("Mixer");
                if ui.checkbox(&mut self.set.mixer, "Show the mixer").changed() { save = true; }
                ui.end_row();
                    }
                    6 => {
                ui.label("Tempo");
                ui.vertical(|ui| {
                    ui.set_width(390.0);
                    let mut new = false;
                    new |= ui.radio_value(&mut self.set.steady, true, "Steady: one BPM for the whole track").changed();
                    new |= ui.radio_value(&mut self.set.steady, false, "Dynamic: the BPM may change, if the library says so").changed();
                    if new { crate::analysis::STEADY.store(self.set.steady, std::sync::atomic::Ordering::Relaxed); save = true; reopen = true; }
                    ui.add_space(4.0);
                    ui.add(Label::new(RichText::new("Steady suits nearly all club music. rekordbox and VirtualDJ can analyse a track so that its BPM changes from beat to beat; SpectreDeck then measures one BPM itself. Choose Dynamic for music played by hand, such as old disco and funk.").color(MUTED)).wrap());
                    ui.add_space(4.0);
                    ui.add(Label::new(RichText::new("Counts for tracks you load from now on. In a session, the setting of the DJ who loads the track counts for both.").color(MUTED)).wrap());
                });
                ui.end_row();
                ui.label("Long tracks");
                ui.vertical(|ui| {
                    ui.set_width(390.0);
                    ui.label("Don't analyse tracks longer than");
                    ui.horizontal(|ui| for (n, m) in [("10 min", 10), ("15", 15), ("20", 20), ("30", 30), ("60", 60), ("No limit", 0)] {
                        if ui.selectable_value(&mut self.set.measure_max, m, n).changed() { crate::analysis::LIMIT.store(m, std::sync::atomic::Ordering::Relaxed); save = true; reopen = true; }
                    });
                    ui.add(Label::new(RichText::new("For recorded sets. They still play, with their waveform on the deck, but get no BPM and no beat grid from SpectreDeck. What your library knows about them is used, and TAP under GRID works.").color(MUTED)).wrap());
                });
                ui.end_row();
                    }
                    5 => {
                ui.label("Begin");
                ui.vertical(|ui| {
                    if ui.radio_value(&mut self.set.rec_wait, true, "when a track has played for 10 seconds").changed() { save = true; }
                    if ui.radio_value(&mut self.set.rec_wait, false, "at once").changed() { save = true; }
                    ui.label(RichText::new("The 10 seconds are part of the recording. Short sound checks are not kept.").color(MUTED));
                });
                ui.end_row();
                ui.label("End");
                ui.vertical(|ui| {
                    ui.horizontal(|ui| for (s, n) in [(30, "after 30 s of silence"), (60, "1 min"), (120, "2 min"), (0, "only by hand")] { if ui.selectable_value(&mut self.set.rec_stop, s, n).changed() { save = true; } });
                    ui.label(RichText::new("Silence at the end is cut off.").color(MUTED));
                });
                ui.end_row();
                ui.label("Folder");
                ui.vertical(|ui| {
                    let usual = crate::record::folder().display().to_string();
                    let e = ui.add(TextEdit::singleline(&mut self.set.rec_dir).hint_text(usual).desired_width(330.0));
                    if e.lost_focus() { save = true; }
                    #[cfg(windows)]
                    if ui.button("Open folder").clicked() { let d = self.rec_dir(); let _ = std::fs::create_dir_all(&d); let _ = std::process::Command::new("explorer").arg(d).spawn(); }
                });
                ui.end_row();
                ui.label("Format");
                ui.label("FLAC, 16 bit, at the rate of your sound device. The MASTER LEVEL knob does not change the recording.");
                ui.end_row();
                    }
                    _ => {
                ui.label("Your DJ name");
                if ui.text_edit_singleline(&mut self.set.name).changed() { *self.node.name.lock() = self.set.name.clone(); save = true; }
                ui.end_row();
                ui.label("Your colour");
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    for c in PALETTE {
                        let (r, resp) = ui.allocate_exact_size(vec2(24.0, 22.0), Sense::click());
                        ui.painter().rect_filled(r.shrink(2.0), 2.0, Color32::from_rgb(c[0], c[1], c[2]));
                        if c == self.set.color {
                            ui.painter().rect_filled(r.expand(1.0), 4.0, INK);
                            ui.painter().rect_filled(r.shrink(2.0), 2.0, Color32::from_rgb(c[0], c[1], c[2]));
                            let m = r.center();
                            ui.painter().add(Shape::line(vec![m + vec2(-5.0, 0.0), m + vec2(-1.5, 4.0), m + vec2(6.0, -4.5)], stroke(3.0, Color32::BLACK)));
                        } else if resp.hovered() || resp.has_focus() { ui.painter().rect_stroke(r, 3.0, stroke(2.0, MUTED), StrokeKind::Inside); }
                        if resp.clicked() { self.set.color = c; save = true; }
                    }
                    ui.add_space(6.0);
                    if ui.color_edit_button_srgb(&mut self.set.color).on_hover_text("Any other colour").changed() { self.unsaved = Some(Instant::now()); }
                });
                ui.end_row();
                ui.label("");
                {
                    // A small scene that keeps playing: this is you, on the other screen.
                    let (r, _) = ui.allocate_exact_size(vec2(430.0, 92.0), Sense::hover());
                    let [c, _] = pair(self.set.color, [0; 3]);
                    let c = Color32::from_rgb(c[0], c[1], c[2]);
                    let t = ui.input(|i| i.time);
                    let p = ui.painter_at(r);
                    p.rect_filled(r, 3.0, WELL);
                    p.rect_stroke(r, 3.0, stroke(4.0, c), StrokeKind::Inside);
                    let k = t.rem_euclid(3.0);
                    let name: String = self.set.name.chars().take(14).collect();
                    tag(&p, r.left() + 16.0, r.top() + 34.0, &format!("{name}: {}", if (t / 3.0) as i64 % 2 == 0 { "nudge faster" } else { "nudge slower" }), 23.0, c, strength(k), 260.0);
                    p.text(r.left_bottom() + vec2(16.0, -10.0), Align2::LEFT_BOTTOM, "How your partner sees you", text(13.5), MUTED);
                    let m = pos2(r.right() - 60.0, r.center().y);
                    p.circle_filled(m, 40.0, PANEL);
                    p.circle_stroke(m, 39.0, stroke(2.0, HOVER));
                    if k < 2.0 { arrows(&p, m, 30.0, if (t / 3.0) as i64 % 2 == 0 { 1.0 } else { -1.0 }, k as f32, c, strength(k)); }
                }
                ui.end_row();
                ui.label("Your partner");
                ui.vertical(|ui| {
                    if ui.checkbox(&mut self.set.share, "Show them what I browse and listen to").changed() { save = true; }
                    if ui.button("Show an example of a partner at work").on_hover_text("Shows how their moves appear on your screen. Your sound does not change.").clicked() { self.example = Some(Instant::now()); close = true; }
                });
                ui.end_row();
                ui.label("Connection");
                if ui.checkbox(&mut self.set.upnp, "Let the router open a port by itself (UPnP)").on_hover_text("Gives you a direct connection more often. The router closes the port again after the session. Counts from the next session on.").changed() { self.node.upnp.store(self.set.upnp, std::sync::atomic::Ordering::Relaxed); save = true; }
                ui.end_row();
                ui.label("Something wrong?");
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        if ui.button("Copy report").clicked() { let v = self.node.view.lock().clone(); let t = self.report(&v); ui.ctx().copy_text(t); self.say("The report is copied. Paste it into a message.".into()); }
                        if let Some(d) = crate::log::folder() { if ui.button("Open log folder").clicked() { crate::log::flush(); show_folder(&d); } }
                    });
                    ui.label(RichText::new("Sound device, controller messages and errors. No track names.").color(MUTED));
                });
                ui.end_row();
                ui.label("Surprises");
                if ui.checkbox(&mut self.set.eggs, "Easter eggs").changed() { save = true; }
                ui.end_row();
                ui.label("Music library").on_hover_text("Your rekordbox master.db or VirtualDJ database.xml. rekordbox is found automatically; for VirtualDJ, paste the path to its database.xml (one per drive, e.g. E:\\VirtualDJ\\database.xml).");
                ui.horizontal(|ui| {
                    ui.add(TextEdit::singleline(&mut self.set.library).hint_text("rekordbox found automatically").desired_width(250.0));
                    if ui.button("Open").clicked() { self.args.db = None; save = true; self.open_library(); }
                });
                ui.end_row();
                    }
                });
            });
        });
        self.show_settings = open && !close;
        if save { self.set.save(); }
        // The list shows the tempos that the decks will.
        if reopen && self.lib.is_some() { self.thumbs.forget(); self.open_library(); self.resume(); }
    }

    fn test_hooks(&mut self, v: &View, st: &net::Status) {
        if let Some(p) = &self.args.host_file { if !st.invite.is_empty() { let _ = std::fs::write(p, &st.invite); self.args.host_file = None; } }
        if let Some(p) = &self.args.join_file { if let Ok(c) = std::fs::read_to_string(p) { if !c.is_empty() { let _ = self.node.net.send(net::Cmd::Join(c)); self.args.join_file = None; } } }
        if self.args.play && (0..DECKS).all(|d| self.args.load[d].is_none() && self.args.rows[d].is_none() || v.tracks[d].is_some()) {
            self.args.play = false;
            for d in 0..DECKS { if v.tracks[d].is_some() { self.send(Action::Mix(mix_id(d, Param::Fader)), 0.85); } }
            for a in [Action::HotCue(0, 0), Action::Play(0), Action::Sync(1), Action::Play(1), Action::HotCue(1, 2)] { self.act(a); }
            for d in 2..DECKS { if v.tracks[d].is_some() { for a in [Action::Sync(d), Action::Play(d)] { self.act(a); } } }
            if self.args.knobs {
                // Someone moved these on screen; the hardware still stands elsewhere.
                for (id, v, hw) in [(XFADER, 0.75, 0.2), (mix_id(0, Param::Fader), 0.9, 0.3), (mix_id(0, Param::Filter), 0.7, 0.25), (mix_id(1, Param::Low), 0.1, 0.6)] {
                    let _ = self.node.input.send(Input::Act(Action::Mix(id), v));
                    let _ = self.node.input.send(Input::Hw(Action::Mix(id), hw));
                }
                let _ = self.node.input.send(Input::Hw(Action::Tempo(1), -0.6));
            }
        }
    }
}
use egui::Grid as Grid2;

pub fn run(args: Args) -> eframe::Result {
    if let Some(d) = settings_path().and_then(|p| Some(p.parent()?.join("logs"))) { crate::log::start(d); }
    crate::log::note(format!("{NAME} {VERSION}, {} {}, {} processors", std::env::consts::OS, std::env::consts::ARCH, std::thread::available_parallelism().map_or(0, |n| n.get())));
    #[cfg(windows)]
    crate::log::note(crate::asio::windows());
    let vp = ViewportBuilder::default().with_title(format!("{NAME} {VERSION}")).with_inner_size([1360.0, 860.0]).with_min_inner_size(ROOM).with_maximized(!args.window)
        .with_icon(eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).unwrap_or_default());
    // The screen waits for vsync; sound and controls run on their own threads.
    eframe::run_native(NAME, eframe::NativeOptions { viewport: vp, ..Default::default() }, Box::new(|cc| Ok(Box::new(App::new(cc, args)))))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_survive_updates_and_damage() {
        // A file from 0.7: its quantize and Master Tempo settings carry over.
        let old = br#"{"name":"Ada","ring":0.6,"gate":false,"quant":[false,true,true,true],"keylock":[true,false,false,false]}"#;
        let s = Settings::parse(old);
        assert!(s.name == "Ada" && s.ring == 0.6 && !s.gate && !s.booth.quant[0] && s.booth.quant[1] && s.booth.keylock[0]);
        let mut s = s;
        s.pads.modes[1] = 7; s.pads.pages[1][7] = 3; s.browser.list = Some("42".into()); s.browser.sort = Column::Bpm; s.zoom = 4.0; s.booth.range[0] = 0.16; s.booth.quant[0] = false;
        let t = Settings::parse(&serde_json::to_vec(&s).unwrap());
        assert!(t.pads == s.pads && t.browser == s.browser && t.booth == s.booth && t.zoom == 4.0 && t.name == "Ada");
        // One unreadable part costs only itself.
        let t = Settings::parse(br#"{"name":"Ben","pads":{"modes":"x"},"browser":7,"zoom":900}"#);
        assert!(t.name == "Ben" && t.pads == Pads::default() && t.zoom == 60.0);
    }
    #[test]
    fn columns_never_overlap() {
        for w in [900.0, 1100.0, 1700.0, 3400.0] {
            let mut c = Cols::default();
            let mut seed = 7u32;
            for _ in 0..3000 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                c.drag([2, 4, 5, 6, 7][(seed >> 8) as usize % 5], ((seed >> 16) % 401) as f32 - 200.0, w, 30.0);
                let x = c.edges(w, 30.0);
                assert!(x.windows(2).all(|p| p[1] - p[0] >= 24.0) && w - x[7] >= 40.0, "{w}: {x:?}");
            }
            for i in [2, 4, 5] { c.reset(i); }
            assert!(c == Cols::default());
        }
    }
    #[test]
    fn says_where_the_headphones_are() {
        let d = |a: &str, b: &str| (a.to_string(), b.to_string());
        let list = [d("1", "Speakers (Realtek Audio)"), d("2", "Speakers (DDJ-FLX6)")];
        let mut cfg = AudioCfg::default();
        assert!(no_phones(&["DDJ-FLX6".into()], &list, &cfg).contains("“Speakers (DDJ-FLX6)”"));
        cfg.device = "2".into(); cfg.exclusive = false;
        assert!(no_phones(&["2- DDJ-FLX6 MIDI".into()], &list, &cfg).contains("Exclusive"));
        assert!(no_phones(&[], &list, &cfg).contains("your controller"));
        let ten = [d("1", "DDJ-FLX10"), d("asio:X", "DDJ-FLX10 ASIO (ASIO driver)")];
        assert!(no_phones(&["DDJ-FLX10".into()], &ten, &cfg).contains("ASIO driver"));
    }
    #[test]
    fn colours_stay_apart() {
        let lilac = [0xD0, 0x7C, 0xFF];
        assert_eq!(pair(PALETTE[0], [0; 3]), [PALETTE[0], lilac], "blue and lilac unless chosen");
        assert_eq!(pair(PALETTE[2], PALETTE[5]), [PALETTE[2], PALETTE[5]]);
        for a in PALETTE.into_iter().chain([[0; 3], [255; 3], [10, 0, 30]]) { for b in PALETTE.into_iter().chain([[0; 3], a]) {
            let [x, y] = pair(a, b);
            assert!(apart(x, y) >= 6000 && x.into_iter().max() >= Some(60) && y.into_iter().max() >= Some(60), "{a:?} {b:?}: {x:?} {y:?}");
        } }
    }
}
