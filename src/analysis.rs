//! What SpectreDeck measured by itself, for tracks that no library has analysed,
//! and the beat grids you corrected by hand. Both are kept in files of our own, one
//! line of JSON per track. The libraries of other programs are only read.
use crate::{beats, decode, model::{Grid, Slim}, thumbs};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use std::{collections::{HashMap, HashSet}, io::Write, path::{Path, PathBuf}};

/// Every track gets one tempo from start to end, also where its library lets it
/// change from beat to beat. A setting.
pub static STEADY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Longer tracks (in minutes) are not measured by themselves: they are recorded
/// sets, which have no one tempo. 0 = no limit. A setting.
pub static LIMIT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(30);
/// Whether a track of this length is measured. An unknown length (0) is.
pub fn wanted(seconds: f64) -> bool { let m = LIMIT.load(std::sync::atomic::Ordering::Relaxed); m == 0 || seconds <= m as f64 * 60.0 }

/// Raised when the measuring gets better: older results are then made anew.
const VERSION: u8 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Found {
    path: String,
    /// Bytes in the file, to notice when it is another one.
    size: u64,
    v: u8,
    /// Zero if the track has no beat to speak of.
    pub bpm: f64,
    /// Seconds to the first beat, and which beat of the bar it is.
    at: f64, bar: u8,
    /// The small waveform of the track list, four bytes per column.
    wave: String,
}

impl Found {
    fn measure(path: &str, size: u64, audio: &[f32], rate: f64) -> Self {
        let g = beats::find(&beats::Envelope::of(audio, rate)).unwrap_or_default();
        let wave = thumbs::shrink(&decode::waveform(audio, rate), thumbs::COLS);
        let (at, beat) = g.line.unwrap_or_default();
        Found { path: path.into(), size, v: VERSION, bpm: if beat > 0.0 { (6e6 / beat).round() / 1e5 } else { 0.0 }, at: at.max(0.0), bar: g.first, wave: STANDARD.encode(wave.concat()) }
    }
    pub fn grid(&self, seconds: f64) -> Grid {
        if self.bpm <= 0.0 { return Grid::default(); }
        Grid { first: self.bar, ..Grid::constant(self.bpm, self.at, seconds) }
    }
    pub fn wave(&self) -> Vec<[u8; 4]> {
        STANDARD.decode(&self.wave).unwrap_or_default().chunks_exact(4).map(|c| [c[0], c[1], c[2], c[3]]).collect()
    }
    /// The file could have been edited by hand.
    fn sane(&self) -> bool { self.v == VERSION && (self.bpm == 0.0 || (20.0..=400.0).contains(&self.bpm)) && (0.0..=3.0).contains(&self.at) && self.bar <= 4 }
}

/// All readable lines. One that a crash cut short is skipped; the last one for a
/// track counts.
fn lines<T: serde::de::DeserializeOwned>(file: &Path) -> Vec<T> {
    std::fs::read(file).unwrap_or_default().split(|b| *b == b'\n').filter_map(|l| serde_json::from_slice(l).ok()).collect()
}
fn append(file: &Path, x: &impl Serialize) {
    let Ok(mut line) = serde_json::to_vec(x) else { return };
    // Starts with a line break as well, in case the last line was cut short.
    line.insert(0, b'\n'); line.push(b'\n');
    let _ = file.parent().map(std::fs::create_dir_all);
    let _ = std::fs::OpenOptions::new().create(true).append(true).open(file).and_then(|mut o| o.write_all(&line));
}

#[derive(Default)]
struct Store { file: Option<PathBuf>, have: HashMap<String, Found> }
static STORE: parking_lot::Mutex<Option<Store>> = parking_lot::Mutex::new(None);

impl Store {
    fn open(file: PathBuf) -> Self {
        let have = lines::<Found>(&file).into_iter().filter(Found::sane).map(|f| (f.path.clone(), f)).collect();
        Self { file: Some(file), have }
    }
    fn add(&mut self, f: Found) {
        if let Some(p) = &self.file { append(p, &f); }
        self.have.insert(f.path.clone(), f);
    }
}

/// Keep everything in this folder from now on. Without it, it lasts until the end.
pub fn open(folder: &Path) {
    *STORE.lock() = Some(Store::open(folder.join("analysis.jsonl")));
    *HAND.lock() = Some(Hand::open(folder.join("grids.jsonl")));
}

/// A beat grid corrected by hand. It belongs to the sound, so it is found again
/// after the file was moved, renamed or tagged. Kept apart from what was measured:
/// that can be deleted and made anew, this can't.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Fixed { id: String, /** Where the file was, for the tempo in the track list. */ path: String, title: String, /** None: put back to what it was. */ grid: Option<Slim> }
#[derive(Default)]
struct Hand { file: Option<PathBuf>, have: HashMap<String, Fixed>, /** Tempos by path. */ bpm: HashMap<String, f64>, unsaved: HashSet<String> }
static HAND: parking_lot::Mutex<Option<Hand>> = parking_lot::Mutex::new(None);
fn name(id: u64) -> String { format!("{id:016x}") }

impl Hand {
    fn open(file: PathBuf) -> Self {
        let mut h = Self { file: Some(file.clone()), ..Default::default() };
        for f in lines::<Fixed>(&file) { if f.grid.as_ref().map_or(true, Slim::is_sane) { h.put(f); } }
        h
    }
    fn put(&mut self, mut f: Fixed) {
        // A track that came from the other DJ has no path here; an older one stays.
        if f.path.is_empty() { if let Some(o) = self.have.get(&f.id) { f.path = o.path.clone(); } }
        if !f.path.is_empty() { match &f.grid { Some(g) => { self.bpm.insert(f.path.clone(), g.bpm); } None => { self.bpm.remove(&f.path); } } }
        self.have.insert(f.id.clone(), f);
    }
    fn save(&mut self) {
        let Some(p) = &self.file else { return };
        for id in self.unsaved.drain() { if let Some(f) = self.have.get(&id) { append(p, f); } }
    }
}

/// Remember a corrected grid; `save` writes it down.
pub fn fix(id: u64, path: &str, title: &str, grid: Option<Slim>) {
    let mut h = HAND.lock();
    let h = h.get_or_insert_with(Default::default);
    h.put(Fixed { id: name(id), path: path.into(), title: title.into(), grid });
    h.unsaved.insert(name(id));
}
pub fn fixed(id: u64) -> Option<Slim> { HAND.lock().as_ref()?.have.get(&name(id))?.grid.clone() }
/// The tempo of a corrected grid, for the track list.
pub fn fixed_bpm(path: &str) -> Option<f64> { HAND.lock().as_ref()?.bpm.get(path).copied() }
/// Write down what is new. One correction often takes many clicks, so this is
/// called once a second and at the end.
pub fn save() { if let Some(h) = &mut *HAND.lock() { h.save(); } }

/// The tempo measured earlier, without looking at the track's file.
pub fn bpm(path: &str) -> Option<f64> { STORE.lock().as_ref()?.have.get(path).map(|f| f.bpm).filter(|b| *b > 0.0) }

/// What was measured earlier, if it is still the same file.
pub fn known(path: &Path) -> Option<Found> {
    let f = STORE.lock().as_ref()?.have.get(&*path.to_string_lossy()).cloned()?;
    (path.metadata().ok()?.len() == f.size).then_some(f)
}

/// Measure a decoded track, unless that was done before.
pub fn of(path: &Path, audio: &[f32], rate: f64) -> Found {
    if let Some(f) = known(path) { return f; }
    let f = Found::measure(&path.to_string_lossy(), path.metadata().map_or(0, |m| m.len()), audio, rate);
    STORE.lock().get_or_insert_with(Default::default).add(f.clone());
    f
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn corrections_are_kept_and_can_be_taken_back() {
        let dir = std::env::temp_dir().join(format!("spectredeck-hand-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("grids.jsonl");
        let g = |bpm| Some(Slim { bpm, at: 0.123456789, first: 2, beats: vec![] });
        let f = |id: u64, path: &str, grid| Fixed { id: name(id), path: path.into(), title: "T".into(), grid };
        let mut h = Hand::open(file.clone());
        // Many clicks, one line.
        for i in 0..50 { h.put(f(1, "a.mp3", g(120.0 + i as f64))); h.unsaved.insert(name(1)); }
        h.save(); h.save();
        assert_eq!(lines::<Fixed>(&file).len(), 1);
        h.put(f(2, "b.mp3", g(100.0))); h.unsaved.insert(name(2));
        h.put(f(3, "c.mp3", Some(Slim { bpm: 9e9, ..Default::default() }))); h.unsaved.insert(name(3));
        h.save();
        let mut h = Hand::open(file.clone());
        assert_eq!((h.have.len(), h.bpm.get("a.mp3"), &h.have[&name(1)].grid), (2, Some(&169.0), &g(169.0)));
        // The other DJ corrects it too: our path stays known.
        h.put(f(1, "", g(170.0))); assert_eq!(h.bpm["a.mp3"], 170.0);
        h.put(f(1, "a.mp3", None)); h.unsaved.insert(name(1)); h.save();
        let h = Hand::open(file);
        assert!(h.have[&name(1)].grid.is_none() && !h.bpm.contains_key("a.mp3") && h.bpm.len() == 1);
        let _ = std::fs::remove_dir_all(dir);
    }
    #[test]
    fn results_survive_a_restart_and_a_cut_line() {
        let dir = std::env::temp_dir().join(format!("spectredeck-analysis-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("analysis.jsonl");
        let audio = beats::tests::loop_at(128.0, 0.2, 40.0);
        let a = Found::measure("a.mp3", 5, &audio, 44100.0);
        let mut s = Store::open(file.clone());
        s.add(a.clone());
        // A crash in the middle of a line must cost that line only.
        std::fs::OpenOptions::new().append(true).open(&file).unwrap().write_all(b"{\"path\":\"b.mp").unwrap();
        let mut s = Store::open(file.clone());
        assert_eq!(s.have.len(), 1);
        s.add(Found { path: "c.mp3".into(), ..a.clone() });
        s.add(Found { path: "old.mp3".into(), v: VERSION - 1, ..a.clone() });
        let s = Store::open(file);
        assert_eq!(s.have.get("a.mp3"), Some(&a));
        assert!(s.have.contains_key("c.mp3") && !s.have.contains_key("old.mp3"));
        assert_eq!(a.wave().len(), thumbs::COLS);
        assert_eq!(a.bpm, 128.0);
        let g = a.grid(40.0);
        assert!((g.bpm_at(20.0) - 128.0).abs() < 1e-6 && !g.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
