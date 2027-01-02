//! What SpectreDeck measured by itself, for tracks that no library has analysed,
//! and the beat grids you corrected by hand. Both are kept in files of our own, one
//! line of JSON per track. The libraries of other programs are only read.
use crate::{beats, book::{path_key, Book, Entry}, decode, model::{Grid, Slim}, thumbs};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, path::{Path, PathBuf}};

/// Every track gets one tempo from start to end, also where its library lets it
/// change from beat to beat. A setting.
pub static STEADY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Longer tracks (in minutes) are not measured by themselves: they are recorded
/// sets, which have no one tempo. 0 = no limit. A setting.
pub static LIMIT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(30);
/// Whether a track of this length is measured. An unknown length (0) is.
pub fn wanted(seconds: f64) -> bool { let m = LIMIT.load(std::sync::atomic::Ordering::Relaxed); m == 0 || seconds <= m as f64 * 60.0 }

/// Raised when the measuring gets better: older results are then made anew.
const VERSION: u8 = 2;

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

impl Entry for Found { fn id(&self) -> &str { &self.path } fn is_sane(&self) -> bool { self.sane() } }
static STORE: parking_lot::Mutex<Option<Book<Found>>> = parking_lot::Mutex::new(None);

/// Keep everything in this folder from now on. Without it, it lasts until the end.
pub fn open(folder: &Path) {
    *STORE.lock() = Some(Book::open(folder.join("analysis.jsonl")));
    *HAND.lock() = Some(Hand::open(folder.join("grids.jsonl")));
    crate::cues::open(folder);
}

/// A beat grid corrected by hand. It belongs to the sound, so it is found again
/// after the file was moved, renamed or tagged. Kept apart from what was measured:
/// that can be deleted and made anew, this can't.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Fixed { id: String, /** Where the file was, for the tempo in the track list. */ path: String, title: String, /** None: put back to what it was. */ grid: Option<Slim> }
#[derive(Default)]
struct Hand { book: Book<Fixed>, /** Tempos by path. */ bpm: HashMap<String, f64> }
impl Entry for Fixed { fn id(&self) -> &str { &self.id } fn is_sane(&self) -> bool { self.grid.as_ref().map_or(true, Slim::is_sane) } }
static HAND: parking_lot::Mutex<Option<Hand>> = parking_lot::Mutex::new(None);
fn name(id: u64) -> String { format!("{id:016x}") }

impl Hand {
    fn open(file: PathBuf) -> Self {
        let book = Book::<Fixed>::open(file);
        let bpm = book.all().filter_map(|f| Some((path_key(&f.path), f.grid.as_ref()?.bpm))).collect();
        Self { book, bpm }
    }
    fn put(&mut self, mut f: Fixed) {
        // A track that came from the other DJ has no path here; an older one stays.
        if f.path.is_empty() { if let Some(o) = self.book.get(&f.id) { f.path = o.path.clone(); } }
        if !f.path.is_empty() { match &f.grid { Some(g) => { self.bpm.insert(path_key(&f.path), g.bpm); } None => { self.bpm.remove(&path_key(&f.path)); } } }
        self.book.put(f);
    }
}

/// Remember a corrected grid; `save` writes it down.
pub fn fix(id: u64, path: &str, title: &str, grid: Option<Slim>) {
    HAND.lock().get_or_insert_with(Default::default).put(Fixed { id: name(id), path: path.into(), title: title.into(), grid });
}
pub fn fixed(id: u64) -> Option<Slim> { HAND.lock().as_ref()?.book.get(&name(id))?.grid.clone() }
/// The tempo of a corrected grid, for the track list.
pub fn fixed_bpm(path: &str) -> Option<f64> { HAND.lock().as_ref()?.bpm.get(&path_key(path)).copied() }
/// Back to the grid the track came with. Returns the corrected one, for `put_back`.
pub struct Before(Fixed);
pub fn unfix(path: &str) -> Option<Before> {
    let mut h = HAND.lock();
    let h = h.as_mut()?;
    let key = path_key(path);
    if !h.bpm.contains_key(&key) { return None; }
    let f = h.book.all().find(|f| f.grid.is_some() && path_key(&f.path) == key).cloned()?;
    h.put(Fixed { grid: None, ..f.clone() });
    Some(Before(f))
}
pub fn put_back(l: Vec<Before>) { if let Some(h) = &mut *HAND.lock() { for b in l { h.put(b.0); } } }
/// Write down what is new, cues as well. One correction often takes many clicks, so this is
/// called once a second and at the end.
pub fn save() { if let Some(h) = &mut *HAND.lock() { h.book.save(); } crate::cues::save(); }

/// The tempo measured earlier, without looking at the track's file.
pub fn bpm(path: &str) -> Option<f64> { STORE.lock().as_ref()?.get(path).map(|f| f.bpm).filter(|b| *b > 0.0) }

/// What was measured earlier, if it is still the same file.
pub fn known(path: &Path) -> Option<Found> {
    let f = STORE.lock().as_ref()?.get(&path.to_string_lossy()).cloned()?;
    (path.metadata().ok()?.len() == f.size).then_some(f)
}

/// Measure a decoded track, unless that was done before.
pub fn of(path: &Path, audio: &[f32], rate: f64) -> Found {
    if let Some(f) = known(path) { return f; }
    let f = Found::measure(&path.to_string_lossy(), path.metadata().map_or(0, |m| m.len()), audio, rate);
    let mut s = STORE.lock();
    let s = s.get_or_insert_with(Default::default);
    s.put(f.clone()); s.save();
    f
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    #[test]
    fn corrections_are_kept_and_can_be_taken_back() {
        let dir = std::env::temp_dir().join(format!("spectredeck-hand-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("grids.jsonl");
        let g = |bpm| Some(Slim { bpm, at: 0.123456789, first: 2, beats: vec![] });
        let f = |id: u64, path: &str, grid| Fixed { id: name(id), path: path.into(), title: "T".into(), grid };
        let mut h = Hand::open(file.clone());
        // Many clicks, one line.
        for i in 0..50 { h.put(f(1, "a.mp3", g(120.0 + i as f64))); }
        h.book.save(); h.book.save();
        assert_eq!(std::fs::read_to_string(&file).unwrap().split_whitespace().count(), 1);
        h.put(f(2, "b.mp3", g(100.0)));
        h.put(f(3, "c.mp3", Some(Slim { bpm: 9e9, ..Default::default() })));
        h.book.save();
        let mut h = Hand::open(file.clone());
        assert_eq!((h.book.all().count(), h.bpm.get("a.mp3"), &h.book.get(&name(1)).unwrap().grid), (2, Some(&169.0), &g(169.0)));
        // The other DJ corrects it too: our path stays known.
        h.put(f(1, "", g(170.0))); assert_eq!(h.bpm["a.mp3"], 170.0);
        h.put(f(1, "a.mp3", None)); h.book.save();
        let h = Hand::open(file);
        assert!(h.book.get(&name(1)).unwrap().grid.is_none() && !h.bpm.contains_key("a.mp3") && h.bpm.len() == 1);
        let _ = std::fs::remove_dir_all(dir);
    }
    #[test]
    fn results_survive_a_restart_and_a_cut_line() {
        let dir = std::env::temp_dir().join(format!("spectredeck-analysis-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("analysis.jsonl");
        let audio = beats::tests::loop_at(128.0, 0.2, 40.0);
        let a = Found::measure("a.mp3", 5, &audio, 44100.0);
        let mut s = Book::<Found>::open(file.clone());
        s.put(a.clone()); s.save();
        // A crash in the middle of a line must cost that line only.
        std::fs::OpenOptions::new().append(true).open(&file).unwrap().write_all(b"{\"path\":\"b.mp").unwrap();
        let mut s = Book::<Found>::open(file.clone());
        assert_eq!(s.all().count(), 1);
        s.put(Found { path: "c.mp3".into(), ..a.clone() });
        s.put(Found { path: "old.mp3".into(), v: VERSION - 1, ..a.clone() });
        s.save();
        let s = Book::<Found>::open(file);
        assert_eq!(s.get("a.mp3"), Some(&a));
        assert!(s.get("c.mp3").is_some() && s.get("old.mp3").is_none());
        assert_eq!(a.wave().len(), thumbs::COLS);
        assert_eq!(a.bpm, 128.0);
        let g = a.grid(40.0);
        assert!((g.bpm_at(20.0) - 128.0).abs() < 1e-6 && !g.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
