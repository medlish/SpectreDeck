//! Read-only import of a VirtualDJ library. VirtualDJ keeps everything in a plain
//! `database.xml` (no key, unlike rekordbox): one `<Song>` per track, carrying
//! `<Tags>`, `<Scan>`, `<Infos>` and a list of `<Poi>` for cues, loops and the
//! beatgrid anchor. Playlists are `.vdjfolder` files under the `Folders` directory
//! beside it. SpectreDeck never writes to any of it.
use crate::library::{Job, Mark, Playlist, Row, Source};
use crate::model::*;
use anyhow::{Context, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use xml::reader::{EventReader, XmlEvent};

/// One point of interest inside a song: a cue, a loop, or the beatgrid anchor.
struct Poi {
    pos: f64,
    kind: String,
    num: Option<i64>,
    name: String,
    /// A loop's length in beats, when the point is a loop.
    size: Option<f64>,
    /// The pad colour, when VirtualDJ gave one.
    color: Option<[u8; 3]>,
}

struct Song {
    title: String,
    artist: String,
    key: String,
    genre: String,
    year: i64,
    rating: i64,
    /// Day it was first seen, counted from 1970.
    added: i64,
    bpm: f64,
    length: f64,
    /// The downbeat anchor, in seconds, from the Scan — where a beat sits.
    phase: Option<f64>,
    /// A constant-tempo track's locked beat period, in seconds.
    rigid: Option<f64>,
    /// A variable-tempo track's full beatgrid string, when the Scan carries one.
    grid_raw: Option<String>,
    pois: Vec<Poi>,
}

pub struct Vdj {
    home: PathBuf,
    songs: HashMap<String, Song>,
    /// File order, so the whole-collection list reads as VirtualDJ wrote it.
    order: Vec<String>,
}

/// VirtualDJ stores BPM as the time between two beats, in seconds; 0.46875 → 128.
fn bpm_of(period: f64) -> f64 { if period > 0.0 { 60.0 / period } else { 0.0 } }
fn num(s: &str) -> f64 { s.trim().parse().unwrap_or(0.0) }
/// VirtualDJ stores a cue colour as a packed 0xAARRGGBB integer.
fn argb(s: &str) -> Option<[u8; 3]> { let v: u32 = s.trim().parse().ok()?; Some([(v >> 16) as u8, (v >> 8) as u8, v as u8]) }

impl Vdj {
    pub fn open(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).with_context(|| format!("Cannot read {}", path.display()))?;
        let (songs, order) = parse(&text);
        Ok(Self { home: path.parent().unwrap_or(Path::new("")).to_path_buf(), songs, order })
    }
}

/// Parse a database.xml into songs keyed by file path, keeping the file's order.
fn parse(text: &str) -> (HashMap<String, Song>, Vec<String>) {
    let (mut songs, mut order): (HashMap<String, Song>, Vec<String>) = (HashMap::new(), vec![]);
    let (mut path, mut cur): (Option<String>, Option<Song>) = (None, None);
    for e in EventReader::from_str(text) {
        match e {
            Ok(XmlEvent::StartElement { name, attributes, .. }) => {
                let at = |k: &str| attributes.iter().find(|a| a.name.local_name == k).map(|a| a.value.clone());
                match name.local_name.as_str() {
                    "Song" => { path = at("FilePath"); cur = Some(Song { title: String::new(), artist: String::new(), key: String::new(), genre: String::new(), year: 0, rating: 0, added: 0, bpm: 0.0, length: 0.0, phase: None, rigid: None, grid_raw: None, pois: vec![] }); }
                    "Tags" => if let Some(s) = &mut cur {
                        if let Some(v) = at("Title") { s.title = v; }
                        if let Some(v) = at("Author") { s.artist = v; }
                        if let Some(v) = at("Genre") { s.genre = v; }
                        if let Some(v) = at("Year") { s.year = num(&v) as i64; }
                        if let Some(v) = at("Stars") { s.rating = (num(&v) as i64).clamp(0, 5); }
                        if let Some(v) = at("Key") { s.key = v; }
                        if let Some(v) = at("Bpm") { s.bpm = bpm_of(num(&v)); }
                    },
                    // The scan is the engine's own analysis, so it wins over the tag,
                    // and it carries the beatgrid: a phase, a locked period, or a full
                    // variable grid.
                    "Scan" => if let Some(s) = &mut cur {
                        if let Some(v) = at("Bpm") { s.bpm = bpm_of(num(&v)); }
                        if let Some(v) = at("Key") { s.key = v; }
                        s.phase = at("Phase").as_deref().map(num);
                        s.rigid = at("Rigid").as_deref().map(num).filter(|r| *r > 0.0);
                        s.grid_raw = at("BeatGrid").filter(|g| g.contains('['));
                    },
                    "Infos" => if let Some(s) = &mut cur {
                        if let Some(v) = at("SongLength") { s.length = num(&v); }
                        if let Some(v) = at("FirstSeen") { s.added = num(&v) as i64 / 86400; }
                    },
                    "Poi" => if let Some(s) = &mut cur {
                        s.pois.push(Poi {
                            pos: at("Pos").as_deref().map(num).unwrap_or(0.0),
                            kind: at("Type").unwrap_or_default(),
                            num: at("Num").and_then(|v| v.trim().parse().ok()),
                            name: at("Name").unwrap_or_default(),
                            size: at("Size").as_deref().map(num).filter(|s| *s > 0.0),
                            color: at("Color").as_deref().and_then(argb),
                        });
                    },
                    _ => {}
                }
            }
            Ok(XmlEvent::EndElement { name }) if name.local_name == "Song" => {
                if let (Some(p), Some(s)) = (path.take(), cur.take()) {
                    // Sampler instruments share the database but are not tracks.
                    if !p.to_lowercase().ends_with(".vdjsample") {
                        if !songs.contains_key(&p) { order.push(p.clone()); }
                        songs.insert(p, s);
                    }
                }
            }
            Err(_) => break,
            _ => {}
        }
    }
    (songs, order)
}

/// A hot-cue slot from a POI's number, if it is one we can show (1..=HOTS).
fn slot_of(p: &Poi) -> Option<usize> { p.num.filter(|n| (1..=HOTS as i64).contains(n)).map(|n| (n - 1) as usize) }
/// Cues and loops are cues; the beatgrid anchor, automix markers and remix/stem
/// points are not.
fn is_cue(p: &Poi) -> bool { !matches!(p.kind.as_str(), "beatgrid" | "automix" | "remix") }
/// Hot cues get a steady blue, memory cues the same red the rest of SpectreDeck uses.
/// VirtualDJ's own cue-colour encoding isn't documented, so we don't guess it.
const HOT_RGB: [u8; 3] = [48, 90, 255];
const MEM_RGB: [u8; 3] = [255, 59, 48];

impl Song {
    fn row(&self, path: &str) -> Row {
        let title = if self.title.trim().is_empty() { stem(path) } else { self.title.clone() };
        // The average of a wild grid is nobody's tempo. If tracks are to have one, it is
        // measured like that of a track without any.
        let bpm = if crate::analysis::STEADY.load(std::sync::atomic::Ordering::Relaxed) && crate::analysis::wanted(self.length) && self.grid_raw.is_some() && self.grid().map_or(false, |g| g.line.is_none()) { 0.0 } else { self.bpm };
        Row { id: path.into(), title, artist: self.artist.clone(), key: self.key.clone(), bpm, length: self.length as i64, path: path.into(), genre: self.genre.clone(), year: self.year, rating: self.rating, added: self.added, ..Default::default() }
    }
    /// The beatgrid VirtualDJ stored: a full variable grid when it analysed one,
    /// else a steady grid from the BPM anchored at the stored phase. None when the
    /// track was never analysed (`run` then takes a phase from the audio).
    fn grid(&self) -> Option<Grid> {
        if let Some(raw) = &self.grid_raw {
            let beats = parse_grid(raw);
            if beats.len() >= 2 { return Some(Grid::new(beats, 1)); }
        }
        let phase = self.phase?;
        if self.bpm <= 0.0 { return None; }
        let period = self.rigid.unwrap_or(60.0 / self.bpm);
        let len = if self.length > 1.0 { self.length } else { 600.0 };
        Some(Grid::constant(60.0 / period, phase.rem_euclid(period), len))
    }
    /// Cues for the loaded deck: hot cues in their slots, everything else a memory cue.
    /// A loop's length is stored in beats, so it needs the BPM to become an end time.
    fn cues(&self) -> ([Option<HotCue>; HOTS], Vec<Mem>, [String; HOTS]) {
        let (mut hot, mut mem, mut names) = ([None; HOTS], vec![], <[String; HOTS]>::default());
        let period = if self.bpm > 0.0 { 60.0 / self.bpm } else { 0.0 };
        for p in self.pois.iter().filter(|p| is_cue(p)) {
            let start = p.pos.max(0.0);
            let end = (p.kind == "loop" && period > 0.0).then(|| p.size.map(|b| start + b * period)).flatten();
            match slot_of(p) {
                Some(i) => { names[i] = clean(&p.name); hot[i] = Some(HotCue { start, end, rgb: p.color.unwrap_or(HOT_RGB), spot: None }); }
                None => mem.push(Mem { start, end, name: clean(&p.name) }),
            }
        }
        (hot, mem, names)
    }
    /// Cues for the marks under a browser row.
    fn marks(&self) -> Vec<Mark> {
        self.pois.iter().filter(|p| is_cue(p)).map(|p| {
            let slot = slot_of(p);
            Mark { slot, start: p.pos.max(0.0), rgb: p.color.unwrap_or(if slot.is_some() { HOT_RGB } else { MEM_RGB }), name: clean(&p.name) }
        }).collect()
    }
}

fn stem(path: &str) -> String { Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default() }
/// Tidy a cue name: drop control characters and cap the length, so a mangled name
/// (VirtualDJ keeps whatever was typed) can't spill across the waveform.
fn clean(s: &str) -> String { s.chars().filter(|c| !c.is_control()).collect::<String>().trim().chars().take(32).collect() }

/// VirtualDJ's variable beatgrid, `9813[time:beats,period]…`: each bracket a run of
/// `beats` beats from `time` to the next anchor. We interpolate the beat times, which
/// also covers a segment that leaves its period out.
fn parse_grid(raw: &str) -> Vec<f64> {
    let anchors: Vec<(f64, i64)> = raw.split('[').skip(1).filter_map(|seg| {
        let mut it = seg.split(']').next()?.split([':', ',']);
        let t: f64 = it.next()?.trim().parse().ok()?;
        let n: i64 = it.next().and_then(|v| v.trim().parse().ok()).unwrap_or(0);
        Some((t, n))
    }).collect();
    let mut beats = vec![];
    for w in anchors.windows(2) {
        let ((t, n), (t2, _)) = (w[0], w[1]);
        if n > 0 && t2 > t { for j in 0..n { beats.push(t + j as f64 * (t2 - t) / n as f64); } }
    }
    if let Some((t, _)) = anchors.last() { beats.push(*t); }
    beats.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    beats
}
/// A row for a playlist entry whose file isn't in the database (still playable).
fn bare_row(path: &str) -> Row { Row { id: path.into(), title: stem(path), path: path.into(), ..Default::default() } }

impl Source for Vdj {
    fn name(&self) -> &'static str { "VirtualDJ" }
    fn playlists(&self) -> Result<Vec<Playlist>> { Ok(folders(&self.home.join("Folders"), 0)) }

    fn tracks(&self, playlist: Option<&str>) -> Result<Vec<Row>> {
        Ok(match playlist {
            None => self.order.iter().map(|p| self.songs[p].row(p)).collect(),
            Some(file) => playlist_songs(Path::new(file)).into_iter().map(|p| self.songs.get(&p).map_or_else(|| bare_row(&p), |s| s.row(&p))).collect(),
        })
    }

    fn all_cues(&self) -> Result<HashMap<String, Vec<Mark>>> {
        Ok(self.songs.iter().map(|(p, s)| (p.clone(), s.marks())).filter(|(_, m)| !m.is_empty()).collect())
    }

    fn prepare(&self, row: &Row) -> Result<Job> {
        let s = self.songs.get(&row.path);
        // VirtualDJ's own grid when it analysed one; otherwise `run` finds a phase from
        // the audio using the BPM.
        let grid = s.and_then(|s| s.grid());
        let (hot, memory, names) = s.map(|s| s.cues()).unwrap_or_default();
        Ok(Job::with(row.clone(), grid, hot, memory, names))
    }

    fn thumb(&self, row: &Row) -> (crate::thumbs::WaveSrc, Option<PathBuf>) {
        // VirtualDJ ships no waveform we read, so waveform and artwork come from the
        // music file itself, like those of a dropped file.
        (crate::thumbs::WaveSrc::Audio(PathBuf::from(&row.path), row.length), Some(PathBuf::from(&row.path)))
    }
}

/// The playlist tree under VirtualDJ's `Folders` directory: each subdirectory a
/// folder, each `.vdjfolder` a playlist. A filter folder is a saved query, not a
/// fixed list, so it is marked smart and loads nothing.
fn folders(dir: &Path, depth: usize) -> Vec<Playlist> {
    if depth > 16 { return vec![]; }
    let Ok(rd) = std::fs::read_dir(dir) else { return vec![] };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    let mut out = vec![];
    for e in entries {
        let p = e.path();
        if p.is_dir() {
            out.push(Playlist { id: p.to_string_lossy().into(), name: e.file_name().to_string_lossy().into(), folder: true, smart: false, children: folders(&p, depth + 1) });
        } else if p.extension().is_some_and(|x| x == "vdjfolder") {
            let smart = std::fs::read_to_string(&p).map_or(false, |t| t.contains("<filter"));
            out.push(Playlist { id: p.to_string_lossy().into(), name: stem(&p.to_string_lossy()), folder: false, smart, children: vec![] });
        }
    }
    out
}

/// The track paths listed in a `.vdjfolder` file (`<song path="…"/>` entries).
fn playlist_songs(file: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(file) else { return vec![] };
    let mut out = vec![];
    for e in EventReader::from_str(text.as_str()) {
        if let Ok(XmlEvent::StartElement { name, attributes, .. }) = e {
            if name.local_name == "song" {
                if let Some(a) = attributes.iter().find(|a| a.name.local_name == "path") { out.push(a.value.clone()); }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // Shaped like the real thing: cues carry Type="cue", loops a beat Size, colours a
    // packed ARGB integer, and remix/automix points sit alongside but are not cues.
    const DB: &str = r#"<VirtualDJ_Database Version="2026">
 <Song FilePath="C:\Music\A &amp; B.mp3" FileSize="100">
  <Tags Author="A &amp; B" Title="Song One" Key="Am" Bpm="0.5" />
  <Scan Bpm="0.46875" Key="8A" Phase="0.1" Rigid="0.46875" />
  <Infos SongLength="180.5" />
  <Poi Pos="15.9" Num="1" Name="Intro" Color="4283479295" Type="cue" />
  <Poi Pos="60.0" Num="2" Name="Drop" Type="cue" />
  <Poi Pos="-0.02" Num="5" Type="cue" />
  <Poi Pos="30.0" Num="3" Size="8.0" Type="loop" />
  <Poi Pos="90.0" Name="memo" Type="cue" />
  <Poi Pos="120.0" Type="remix" />
  <Poi Pos="3.72" Type="automix" Point="realStart" />
 </Song>
 <Song FilePath="C:\Music\clap.vdjsample" FileSize="10">
  <Scan Bpm="0.5" />
 </Song>
</VirtualDJ_Database>"#;

    #[test]
    fn parses_tags_scan_and_skips_samples() {
        let (songs, order) = parse(DB);
        assert_eq!(order.len(), 1, "the .vdjsample is not a track");
        let s = &songs["C:\\Music\\A & B.mp3"];
        assert_eq!((s.title.as_str(), s.artist.as_str()), ("Song One", "A & B"), "entities are decoded");
        assert!((s.bpm - 128.0).abs() < 0.01, "the scan period 0.46875 beats the tag's 0.5");
        assert_eq!(s.key, "8A", "the scan key wins");
        assert!((s.length - 180.5).abs() < 1e-9);
    }

    #[test]
    fn hot_cues_loops_colours_and_memory() {
        let s = &parse(DB).0["C:\\Music\\A & B.mp3"];
        let (hot, mem, names) = s.cues();
        assert!(hot[0].is_some() && hot[1].is_some() && hot[2].is_some() && hot[4].is_some() && hot[3].is_none());
        assert!((hot[0].unwrap().start - 15.9).abs() < 1e-9 && names[1] == "Drop");
        assert_eq!(hot[0].unwrap().rgb, [80, 180, 255], "the ARGB colour is decoded");
        assert_eq!(hot[2].unwrap().end, Some(30.0 + 8.0 * 60.0 / 128.0), "a loop's beat Size becomes an end time");
        assert_eq!(hot[4].unwrap().start, 0.0, "a slightly-negative cue is clamped to the start");
        assert_eq!(mem.len(), 1, "the point with no number is a memory cue");
        assert!((mem[0].start - 90.0).abs() < 1e-9);
    }

    #[test]
    fn remix_and_automix_points_are_not_cues() {
        let m = parse(DB).0["C:\\Music\\A & B.mp3"].marks();
        assert_eq!(m.len(), 5, "four numbered plus one memory; remix and automix excluded");
        assert_eq!(m.iter().filter(|x| x.slot.is_some()).count(), 4);
        assert!(!m.iter().any(|x| (x.start - 120.0).abs() < 1e-9 || (x.start - 3.72).abs() < 1e-9));
    }

    #[test]
    fn open_dispatches_to_virtualdj_by_content() {
        let dir = std::env::temp_dir().join(format!("sd-vdj-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("database.xml");
        std::fs::write(&f, DB).unwrap();
        let src = crate::library::open(&f, "").unwrap();
        assert_eq!(src.tracks(None).unwrap().len(), 1);
        assert_eq!(src.all_cues().unwrap().values().next().unwrap().len(), 5);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn grid_from_scan_phase_and_rigid() {
        let g = parse(DB).0["C:\\Music\\A & B.mp3"].grid().unwrap();
        let period = 60.0 / 128.0;
        assert!((g.beats[1] - g.beats[0] - period).abs() < 1e-6, "beats one stored period apart");
        assert!(g.beats.iter().any(|b| (b - 0.1).abs() < 1e-6), "a beat sits on the stored phase");
    }

    #[test]
    fn variable_beatgrid_interpolates() {
        let beats = parse_grid("9813[1.0:2,0.5][2.0:1,0.5][2.5:0]");
        assert_eq!(beats.len(), 4);
        for (b, want) in beats.iter().zip([1.0, 1.5, 2.0, 2.5]) { assert!((b - want).abs() < 1e-9, "{beats:?}"); }
    }

    /// Runs over a real database.xml when SPECTREDECK_VDJ_DB points at one.
    #[test]
    fn reads_a_real_library() {
        let Ok(p) = std::env::var("SPECTREDECK_VDJ_DB") else { return };
        let v = Vdj::open(Path::new(&p)).unwrap();
        let rows = v.tracks(None).unwrap();
        let cues = v.all_cues().unwrap();
        let marks: usize = cues.values().map(|m| m.len()).sum();
        let no_bpm = rows.iter().filter(|r| r.bpm <= 0.0).count();
        let gridded = rows.iter().filter(|r| v.prepare(r).unwrap().grid.is_some()).count();
        let bad_slot = cues.values().flatten().filter(|m| m.slot.map_or(false, |s| s >= HOTS)).count();
        eprintln!("{} tracks, {} with cues, {marks} marks, {no_bpm} without bpm, {gridded} with a beatgrid", rows.len(), cues.len());
        assert!(!rows.is_empty() && bad_slot == 0);
    }

    #[test]
    fn a_playlist_lists_its_songs() {
        let dir = std::env::temp_dir().join(format!("sd-vdjf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("Set.vdjfolder");
        std::fs::write(&f, "<virtualFolder>\n <song path=\"C:\\Music\\A &amp; B.mp3\" />\n</virtualFolder>").unwrap();
        assert_eq!(playlist_songs(&f), vec!["C:\\Music\\A & B.mp3".to_string()]);
        std::fs::remove_dir_all(&dir).ok();
    }
}
