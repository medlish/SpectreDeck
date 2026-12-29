//! A file of our own with one line of JSON per track. Lines are only ever added,
//! and the last one for a track counts, so a crash can cost one line at most.
use serde::{de::DeserializeOwned, Serialize};
use std::{collections::{HashMap, HashSet}, io::Write, path::{Path, PathBuf}};

pub trait Entry: Serialize + DeserializeOwned {
    fn id(&self) -> &str;
    /// The file could have been edited by hand.
    fn is_sane(&self) -> bool;
}

pub struct Book<T> { file: Option<PathBuf>, have: HashMap<String, T>, unsaved: HashSet<String> }
impl<T> Default for Book<T> { fn default() -> Self { Self { file: None, have: HashMap::new(), unsaved: HashSet::new() } } }

impl<T: Entry> Book<T> {
    pub fn open(file: PathBuf) -> Self {
        let lines = std::fs::read(&file).unwrap_or_default();
        let have = lines.split(|b| *b == b'\n').filter_map(|l| serde_json::from_slice::<T>(l).ok()).filter(T::is_sane).map(|x| (x.id().to_string(), x)).collect();
        Self { file: Some(file), have, unsaved: HashSet::new() }
    }
    pub fn get(&self, id: &str) -> Option<&T> { self.have.get(id) }
    pub fn all(&self) -> impl Iterator<Item = &T> { self.have.values() }
    pub fn put(&mut self, x: T) { self.unsaved.insert(x.id().into()); self.have.insert(x.id().into(), x); }
    /// Writes down what is new.
    pub fn save(&mut self) {
        let Some(p) = &self.file else { return };
        for id in self.unsaved.drain() { if let Some(x) = self.have.get(&id) { append(p, x); } }
    }
}

fn append(file: &Path, x: &impl Serialize) {
    let Ok(mut line) = serde_json::to_vec(x) else { return };
    // Starts with a line break as well, in case the last line was cut short.
    line.insert(0, b'\n'); line.push(b'\n');
    let _ = file.parent().map(std::fs::create_dir_all);
    let _ = std::fs::OpenOptions::new().create(true).append(true).open(file).and_then(|mut o| o.write_all(&line));
}

/// One name for a path, however a program writes it.
pub fn path_key(p: &str) -> String {
    let p = p.replace('\\', "/");
    if cfg!(windows) || p.as_bytes().get(1) == Some(&b':') { p.to_lowercase() } else { p }
}
