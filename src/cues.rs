//! Hot cues and memory cues you set in SpectreDeck, by track. Once you change the
//! cues of a track here, these count instead of the ones in its library, until
//! you put those back. The libraries of other programs are only read.
use crate::{book::{path_key, Book, Entry}, library::Mark, model::{HotCue, Mem, Track, TrackMeta, HOTS}};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, path::Path};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Hot { slot: usize, start: f64, end: Option<f64>, rgb: [u8; 3], #[serde(default)] name: String }
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Kept { id: String, path: String, title: String, /** None: the library's cues count again. */ cues: Option<(Vec<Hot>, Vec<Mem>)> }

impl Entry for Kept {
    fn id(&self) -> &str { &self.id }
    fn is_sane(&self) -> bool {
        let fine = |a: f64, b: Option<f64>| a.is_finite() && b.map_or(true, |b| b.is_finite() && b > a);
        self.cues.as_ref().map_or(true, |(h, m)| h.iter().all(|h| h.slot < HOTS && fine(h.start, h.end)) && m.len() <= 1000 && m.iter().all(|m| fine(m.start, m.end)))
    }
}

#[derive(Default)]
struct Store { book: Book<Kept>, /** Track by path, for the marks in the track list. */ at: HashMap<String, String> }
static STORE: parking_lot::Mutex<Option<Store>> = parking_lot::Mutex::new(None);

impl Store {
    fn open(folder: &Path) -> Self {
        let book = Book::<Kept>::open(folder.join("cues.jsonl"));
        let at = book.all().filter(|k| !k.path.is_empty()).map(|k| (path_key(&k.path), k.id.clone())).collect();
        Self { book, at }
    }
    fn put(&mut self, mut k: Kept) {
        // A track that came from the other DJ has no path here; an older one stays.
        if k.path.is_empty() { if let Some(o) = self.book.get(&k.id) { k.path = o.path.clone(); } }
        if !k.path.is_empty() { self.at.insert(path_key(&k.path), k.id.clone()); }
        self.book.put(k);
    }
}
fn name(id: u64) -> String { format!("{id:016x}") }

pub fn open(folder: &Path) { *STORE.lock() = Some(Store::open(folder)); }
pub fn save() { if let Some(s) = &mut *STORE.lock() { s.book.save(); } }

/// Remember the cues of a track as they are now.
pub fn keep(t: &Track, path: &str, hot: &[Option<HotCue>; HOTS], memory: &[Mem]) {
    let hot = hot.iter().enumerate().filter_map(|(slot, h)| h.map(|h| Hot { slot, start: h.start, end: h.end, rgb: h.rgb, name: t.meta.cue_name(slot, &h).into() })).collect();
    STORE.lock().get_or_insert_with(Default::default).put(Kept { id: name(t.id), path: path.into(), title: t.meta.title.clone(), cues: Some((hot, memory.to_vec())) });
}
/// What was kept about a track before something changed it.
pub struct Before(Kept);
pub fn before(t: &Track, path: &str) -> Before {
    let old = STORE.lock().as_ref().and_then(|s| s.book.get(&name(t.id)).cloned());
    Before(old.unwrap_or(Kept { id: name(t.id), path: path.into(), title: t.meta.title.clone(), cues: None }))
}
pub fn put_back(l: Vec<Before>) { if let Some(s) = &mut *STORE.lock() { for b in l { s.put(b.0); } } }
/// Back to the cues of the library. Returns what was there, if it was something of ours.
pub fn drop_ours(path: &str) -> Option<Before> {
    let mut s = STORE.lock();
    let s = s.as_mut()?;
    let k = s.book.get(s.at.get(&path_key(path))?).filter(|k| k.cues.is_some()).cloned()?;
    s.put(Kept { cues: None, ..k.clone() });
    Some(Before(k))
}
/// True if the cues of this track are ours.
pub fn ours(path: &str) -> bool { STORE.lock().as_ref().and_then(|s| s.book.get(s.at.get(&path_key(path))?)).map_or(false, |k| k.cues.is_some()) }
/// Puts your cues into a track that is being loaded.
pub fn apply(id: u64, m: &mut TrackMeta) {
    let Some((hot, memory)) = STORE.lock().as_ref().and_then(|s| s.book.get(&name(id))?.cues.clone()) else { return };
    (m.hot, m.names, m.memory) = ([None; HOTS], Default::default(), memory);
    for h in hot { m.names[h.slot] = h.name; m.hot[h.slot] = Some(HotCue { start: h.start, end: h.end, rgb: h.rgb, spot: None }); }
}
/// Your cues for the track list, if this track has any of ours.
pub fn marks(path: &str) -> Option<Vec<Mark>> {
    let s = STORE.lock();
    let s = s.as_ref()?;
    let (hot, memory) = s.book.get(s.at.get(&path_key(path))?)?.cues.as_ref()?;
    let mut m: Vec<Mark> = hot.iter().map(|h| Mark { slot: Some(h.slot), start: h.start, rgb: h.rgb, name: h.name.clone() }).collect();
    m.extend(memory.iter().map(|x| Mark { slot: None, start: x.start, rgb: [255, 59, 48], name: x.name.clone() }));
    m.sort_by(|a, b| a.start.total_cmp(&b.start));
    Some(m)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cues_survive_a_restart_and_can_be_taken_back() {
        let dir = std::env::temp_dir().join(format!("spectredeck-cues-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let hot = vec![Hot { slot: 2, start: 1.5, end: Some(3.0), rgb: [1, 2, 3], name: "Drop".into() }];
        let mem = vec![Mem { start: 9.0, end: None, name: "In".into() }];
        let k = Kept { id: name(7), path: "E:\\Musik\\A.mp3".into(), title: "A".into(), cues: Some((hot.clone(), mem.clone())) };
        let mut s = Store::open(&dir);
        s.put(k.clone()); s.book.save();
        let mut s = Store::open(&dir);
        assert_eq!(s.book.get(&name(7)), Some(&k));
        // However another program writes the path.
        assert_eq!(s.at.get(&path_key("e:/musik/a.MP3")), Some(&name(7)));
        // From the other DJ, without a path: ours stays.
        s.put(Kept { path: String::new(), ..k.clone() });
        assert_eq!(s.book.get(&name(7)).unwrap().path, k.path);
        s.put(Kept { cues: None, ..k.clone() }); s.book.save();
        assert!(Store::open(&dir).book.get(&name(7)).unwrap().cues.is_none());
        // Nonsense in the file is left out.
        let mut b = Book::<Kept>::open(dir.join("cues.jsonl"));
        b.put(Kept { id: "x".into(), cues: Some((vec![Hot { slot: 99, ..hot[0].clone() }], vec![])), ..k }); b.save();
        assert!(Store::open(&dir).book.get("x").is_none());
        let _ = std::fs::remove_dir_all(dir);
    }
}
