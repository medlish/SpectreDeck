//! Everything the browser shows: SpectreDeck's own library, together with the one
//! of rekordbox or VirtualDJ, if there is one.
use crate::{analysis, book::path_key, cues, library::{Job, Mark, Row, Source}, own::{self, Own, What}, thumbs::WaveSrc};
use anyhow::Result;
use std::{collections::HashMap, path::{Path, PathBuf}};

/// A track's tempo as we show it. Your own correction counts first; for loose
/// files, what we measured counts more than what someone wrote into the file.
pub fn tempo(r: &Row) -> f64 {
    if let Some(b) = analysis::fixed_bpm(&r.path) { return b; }
    if (r.bpm <= 0.0 || r.is_file()) && analysis::wanted(r.length as f64) { if let Some(b) = analysis::bpm(&r.path) { return b; } }
    r.bpm
}

#[derive(Default)]
pub struct Home { pub own: Own, src: Option<Box<dyn Source>>, marks: HashMap<String, Vec<Mark>>, all: Vec<Row>, at: HashMap<String, usize> }

impl Home {
    /// Takes over another program's library, or none.
    pub fn connect(&mut self, src: Option<Box<dyn Source>>) -> Result<()> {
        (self.marks, self.src) = (Default::default(), None);
        if let Some(s) = src { self.marks = s.all_cues().unwrap_or_default(); self.src = Some(s); }
        self.collect()
    }
    /// Puts the collection together: theirs, and what you added yourself.
    pub fn collect(&mut self) -> Result<()> {
        self.all = match &self.src { Some(s) => s.tracks(None)?, None => vec![] };
        self.at = self.all.iter().enumerate().map(|(i, r)| (path_key(&r.path), i)).collect();
        let mut mine: Vec<Row> = self.own.mine().filter(|s| !self.at.contains_key(&path_key(&s.path))).map(|s| s.row()).collect();
        mine.sort_by_cached_key(|r| (r.artist.to_lowercase(), r.title.to_lowercase()));
        for r in mine { self.at.insert(path_key(&r.path), self.all.len()); self.all.push(r); }
        Ok(())
    }
    pub fn src(&self) -> Option<&dyn Source> { self.src.as_deref() }
    pub fn is_empty(&self) -> bool { self.src.is_none() && self.own.is_empty() }
    pub fn all(&self) -> &[Row] { &self.all }
    pub fn row(&self, path: &str) -> Option<&Row> { self.at.get(&path_key(path)).map(|i| &self.all[*i]) }

    /// The tracks of a list, or of the whole collection.
    pub fn tracks(&self, list: Option<&str>) -> Result<Vec<Row>> {
        let Some(id) = list else { return Ok(self.all.clone()) };
        match self.own.find(id).map(|n| &n.what) {
            Some(What::Smart(s)) => Ok(self.fitting(s)),
            Some(What::List(l)) => Ok(l.iter().map(|p| self.row(p).cloned().or_else(|| self.own.song(p).map(|s| s.row())).unwrap_or_else(|| own::Song { path: p.clone(), title: p.clone(), ..Default::default() }.row())).collect()),
            Some(What::Folder(_)) => Ok(vec![]),
            None => match &self.src { Some(s) => s.tracks(Some(id)), None => Ok(vec![]) },
        }
    }
    /// What a smart list finds.
    pub fn fitting(&self, s: &own::Smart) -> Vec<Row> {
        let (today, hot) = (own::today(), |r: &Row| self.marks(r).iter().any(|m| m.slot.is_some()));
        self.all.iter().filter(|r| s.fits(&Row { bpm: tempo(r), ..(*r).clone() }, today, &hot)).cloned().collect()
    }
    /// Yours, if you changed any; otherwise the ones of its library.
    pub fn marks(&self, r: &Row) -> Vec<Mark> { cues::marks(&r.path).or_else(|| self.marks.get(&r.id).cloned()).unwrap_or_default() }
    pub fn prepare(&self, r: &Row) -> Result<Job> {
        match &self.src { Some(s) if !r.is_file() => s.prepare(r), _ => Ok(Job::for_row(r.clone())) }
    }
    pub fn thumb(&self, r: &Row) -> (WaveSrc, Option<PathBuf>) {
        match &self.src { Some(s) if !r.is_file() => s.thumb(r), _ => (WaveSrc::Audio(PathBuf::from(&r.path), r.length), Some(Path::new(&r.path).into())) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::own::{Place, Smart};
    struct Fake;
    impl Source for Fake {
        fn name(&self) -> &'static str { "Fake" }
        fn playlists(&self) -> Result<Vec<crate::library::Playlist>> { Ok(vec![]) }
        fn tracks(&self, l: Option<&str>) -> Result<Vec<Row>> { let r = |i: &str| Row { id: i.into(), title: format!("T{i}"), path: format!("E:/M/{i}.mp3"), ..Default::default() }; Ok(if l == Some("7") { vec![r("2")] } else { vec![r("1"), r("2")] }) }
        fn all_cues(&self) -> Result<HashMap<String, Vec<Mark>>> { Ok([("2".to_string(), vec![Mark { slot: Some(0), start: 1.0, rgb: [0; 3], name: String::new() }])].into()) }
        fn prepare(&self, r: &Row) -> Result<Job> { Ok(Job::for_row(r.clone())) }
        fn thumb(&self, _: &Row) -> (WaveSrc, Option<PathBuf>) { (WaveSrc::None, None) }
    }
    #[test]
    fn both_libraries_are_one() {
        let mut h = Home::default();
        assert!(h.is_empty());
        let file = |p: &str| own::Song { path: p.into(), title: "Loose".into(), ..Default::default() }.row();
        // The second one rekordbox knows as well.
        h.own.add_songs(&[file("E:\\M\\x.mp3"), file("E:\\M\\1.mp3")]);
        h.connect(Some(Box::new(Fake))).unwrap();
        let titles = |v: Vec<Row>| v.into_iter().map(|r| r.title).collect::<Vec<_>>().join(" ");
        assert_eq!(titles(h.tracks(None).unwrap()), "T1 T2 Loose");
        assert_eq!(titles(h.tracks(Some("7")).unwrap()), "T2");
        let l = h.own.add("Mix", What::List(vec![]), &Place::default());
        let all = h.tracks(None).unwrap();
        h.own.put_in(&l, &[all[2].clone(), all[1].clone()], None);
        assert_eq!(titles(h.tracks(Some(&l)).unwrap()), "Loose T2");
        assert_eq!(h.tracks(Some(&l)).unwrap()[1].id, "2", "with rekordbox's cues and grid");
        let s = h.own.add("Cues", What::Smart(Smart { any: false, rules: vec![own::Rule::HotCues { any: true }] }), &Place::default());
        assert_eq!(titles(h.tracks(Some(&s)).unwrap()), "T2");
        // Without rekordbox, the list is still there and says what it holds.
        h.connect(None).unwrap();
        assert_eq!(titles(h.tracks(Some(&l)).unwrap()), "Loose T2");
        assert!(h.tracks(Some(&l)).unwrap()[1].is_file());
        assert_eq!(titles(h.tracks(None).unwrap()), "Loose Loose");
    }
}
