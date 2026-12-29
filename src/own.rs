//! SpectreDeck's own library: folders, playlists and smart lists, with tracks of
//! any library and loose files side by side. A list holds paths, so it keeps
//! working when you change between rekordbox and VirtualDJ. It is one file of our
//! own, `library.json`; the libraries of other programs are only read.
use crate::{book::path_key, keys::Key, library::Row};
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::{collections::{HashMap, HashSet}, path::{Path, PathBuf}};

/// What is known about a track without asking its library.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Song {
    pub path: String, pub title: String, pub artist: String, pub key: String, pub genre: String,
    pub bpm: f64, pub length: i64, pub year: i64, pub rating: i64,
    /// Day it was added, counted from 1970.
    pub added: i64,
    /// Added here by you, so it is part of the collection. Others are only in a list.
    pub mine: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Node { pub id: String, pub name: String, pub what: What }
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum What { Folder(Vec<Node>), List(Vec<String>), Smart(Smart) }

/// A list that fills itself.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Smart { /** One rule is enough; otherwise all have to fit. */ pub any: bool, pub rules: Vec<Rule> }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Word { Anywhere, Title, Artist, Genre, /** The folders the file is in. */ Folder }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Number { Bpm, Minutes, Year, Rating }
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Rule {
    Text { of: Word, not: bool, text: String },
    Between { of: Number, from: f64, to: f64 },
    /// At most this many steps on the wheel of keys.
    Key { key: String, steps: i32 },
    /// Added within so many days.
    Recent { days: i64 },
    HotCues { any: bool },
}

impl Rule {
    fn name(&self, style: crate::keys::Style) -> String {
        let range = |a: f64, b: f64| if a == b { format!("{a}") } else { format!("{a}–{b}") };
        match self {
            Rule::Text { text, .. } if text.trim().is_empty() => String::new(),
            Rule::Text { of, not, text } => {
                let t = text.trim();
                let t = if matches!(of, Word::Genre | Word::Folder) { let mut c = t.chars(); c.next().map_or(String::new(), |f| f.to_uppercase().collect::<String>() + c.as_str()) } else { format!("“{t}”") };
                if *not { format!("not {t}") } else { t }
            }
            Rule::Between { of, from, to } => { let (a, b) = (from.min(*to), from.max(*to)); match of { Number::Bpm => format!("{} BPM", range(a, b)), Number::Minutes => format!("{} min", range(a, b)), Number::Year => range(a, b), Number::Rating => format!("{} stars", if b >= 5.0 && a < 5.0 { format!("{a}+") } else { range(a, b) }) } }
            Rule::Key { key, steps } => { let k = crate::keys::text(key, if style == crate::keys::Style::Library { crate::keys::Style::Camelot } else { style }, 0); if *steps > 0 { format!("{k} ±{steps}") } else { k } }
            Rule::Recent { days } => format!("last {days} days"),
            Rule::HotCues { any } => if *any { "with hot cues" } else { "no hot cues" }.into(),
        }
    }
    /// `hot`: whether a track has hot cues.
    fn fits(&self, r: &Row, today: i64, hot: &dyn Fn(&Row) -> bool) -> bool {
        match self {
            // Not filled in yet: no reason to leave anything out.
            Rule::Text { text, .. } if text.trim().is_empty() => true,
            Rule::Text { of, not, text } => {
                let t = text.trim().to_lowercase();
                let has = |s: &str| s.to_lowercase().contains(&t);
                let folder = || { let p = r.path.replace('\\', "/"); has(p.rsplit_once('/').map_or("", |x| x.0)) };
                not ^ match of { Word::Title => has(&r.title), Word::Artist => has(&r.artist), Word::Genre => has(&r.genre), Word::Folder => folder(), Word::Anywhere => has(&r.title) || has(&r.artist) || has(&r.genre) || folder() }
            }
            Rule::Between { of, from, to } => {
                let v = match of { Number::Bpm => r.bpm, Number::Minutes => r.length as f64 / 60.0, Number::Year => r.year as f64, Number::Rating => r.rating as f64 };
                // 127.996 is 128 to everyone.
                (v > 0.0 || *of == Number::Rating) && v >= from.min(*to) - 0.005 && v <= from.max(*to) + 0.005
            }
            Rule::Key { key, steps } => match (Key::read(key, 0), Key::read(&r.key, 0)) { (Some(a), Some(b)) => a.far(b) <= *steps, (None, _) => true, _ => false },
            Rule::Recent { days } => r.added > 0 && today - r.added <= *days,
            Rule::HotCues { any } => hot(r) == *any,
        }
    }
}
fn clean(name: &str) -> String { name.chars().filter(|c| !c.is_control()).take(200).collect::<String>().trim().to_string() }

impl Smart {
    /// A name that says what the rules look for, e.g. "Drum, 170–176 BPM". Empty without a usable rule.
    pub fn name(&self, style: crate::keys::Style) -> String {
        let l: Vec<String> = self.rules.iter().map(|r| r.name(style)).filter(|n| !n.is_empty()).collect();
        let s = l.join(if self.any { " or " } else { ", " });
        if s.chars().count() > 70 { s.chars().take(69).collect::<String>().trim_end().to_string() + "…" } else { s }
    }
    pub fn fits(&self, r: &Row, today: i64, hot: &dyn Fn(&Row) -> bool) -> bool {
        self.rules.is_empty() || if self.any { self.rules.iter().any(|x| x.fits(r, today, hot)) } else { self.rules.iter().all(|x| x.fits(r, today, hot)) }
    }
}
pub fn today() -> i64 { chrono::Local::now().timestamp() / 86400 }

/// A playlist of another library, to be copied.
pub enum Bring { Folder(String, Vec<Bring>), List(String, Vec<Row>) }

/// Where something goes in the tree: into a folder (None = the top), before this node.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Place { pub folder: Option<String>, pub before: Option<String> }

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Data { version: u32, next: u64, songs: Vec<Song>, lists: Vec<Node> }

#[derive(Default)]
pub struct Own { file: Option<PathBuf>, next: u64, songs: HashMap<String, Song>, lists: Vec<Node>, undo: Vec<(String, HashMap<String, Song>, Vec<Node>)>, dirty: bool, /** The file could not be read, and was put aside. */ pub trouble: Option<String> }

impl Own {
    pub fn open(folder: &Path) -> Self {
        let file = folder.join("library.json");
        let old = folder.join("library.backup.json");
        let read = |p: &Path| std::fs::read(p).ok().map(|b| serde_json::from_slice::<Data>(&b));
        let mut o = Self { file: Some(file.clone()), ..Default::default() };
        let data = match read(&file) {
            Some(Ok(d)) => { let _ = std::fs::copy(&file, &old); d }
            // Never write over what might still be saved by hand.
            Some(Err(_)) => {
                let aside = folder.join(format!("library.damaged-{}.json", chrono::Local::now().format("%Y%m%d-%H%M%S")));
                let _ = std::fs::rename(&file, &aside);
                let d = read(&old).and_then(|r| r.ok());
                o.trouble = Some(format!("Your SpectreDeck library could not be read. {} The damaged file is kept as {}.", if d.is_some() { "The copy from the last start is used." } else { "It starts empty." }, aside.display()));
                o.dirty = d.is_some();
                d.unwrap_or_default()
            }
            None => read(&old).and_then(|r| r.ok()).unwrap_or_default(),
        };
        o.next = data.next;
        o.songs = data.songs.into_iter().map(|s| (path_key(&s.path), s)).collect();
        o.lists = data.lists;
        o
    }
    /// Writes the file if something changed.
    pub fn save(&mut self) {
        if !std::mem::take(&mut self.dirty) { return; }
        let Some(p) = &self.file else { return };
        // Tracks that are in no list any more, and not yours, are forgotten.
        let mut used = HashSet::new();
        fn walk(l: &[Node], used: &mut HashSet<String>) { for n in l { match &n.what { What::Folder(c) => walk(c, used), What::List(s) => used.extend(s.iter().map(|p| path_key(p))), _ => {} } } }
        walk(&self.lists, &mut used);
        let mut songs: Vec<Song> = self.songs.iter().filter(|(k, s)| s.mine || used.contains(*k)).map(|x| x.1.clone()).collect();
        songs.sort_by(|a, b| a.path.cmp(&b.path));
        let d = Data { version: 1, next: self.next, songs, lists: self.lists.clone() };
        let _ = p.parent().map(std::fs::create_dir_all);
        // Written beside the old file and then swapped, so a crash leaves one of them whole.
        let new = p.with_extension("new");
        let done = serde_json::to_vec_pretty(&d).ok().map_or(false, |b| std::fs::write(&new, b).is_ok() && std::fs::rename(&new, p).is_ok());
        if !done { self.dirty = true; }
    }
    pub fn is_empty(&self) -> bool { self.lists.is_empty() && !self.songs.values().any(|s| s.mine) }
    pub fn lists(&self) -> &[Node] { &self.lists }
    pub fn song(&self, path: &str) -> Option<&Song> { self.songs.get(&path_key(path)) }
    /// Tracks you added yourself.
    pub fn mine(&self) -> impl Iterator<Item = &Song> { self.songs.values().filter(|s| s.mine) }

    pub fn find(&self, id: &str) -> Option<&Node> {
        fn go<'a>(l: &'a [Node], id: &str) -> Option<&'a Node> { l.iter().find_map(|n| if n.id == id { Some(n) } else if let What::Folder(c) = &n.what { go(c, id) } else { None }) }
        go(&self.lists, id)
    }
    fn find_mut(&mut self, id: &str) -> Option<&mut Node> {
        fn go<'a>(l: &'a mut [Node], id: &str) -> Option<&'a mut Node> {
            for n in l { if n.id == id { return Some(n); } if let What::Folder(c) = &mut n.what { if let Some(x) = go(c, id) { return Some(x); } } }
            None
        }
        go(&mut self.lists, id)
    }
    /// All playlists that take tracks, with the folders they are in.
    pub fn playlists(&self) -> Vec<(String, String)> {
        fn go(l: &[Node], at: &str, v: &mut Vec<(String, String)>) { for n in l { let name = if at.is_empty() { n.name.clone() } else { format!("{at} / {}", n.name) }; match &n.what { What::Folder(c) => go(c, &name, v), What::List(_) => v.push((n.id.clone(), name)), _ => {} } } }
        let mut v = vec![];
        go(&self.lists, "", &mut v);
        v
    }

    /// Before every change: `what` is said when it is taken back.
    fn note(&mut self, what: String) {
        self.dirty = true;
        self.undo.push((what, self.songs.clone(), self.lists.clone()));
        if self.undo.len() > 30 { self.undo.remove(0); }
    }
    /// Takes back the last change and says which.
    pub fn undo(&mut self) -> Option<String> {
        let (what, songs, lists) = self.undo.pop()?;
        (self.songs, self.lists, self.dirty) = (songs, lists, true);
        Some(what)
    }

    fn put(&mut self, n: Node, at: &Place) -> bool {
        let l = match &at.folder { None => &mut self.lists, Some(f) => match self.find_mut(f) { Some(Node { what: What::Folder(c), .. }) => c, _ => return false } };
        let i = at.before.as_ref().and_then(|b| l.iter().position(|n| &n.id == b)).unwrap_or(l.len());
        l.insert(i, n);
        true
    }
    fn take(&mut self, id: &str) -> Option<Node> {
        fn go(l: &mut Vec<Node>, id: &str) -> Option<Node> {
            if let Some(i) = l.iter().position(|n| n.id == id) { return Some(l.remove(i)); }
            l.iter_mut().find_map(|n| if let What::Folder(c) = &mut n.what { go(c, id) } else { None })
        }
        go(&mut self.lists, id)
    }
    /// A new folder or list. Returns its id.
    pub fn add(&mut self, name: &str, what: What, at: &Place) -> String {
        self.note(format!("Creating “{name}”"));
        self.next += 1;
        let id = format!("own:{}", self.next);
        let n = Node { id: id.clone(), name: name.into(), what };
        if !self.put(n.clone(), at) { self.lists.push(n); }
        id
    }
    /// Copies a playlist or a folder of another library. Returns the new id.
    pub fn bring(&mut self, b: Bring, at: &Place) -> String {
        self.note(format!("Copying “{}”", match &b { Bring::Folder(n, _) | Bring::List(n, _) => n }));
        let n = self.build(b);
        let id = n.id.clone();
        if !self.put(n.clone(), at) { self.lists.push(n); }
        id
    }
    fn build(&mut self, b: Bring) -> Node {
        self.next += 1;
        let id = format!("own:{}", self.next);
        match b {
            Bring::Folder(name, l) => Node { id, name, what: What::Folder(l.into_iter().map(|b| self.build(b)).collect()) },
            Bring::List(name, rows) => { for r in &rows { self.know(r, false); } Node { id, name, what: What::List(rows.into_iter().map(|r| r.path).collect()) } }
        }
    }
    pub fn rename(&mut self, id: &str, name: &str) {
        let name = clean(name);
        match self.find(id) { Some(n) if !name.is_empty() && n.name != name => { let s = format!("Renaming “{}”", n.name); self.note(s); } _ => return }
        if let Some(n) = self.find_mut(id) { n.name = name; }
    }
    pub fn delete(&mut self, id: &str) -> Option<String> {
        let name = self.find(id)?.name.clone();
        self.note(format!("Deleting “{name}”"));
        self.take(id);
        Some(name)
    }
    pub fn copy(&mut self, id: &str) -> Option<String> {
        let n = self.find(id)?.clone();
        self.note(format!("Copying “{}”", n.name));
        fn fresh(n: &mut Node, next: &mut u64) { *next += 1; n.id = format!("own:{next}"); if let What::Folder(c) = &mut n.what { for x in c { fresh(x, next); } } }
        let mut c = Node { name: format!("{} copy", n.name), ..n };
        fresh(&mut c, &mut self.next);
        let new = c.id.clone();
        // Right behind the original.
        fn go(l: &mut Vec<Node>, id: &str, c: &Node) -> bool {
            if let Some(i) = l.iter().position(|n| n.id == id) { l.insert(i + 1, c.clone()); return true; }
            l.iter_mut().any(|n| if let What::Folder(x) = &mut n.what { go(x, id, c) } else { false })
        }
        go(&mut self.lists, id, &c);
        Some(new)
    }
    /// Somewhere else in the tree. A folder can't go into itself.
    pub fn move_to(&mut self, id: &str, at: &Place) -> bool {
        fn inside(n: &Node, id: &str) -> bool { n.id == id || if let What::Folder(c) = &n.what { c.iter().any(|x| inside(x, id)) } else { false } }
        let Some(n) = self.find(id) else { return false };
        if at.folder.as_ref().map_or(false, |f| inside(n, f)) || at.before.as_deref() == Some(id) { return false; }
        if at.folder.as_ref().map_or(false, |f| !matches!(self.find(f), Some(Node { what: What::Folder(_), .. }))) { return false; }
        self.note(format!("Moving “{}”", n.name));
        match self.take(id) { Some(n) => self.put(n, at), None => false }
    }
    /// New rules for a smart list, and its name. An empty name leaves the old one.
    pub fn set_smart(&mut self, id: &str, s: Smart, name: &str) {
        let name = clean(name);
        match self.find(id) { Some(Node { name: old, what: What::Smart(o), .. }) if *o != s || !name.is_empty() && *old != name => { let w = format!("Changing “{old}”"); self.note(w); } _ => return }
        if let Some(Node { name: old, what: What::Smart(o), .. }) = self.find_mut(id) { *o = s; if !name.is_empty() { *old = name; } }
    }

    fn know(&mut self, r: &Row, mine: bool) {
        let old = self.songs.get(&path_key(&r.path));
        let (was, added) = old.map_or((false, 0), |o| (o.mine, o.added));
        let added = if r.added > 0 { r.added } else if added > 0 { added } else { today() };
        self.songs.insert(path_key(&r.path), Song { path: r.path.clone(), title: r.title.clone(), artist: r.artist.clone(), key: r.key.clone(), genre: r.genre.clone(), bpm: r.bpm, length: r.length, year: r.year, rating: r.rating, added, mine: mine || was });
    }
    /// Adds tracks to a playlist, before this position or at the end. Tracks that
    /// are in it already are left out. Returns how many were new.
    pub fn put_in(&mut self, id: &str, rows: &[Row], before: Option<usize>) -> usize {
        let Some(Node { name, what: What::List(l), .. }) = self.find(id) else { return 0 };
        let mut have: HashSet<String> = l.iter().map(|p| path_key(p)).collect();
        let new: Vec<&Row> = rows.iter().filter(|r| !r.path.is_empty() && have.insert(path_key(&r.path))).collect();
        if new.is_empty() { return 0; }
        let w = format!("Adding {} to “{name}”", tracks(new.len()));
        self.note(w);
        for r in &new { self.know(r, false); }
        if let Some(Node { what: What::List(l), .. }) = self.find_mut(id) { let i = before.unwrap_or(l.len()).min(l.len()); l.splice(i..i, new.iter().map(|r| r.path.clone())); }
        new.len()
    }
    /// Takes the tracks at these positions out of a playlist.
    pub fn take_out(&mut self, id: &str, at: &HashSet<usize>) {
        let Some(Node { name, what: What::List(l), .. }) = self.find(id) else { return };
        let n = at.iter().filter(|i| **i < l.len()).count();
        if n == 0 { return; }
        let w = format!("Removing {} from “{name}”", tracks(n));
        self.note(w);
        if let Some(Node { what: What::List(l), .. }) = self.find_mut(id) { let mut i = 0; l.retain(|_| { i += 1; !at.contains(&(i - 1)) }); }
    }
    /// Moves tracks within a playlist, to before this position. Returns where they are now.
    pub fn reorder(&mut self, id: &str, at: &HashSet<usize>, before: usize) -> std::ops::Range<usize> {
        let Some(Node { name, what: What::List(l), .. }) = self.find(id) else { return 0..0 };
        let (mut moved, mut rest, mut to) = (vec![], vec![], 0);
        for (i, p) in l.iter().enumerate() { if i == before { to = rest.len(); } if at.contains(&i) { moved.push(p.clone()); } else { rest.push(p.clone()); } }
        if before >= l.len() { to = rest.len(); }
        let n = moved.len();
        rest.splice(to..to, moved);
        if rest != *l {
            let w = format!("Reordering “{name}”");
            self.note(w);
            if let Some(Node { what: What::List(l), .. }) = self.find_mut(id) { *l = rest; }
        }
        to..to + n
    }
    /// Files of your own for the collection. Returns how many were new.
    pub fn add_songs(&mut self, rows: &[Row]) -> usize {
        let new: Vec<&Row> = rows.iter().filter(|r| !self.song(&r.path).map_or(false, |s| s.mine)).collect();
        if new.is_empty() { return 0; }
        self.note(format!("Adding {} to the collection", tracks(new.len())));
        for r in &new { self.know(r, true); }
        new.len()
    }
    /// Out of the collection and all lists. The files stay where they are.
    pub fn forget(&mut self, paths: &[String]) {
        let keys: HashSet<String> = paths.iter().map(|p| path_key(p)).collect();
        self.note(format!("Removing {} from the collection", tracks(keys.len())));
        self.songs.retain(|k, _| !keys.contains(k));
        fn go(l: &mut [Node], keys: &HashSet<String>) { for n in l { match &mut n.what { What::Folder(c) => go(c, keys), What::List(s) => s.retain(|p| !keys.contains(&path_key(p))), _ => {} } } }
        go(&mut self.lists, &keys);
    }
    /// The paths of a playlist, in order.
    pub fn paths(&self, id: &str) -> Result<&[String]> { match self.find(id) { Some(Node { what: What::List(l), .. }) => Ok(l), _ => bail!("This playlist does not exist any more.") } }
}
pub fn tracks(n: usize) -> String { if n == 1 { "1 track".into() } else { format!("{n} tracks") } }

impl Song {
    /// As a line of the track list. The id says that no other library knows it.
    pub fn row(&self) -> Row {
        Row { id: format!("file:{}", path_key(&self.path)), title: self.title.clone(), artist: self.artist.clone(), key: self.key.clone(), genre: self.genre.clone(), bpm: self.bpm, length: self.length, year: self.year, rating: self.rating, added: self.added, path: self.path.clone(), ..Default::default() }
    }
}

/// All music files in these files and folders, without going round in circles.
pub fn music_in(paths: &[PathBuf]) -> Vec<PathBuf> {
    fn go(p: &Path, v: &mut Vec<PathBuf>, depth: usize) {
        if p.is_dir() {
            if depth > 24 { return; }
            let mut l: Vec<PathBuf> = std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).collect();
            l.sort();
            for x in l { go(&x, v, depth + 1); }
        // Macs leave "._" files behind on sticks, which are not music.
        } else if crate::tags::is_music(p) && !p.file_name().map_or(true, |n| n.to_string_lossy().starts_with("._")) { v.push(p.to_path_buf()); }
    }
    let mut v = vec![];
    for p in paths { go(p, &mut v, 0); }
    v
}
/// A file as a line of the track list, from its tags.
pub fn from_file(p: &Path) -> Row {
    let t = crate::tags::read(p);
    Song { path: p.to_string_lossy().into_owned(), title: t.title, artist: t.artist, key: t.key, genre: t.genre, bpm: t.bpm, length: t.length.round() as i64, year: t.year, added: today(), ..Default::default() }.row()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(p: &str) -> Row { Row { id: p.into(), path: format!("E:/Musik/{p}.mp3"), title: p.into(), ..Default::default() } }
    fn at(folder: &str) -> Place { Place { folder: Some(folder.into()), before: None } }
    fn names(o: &Own, id: &str) -> String { o.paths(id).unwrap().iter().map(|p| p.trim_start_matches("E:/Musik/").trim_end_matches(".mp3").to_string()).collect::<Vec<_>>().join("") }
    fn dir(n: &str) -> PathBuf { let d = std::env::temp_dir().join(format!("spectredeck-own-{n}-{}", std::process::id())); let _ = std::fs::remove_dir_all(&d); std::fs::create_dir_all(&d).unwrap(); d }

    #[test]
    fn lists_are_kept_and_every_change_can_be_taken_back() {
        let d = dir("keep");
        let mut o = Own::open(&d);
        assert!(o.is_empty());
        let f = o.add("Sets", What::Folder(vec![]), &Place::default());
        let l = o.add("Friday", What::List(vec![]), &at(&f));
        assert_eq!(o.put_in(&l, &[row("a"), row("b"), row("c"), row("a")], None), 3);
        assert_eq!(o.put_in(&l, &[row("b"), row("d")], Some(1)), 1, "what is there stays there");
        assert_eq!(names(&o, &l), "adbc");
        // The same file, as VirtualDJ writes it.
        assert_eq!(o.put_in(&l, &[Row { path: "E:\\Musik\\A.mp3".into(), ..row("a") }], None), 0);
        assert_eq!(o.reorder(&l, &[0, 2].into(), 4), 2..4);
        assert_eq!(names(&o, &l), "dcab");
        assert_eq!(o.reorder(&l, &[3].into(), 0), 0..1);
        assert_eq!(names(&o, &l), "bdca");
        o.take_out(&l, &[1, 9].into());
        assert_eq!(names(&o, &l), "bca");
        o.save();
        let mut o = Own::open(&d);
        assert_eq!((names(&o, &l).as_str(), o.playlists()), ("bca", vec![(l.clone(), "Sets / Friday".to_string())]));
        assert_eq!(o.song("e:/musik/B.mp3").unwrap().title, "b");
        // Tracks no list needs any more are not kept.
        assert!(o.song("E:/Musik/d.mp3").is_none());
        assert_eq!(o.delete(&f).as_deref(), Some("Sets"));
        assert!(o.lists().is_empty());
        assert_eq!(o.undo().as_deref(), Some("Deleting “Sets”"));
        assert_eq!(names(&o, &l), "bca");
        assert!(o.undo().is_none());
        // New ones never get the id of an old one.
        assert_ne!(o.add("x", What::List(vec![]), &Place::default()), l);
        let _ = std::fs::remove_dir_all(d);
    }
    #[test]
    fn the_tree_can_be_rearranged_but_not_tied_into_a_knot() {
        let mut o = Own::default();
        let a = o.add("A", What::Folder(vec![]), &Place::default());
        let b = o.add("B", What::Folder(vec![]), &at(&a));
        let l = o.add("L", What::List(vec!["x".into()]), &at(&b));
        let m = o.add("M", What::List(vec![]), &Place::default());
        assert!(!o.move_to(&a, &at(&b)) && !o.move_to(&a, &at(&a)) && !o.move_to(&a, &at(&l)) && !o.move_to("nothing", &at(&a)));
        assert!(o.move_to(&m, &Place { folder: Some(b.clone()), before: Some(l.clone()) }));
        let What::Folder(c) = &o.find(&b).unwrap().what else { panic!() };
        assert_eq!(c.iter().map(|n| n.name.as_str()).collect::<String>(), "ML");
        assert!(o.move_to(&b, &Place { folder: None, before: Some(a.clone()) }));
        assert_eq!(o.lists().iter().map(|n| n.name.as_str()).collect::<String>(), "BA");
        let c = o.copy(&b).unwrap();
        assert_eq!(o.lists().iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), ["B", "B copy", "A"]);
        // The copy is one of its own, down to the last list.
        let What::Folder(x) = &o.find(&c).unwrap().what else { panic!() };
        let inner = x[1].id.clone();
        o.put_in(&inner, &[row("y")], None);
        assert_eq!((o.paths(&inner).unwrap().len(), o.paths(&l).unwrap().len()), (2, 1));
        o.rename(&c, "  New\nname "); assert_eq!(o.find(&c).unwrap().name, "Newname");
        o.rename(&c, "   "); assert_eq!(o.find(&c).unwrap().name, "Newname");
    }
    #[test]
    fn a_damaged_file_costs_nothing() {
        let d = dir("damage");
        let mut o = Own::open(&d);
        let l = o.add("Friday", What::List(vec![]), &Place::default());
        o.put_in(&l, &[row("a")], None); o.save();
        let _ = Own::open(&d);
        std::fs::write(d.join("library.json"), b"{\"version\":1,\"next\":").unwrap();
        let mut o = Own::open(&d);
        assert!(o.trouble.is_some());
        assert_eq!(names(&o, &l), "a");
        assert_eq!(std::fs::read_dir(&d).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains("damaged")).count(), 1);
        o.save();
        assert!(Own::open(&d).trouble.is_none());
        let _ = std::fs::remove_dir_all(d);
    }
    #[test]
    fn smart_lists_name_themselves() {
        let t = |of, not, text: &str| Rule::Text { of, not, text: text.into() };
        let mut s = Smart { any: false, rules: vec![t(Word::Genre, false, "drum"), Rule::Between { of: Number::Bpm, from: 170.0, to: 176.0 }, t(Word::Title, true, "remix"), t(Word::Artist, false, " ")] };
        assert_eq!(s.name(crate::keys::Style::Camelot), "Drum, 170–176 BPM, not “remix”");
        s = Smart { any: true, rules: vec![Rule::Key { key: "8A".into(), steps: 1 }, Rule::Between { of: Number::Rating, from: 4.0, to: 5.0 }] };
        assert_eq!(s.name(crate::keys::Style::Library), "8A ±1 or 4+ stars");
        assert_eq!(Smart::default().name(crate::keys::Style::Camelot), "");
    }
    #[test]
    fn smart_lists_find_what_they_say() {
        let r = |title: &str, bpm: f64, key: &str, genre: &str, folder: &str, added: i64| Row { title: title.into(), bpm, key: key.into(), genre: genre.into(), path: format!("E:\\Musik\\{folder}\\{title}.mp3"), added, length: 300, ..Default::default() };
        let all = [r("One", 128.0, "8A", "House", "house", 100), r("Two", 173.996, "Am", "", "dnb2026", 99), r("Three", 0.0, "", "Techno", "techno", 0), r("Four", 140.0, "9A", "Dubstep", "house", 50)];
        let hot = |r: &Row| r.title == "Four";
        let find = |any: bool, rules: Vec<Rule>| { let s = Smart { any, rules }; all.iter().filter(|r| s.fits(r, 101, &hot)).map(|r| r.title.as_str()).collect::<Vec<_>>().join(" ") };
        let text = |of, not, t: &str| Rule::Text { of, not, text: t.into() };
        assert_eq!(find(false, vec![]), "One Two Three Four");
        assert_eq!(find(false, vec![text(Word::Folder, false, "HOUSE")]), "One Four");
        assert_eq!(find(false, vec![text(Word::Folder, false, "house"), text(Word::Genre, true, "house")]), "Four");
        assert_eq!(find(true, vec![text(Word::Genre, false, "techno"), text(Word::Title, false, "two")]), "Two Three");
        assert_eq!(find(false, vec![text(Word::Anywhere, false, "dnb")]), "Two");
        assert_eq!(find(false, vec![Rule::Between { of: Number::Bpm, from: 174.0, to: 176.0 }]), "Two");
        assert_eq!(find(false, vec![Rule::Between { of: Number::Bpm, from: 0.0, to: 400.0 }]), "One Two Four", "an unknown tempo is no tempo");
        // However the key is written.
        assert_eq!(find(false, vec![Rule::Key { key: "8A".into(), steps: 0 }]), "One Two");
        assert_eq!(find(false, vec![Rule::Key { key: "Am".into(), steps: 1 }]), "One Two Four");
        assert_eq!(find(false, vec![Rule::Recent { days: 2 }]), "One Two");
        assert_eq!(find(false, vec![Rule::HotCues { any: false }]), "One Two Three");
        assert_eq!(find(false, vec![text(Word::Title, false, "  ")]), "One Two Three Four", "not filled in yet");
    }
}
