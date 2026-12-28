//! What SpectreDeck measured by itself, for tracks that no library has analysed.
//! It is kept in a file of our own, one line of JSON per track, so that every
//! track is measured only once. The libraries of other programs are only read.
use crate::{beats, decode, model::Grid, thumbs};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, io::Write, path::{Path, PathBuf}};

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

#[derive(Default)]
struct Store { file: Option<PathBuf>, have: HashMap<String, Found> }
static STORE: parking_lot::Mutex<Option<Store>> = parking_lot::Mutex::new(None);

impl Store {
    fn open(file: PathBuf) -> Self {
        let text = std::fs::read(&file).unwrap_or_default();
        // A line that a crash cut short is skipped; the last one for a track counts.
        let have = text.split(|b| *b == b'\n').filter_map(|l| serde_json::from_slice::<Found>(l).ok()).filter(Found::sane).map(|f| (f.path.clone(), f)).collect();
        Self { file: Some(file), have }
    }
    fn add(&mut self, f: Found) {
        if let (Some(p), Ok(mut line)) = (&self.file, serde_json::to_vec(&f)) {
            // Starts with a line break as well, in case the last line was cut short.
            line.insert(0, b'\n'); line.push(b'\n');
            let _ = p.parent().map(std::fs::create_dir_all);
            let _ = std::fs::OpenOptions::new().create(true).append(true).open(p).and_then(|mut o| o.write_all(&line));
        }
        self.have.insert(f.path.clone(), f);
    }
}

/// Keep results in this file from now on. Without it they last until the end.
pub fn open(file: PathBuf) { *STORE.lock() = Some(Store::open(file)); }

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
