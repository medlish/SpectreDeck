//! Read-only access to the rekordbox library. Ported from RekordBoss
//! (Database.cs, PlaylistRepository.cs, CuePoint.cs, CueColorPalette.cs).
//! SpectreDeck never writes to rekordbox's files.
use crate::{anlz, beats, decode, model::*};
use anyhow::{bail, Context, Result};
use base64::Engine as _;
use rusqlite::{Connection, OpenFlags};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The key of rekordbox's library, if this program was built with one. The
/// source has none: see "Library key" in the README.
fn built_in_key() -> Option<String> {
    let b = base64::engine::general_purpose::STANDARD.decode(option_env!("SPECTREDECK_LIBRARY_KEY")?.trim()).ok()?;
    Some(b.into_iter().map(|x| (x ^ 0x5A) as char).collect())
}
/// Whether you have to enter the key yourself.
pub fn needs_key() -> bool { built_in_key().is_none() }

#[derive(Clone, Debug)]
pub struct Playlist { pub id: String, pub name: String, pub folder: bool, pub smart: bool, pub children: Vec<Playlist> }

#[derive(Clone, Debug, Default)]
pub struct Row {
    pub id: String, pub title: String, pub artist: String, pub key: String,
    pub bpm: f64, pub length: i64, pub path: String, pub anlz: String, pub image: String,
    pub genre: String, pub year: i64, pub rating: i64, /** Day it was added, counted from 1970; 0 if unknown. */ pub added: i64,
}
impl Row {
    /// A loose file, which no library but ours knows.
    pub fn is_file(&self) -> bool { self.id.starts_with("file:") }
}

/// A cue in the track list: a hot cue with its number, or a memory cue.
#[derive(Clone, Debug)]
pub struct Mark { pub slot: Option<usize>, pub start: f64, pub rgb: [u8; 3], pub name: String }

/// A read-only music library SpectreDeck can browse and load from. rekordbox and
/// VirtualDJ each implement it; a new program is a new file, not a change here.
pub trait Source {
    /// Of the program it belongs to.
    fn name(&self) -> &'static str;
    /// The folder/playlist tree.
    fn playlists(&self) -> Result<Vec<Playlist>>;
    /// Rows of one playlist, or the whole collection when `None`.
    fn tracks(&self, playlist: Option<&str>) -> Result<Vec<Row>>;
    /// Every track's cues, for the marks under each row in the list.
    fn all_cues(&self) -> Result<std::collections::HashMap<String, Vec<Mark>>>;
    /// Everything needed to load a track, except the slow decoding.
    fn prepare(&self, row: &Row) -> Result<Job>;
    /// Where the browser thumbnail for a row's waveform and artwork come from.
    fn thumb(&self, row: &Row) -> (crate::thumbs::WaveSrc, Option<PathBuf>);
}

/// Open whichever library a file is: rekordbox's encrypted SQLite `master.db`, or a
/// VirtualDJ `database.xml`. The picker in Preferences takes either; we tell them
/// apart by content, because an XML file begins with `<` and the SQLite one does not.
pub fn open(path: &Path, key: &str) -> Result<Box<dyn Source>> {
    use std::io::Read;
    let mut head = [0u8; 8];
    std::fs::File::open(path).with_context(|| format!("Cannot open {}", path.display()))?.read(&mut head).ok();
    let start = head.as_slice().strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(head.as_slice());
    if start.first() == Some(&b'<') { Ok(Box::new(crate::vdj::Vdj::open(path)?)) }
    else { Ok(Box::new(Library::open(path, key)?)) }
}

/// "2025-05-09" as days since 1970.
fn day(s: &str) -> i64 { s.get(..10).and_then(|s| s.parse::<chrono::NaiveDate>().ok()).map_or(0, |d| d.signed_duration_since(chrono::NaiveDate::default()).num_days()) }

pub struct Library { db: Connection, share: PathBuf }

pub fn default_db() -> PathBuf {
    std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_default().join("Pioneer").join("rekordbox").join("master.db")
}

impl Library {
    /// `key` is what you entered; empty means the built-in one.
    pub fn open(path: &Path, key: &str) -> Result<Self> {
        if !path.is_file() { bail!("No rekordbox library at {}", path.display()); }
        let key = match key.trim() { "" => built_in_key().context("rekordbox encrypts its library. Enter the library key once to open it.")?, k => k.to_string() };
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        db.pragma_update(None, "key", key)?;
        db.busy_timeout(std::time::Duration::from_secs(2))?;
        db.query_row("SELECT count(*) FROM djmdContent", [], |r| r.get::<_, i64>(0))
            .context("The rekordbox library could not be unlocked. This needs rekordbox 6 or 7 and the right library key.")?;
        Ok(Self { db, share: path.parent().unwrap_or(Path::new("")).join("share") })
    }

    pub fn playlists(&self) -> Result<Vec<Playlist>> {
        let mut q = self.db.prepare("SELECT ID, Name, Attribute, ParentID FROM djmdPlaylist WHERE rb_local_deleted = 0 ORDER BY Seq, Name")?;
        let rows: Vec<(String, String, i64, String)> = q.query_map([], |r| {
            Ok((r.get(0)?, r.get::<_, Option<String>>(1)?.unwrap_or_default(), r.get::<_, Option<i64>>(2)?.unwrap_or(0), r.get::<_, Option<String>>(3)?.unwrap_or_default()))
        })?.collect::<rusqlite::Result<_>>()?;
        let known: std::collections::HashSet<&str> = rows.iter().map(|r| r.0.as_str()).collect();
        fn kids(rows: &[(String, String, i64, String)], parent: Option<&str>, known: &std::collections::HashSet<&str>, depth: usize) -> Vec<Playlist> {
            if depth > 32 { return vec![]; }
            rows.iter().filter(|r| match parent { Some(p) => r.3 == p, None => !known.contains(r.3.as_str()) }).map(|r| Playlist {
                id: r.0.clone(), name: r.1.clone(), folder: r.2 == 1, smart: r.2 == 4, children: kids(rows, Some(&r.0), known, depth + 1),
            }).collect()
        }
        Ok(kids(&rows, None, &known, 0))
    }

    /// Tracks of a playlist, or the whole collection.
    pub fn tracks(&self, playlist: Option<&str>) -> Result<Vec<Row>> {
        const COLS: &str = "c.ID, c.Title, a.Name, k.ScaleName, c.BPM, c.Length, c.FolderPath, c.AnalysisDataPath, c.ImagePath, g.Name, c.ReleaseYear, c.Rating, c.StockDate";
        const JOIN: &str = "LEFT JOIN djmdArtist a ON c.ArtistID = a.ID LEFT JOIN djmdKey k ON c.KeyID = k.ID LEFT JOIN djmdGenre g ON c.GenreID = g.ID";
        let read = |r: &rusqlite::Row| {
            let s = |i| r.get::<_, Option<String>>(i).map(|x| x.unwrap_or_default());
            Ok(Row { id: s(0)?, title: s(1)?, artist: s(2)?, key: s(3)?, bpm: r.get::<_, Option<i64>>(4)?.unwrap_or(0) as f64 / 100.0, length: r.get::<_, Option<i64>>(5)?.unwrap_or(0), path: s(6)?, anlz: s(7)?, image: s(8)?,
                genre: s(9)?, year: r.get::<_, Option<i64>>(10)?.unwrap_or(0), rating: r.get::<_, Option<i64>>(11)?.unwrap_or(0), added: day(&s(12)?) })
        };
        Ok(match playlist {
            Some(p) => self.db.prepare(&format!("SELECT {COLS} FROM djmdSongPlaylist sp JOIN djmdContent c ON sp.ContentID = c.ID {JOIN} WHERE sp.PlaylistID = ?1 AND sp.rb_local_deleted = 0 ORDER BY sp.TrackNo"))?
                .query_map([p], read)?.collect::<rusqlite::Result<_>>()?,
            None => self.db.prepare(&format!("SELECT {COLS} FROM djmdContent c {JOIN} WHERE c.rb_local_deleted = 0 ORDER BY a.Name, c.Title"))?
                .query_map([], read)?.collect::<rusqlite::Result<_>>()?,
        })
    }

    fn cues(&self, id: &str) -> Result<([Option<HotCue>; HOTS], Vec<Mem>, [String; HOTS])> {
        let mut q = self.db.prepare("SELECT InMsec, OutMsec, Kind, Color, ColorTableIndex, Comment FROM djmdCue WHERE rb_local_deleted = 0 AND ContentID = ?1 ORDER BY InMsec")?;
        let rows = q.query_map([id], |r| Ok((r.get::<_, Option<i64>>(0)?.unwrap_or(0), r.get::<_, Option<i64>>(1)?.unwrap_or(-1), r.get::<_, Option<i64>>(2)?.unwrap_or(0), r.get::<_, Option<i64>>(3)?.unwrap_or(-1), r.get::<_, Option<i64>>(4)?.unwrap_or(-1), r.get::<_, Option<String>>(5)?.unwrap_or_default())))?;
        let (mut hot, mut mem, mut names) = ([None; HOTS], vec![], <[String; HOTS]>::default());
        for r in rows {
            let (a, b, kind, color, idx, name) = r?;
            let start = a as f64 / 1000.0;
            // Kind 0 is a memory cue; 1-3 are A-C, 4 is skipped, 5-17 are D-P.
            let slot = match kind { 0 => { mem.push(Mem { start, end: (b > a).then_some(b as f64 / 1000.0), name: name.trim().into() }); continue } 1..=3 => kind - 1, 5..=17 => kind - 2, _ => continue };
            names[slot as usize] = name.trim().to_string();
            hot[slot as usize] = Some(HotCue { start, end: (b > a).then_some(b as f64 / 1000.0), rgb: cue_color(color, idx), spot: None });
        }
        Ok((hot, mem, names))
    }

    /// The cues of every track, for the track list.
    pub fn all_cues(&self) -> Result<std::collections::HashMap<String, Vec<Mark>>> {
        let mut q = self.db.prepare("SELECT ContentID, InMsec, Kind, Color, ColorTableIndex, Comment FROM djmdCue WHERE rb_local_deleted = 0 ORDER BY InMsec")?;
        let rows = q.query_map([], |r| Ok((r.get::<_, Option<String>>(0)?.unwrap_or_default(), r.get::<_, Option<i64>>(1)?.unwrap_or(0), r.get::<_, Option<i64>>(2)?.unwrap_or(0), r.get::<_, Option<i64>>(3)?.unwrap_or(-1), r.get::<_, Option<i64>>(4)?.unwrap_or(-1), r.get::<_, Option<String>>(5)?.unwrap_or_default())))?;
        let mut m: std::collections::HashMap<String, Vec<Mark>> = Default::default();
        for r in rows {
            let (id, at, kind, color, idx, name) = r?;
            let slot = match kind { 0 => None, 1..=3 => Some(kind as usize - 1), 5..=17 => Some(kind as usize - 2), _ => continue };
            m.entry(id).or_default().push(Mark { slot, start: at as f64 / 1000.0, rgb: if slot.is_some() { cue_color(color, idx) } else { [255, 59, 48] }, name: name.trim().into() });
        }
        Ok(m)
    }

    /// A file inside rekordbox's data folder, from a path as the database has it.
    pub fn shared(&self, p: &str) -> Option<PathBuf> { (!p.is_empty()).then(|| self.share.join(p.trim_start_matches(['/', '\\']))) }

    /// Everything needed to load a track, except the slow decoding.
    pub fn prepare(&self, row: &Row) -> Result<Job> {
        let (hot, memory, names) = self.cues(&row.id)?;
        let dat = (!row.anlz.is_empty()).then(|| self.share.join(row.anlz.trim_start_matches(['/', '\\'])));
        Ok(Job { row: row.clone(), dat, grid: None, hot, memory, names, art: self.shared(&row.image) })
    }
}

/// The rekordbox library as a `Source`. The methods above were tested on real
/// gear; this only exposes them through the shared trait.
impl Source for Library {
    fn name(&self) -> &'static str { "rekordbox" }
    fn playlists(&self) -> Result<Vec<Playlist>> { Library::playlists(self) }
    fn tracks(&self, playlist: Option<&str>) -> Result<Vec<Row>> { Library::tracks(self, playlist) }
    fn all_cues(&self) -> Result<std::collections::HashMap<String, Vec<Mark>>> { Library::all_cues(self) }
    fn prepare(&self, row: &Row) -> Result<Job> { Library::prepare(self, row) }
    fn thumb(&self, row: &Row) -> (crate::thumbs::WaveSrc, Option<PathBuf>) {
        use crate::thumbs::WaveSrc;
        // rekordbox's analysis file holds the waveform; a track without one (rare) falls
        // back to the audio, the same path VirtualDJ and dropped files take.
        let wave = match self.shared(&row.anlz) {
            Some(p) => WaveSrc::Ext(p),
            None if !row.path.is_empty() => WaveSrc::Audio(PathBuf::from(&row.path), row.length),
            None => WaveSrc::None,
        };
        (wave, self.shared(&row.image))
    }
}

pub struct Job { pub row: Row, pub dat: Option<PathBuf>, pub grid: Option<Grid>, hot: [Option<HotCue>; HOTS], memory: Vec<Mem>, names: [String; HOTS], art: Option<PathBuf> }
impl Job {
    /// A load whose cues and grid are already known and that has no rekordbox
    /// analysis file (VirtualDJ). The grid and cues are shifted for decoder padding
    /// in `run`, the same as rekordbox's.
    pub fn with(row: Row, grid: Option<Grid>, hot: [Option<HotCue>; HOTS], memory: Vec<Mem>, names: [String; HOTS]) -> Self {
        let art = Some(PathBuf::from(&row.path));
        Job { row, dat: None, grid, hot, memory, names, art }
    }
    pub fn for_file(p: &Path) -> Self { Self::for_row(crate::own::from_file(p)) }
    /// A loose file, with what its tags say.
    pub fn for_row(row: Row) -> Self {
        let art = Some(PathBuf::from(&row.path));
        Job { row, dat: None, grid: None, hot: [None; HOTS], memory: vec![], names: Default::default(), art }
    }
    pub fn run(self) -> Result<Track> {
        let p = Path::new(&self.row.path);
        if !p.is_file() { match crate::files::look(&self.row.path) {
            Some(crate::files::Gone::Streaming) => bail!("“{}” comes from a streaming service. SpectreDeck can only play files on this computer.", self.row.title),
            _ => bail!("The file of “{}” is missing: {}", self.row.title, self.row.path),
        } }
        if p.metadata()?.len() > crate::net::MAX_FILE { bail!("“{}” is larger than 500 MB", self.row.title); }
        let bytes: Arc<[u8]> = std::fs::read(p)?.into();
        let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        let loose = self.row.is_file();
        let mut t = decode::build(bytes, &ext, TrackMeta { title: self.row.title, artist: self.row.artist, key: self.row.key, bpm: self.row.bpm, hot: self.hot, memory: self.memory, names: self.names, ..Default::default() })?;
        if let Some(g) = self.grid { t.meta.grid = g; }
        t.meta.art = self.art.and_then(|p| crate::thumbs::picture(&p)).and_then(|b| crate::thumbs::jpeg(&b)).unwrap_or_default();
        if let Some(dat) = self.dat {
            if let Some(g) = std::fs::read(&dat).ok().and_then(|b| anlz::beat_grid(&b)) { t.meta.grid = g; }
            let cols = std::fs::read(dat.with_extension("EXT")).ok().and_then(|b| anlz::wave_columns(&b)).unwrap_or_default();
            let heights: Vec<u8> = cols.iter().map(|c| anlz::height(*c)).collect();
            let off = padding(&ext, t.rate, || anlz::measure_offset(&heights, &t.audio, t.rate));
            // Above about 40 minutes it would make the message to the other DJ too large.
            if cols.len() < 400_000 { t.meta.rgb = cols; t.meta.rgb_off = off; decode::use_rgb(&mut t); }
            if off != 0.0 {
                let g = std::mem::take(&mut t.meta.grid);
                t.meta.grid = Grid::new(g.beats.iter().map(|b| b + off).collect(), g.first);
                for h in t.meta.hot.iter_mut().flatten() { h.start += off; if let Some(e) = &mut h.end { *e += off; } }
                for m in &mut t.meta.memory { m.start += off; if let Some(e) = &mut m.end { *e += off; } }
            }
        }
        if t.meta.grid.is_empty() { measure(&mut t, p, loose); }
        t.fine = decode::fine(&t.audio, t.rate, &t.wave, t.wave_off).into();
        let even = crate::analysis::STEADY.load(std::sync::atomic::Ordering::Relaxed);
        if even { if let Some(g) = steady(&t, p) { t = t.regrid(&g, None); } }
        // What was corrected by hand counts more than any library.
        if let Some(g) = crate::analysis::fixed(t.id) {
            t = t.regrid(&g, Some(Slim::of(&t.meta.grid)));
            if even { if let Some(g) = steady(&t, p) { t = t.regrid(&g, t.meta.base.clone()); } }
        }
        crate::cues::apply(t.id, &mut t.meta);
        Ok(t)
    }
}

/// A grid of our own, for a track that comes without one. If its library knows at
/// least the tempo, that is kept. The tempo written into a loose file (`loose`)
/// only tells half from double.
fn measure(t: &mut Track, p: &Path, loose: bool) {
    if !crate::analysis::wanted(t.len_s()) { return; }
    let own = crate::analysis::of(p, &t.audio, t.rate);
    if loose && own.bpm > 0.0 { t.meta.bpm = [2.0, 0.5].into_iter().map(|k| own.bpm * k).find(|b| (b / t.meta.bpm - 1.0).abs() < 0.05).unwrap_or(own.bpm); }
    let known = t.meta.bpm > 0.0;
    t.meta.grid = if known && (own.bpm / t.meta.bpm - 1.0).abs() > 0.0005 {
        beats::at(&beats::Envelope::of(&t.audio, t.rate), t.meta.bpm).unwrap_or_default()
    } else { own.grid(t.len_s()) };
    if !known { t.meta.bpm = own.bpm; }
}

/// One tempo for the whole track, if its grid has many.
fn steady(t: &Track, p: &Path) -> Option<Slim> {
    let old = &t.meta.grid;
    if old.is_empty() || old.line.is_some() || !crate::analysis::wanted(t.len_s()) { return None; }
    let own = crate::analysis::of(p, &t.audio, t.rate);
    if own.bpm <= 0.0 { return None; }
    // Half or double is a matter of taste, so there the library decides.
    let mut each: Vec<f64> = old.beats.windows(2).map(|w| w[1] - w[0]).collect();
    each.sort_by(f64::total_cmp);
    let usual = 60.0 / each[each.len() / 2].max(1e-3);
    let own = match [2.0, 0.5].into_iter().find(|k| (own.bpm * k / usual - 1.0).abs() < 0.05) {
        Some(k) => beats::at(&beats::Envelope::of(&t.audio, t.rate), own.bpm * k)?,
        None => own.grid(t.len_s()),
    };
    Some(Slim::steady(old, &own))
}

/// The padding at the start of a file, see `measure_offset`. Files without loss
/// have none. Where it cannot be measured (very even sound), files of the same
/// kind tell: a wrong guess would put every beat of the track off.
fn padding(ext: &str, rate: f64, measure: impl FnOnce() -> Option<f64>) -> f64 {
    static KNOWN: parking_lot::Mutex<Vec<(String, u32, f64)>> = parking_lot::Mutex::new(vec![]);
    if matches!(ext, "wav" | "aif" | "aiff" | "flac") { return 0.0; }
    let m = measure();
    let mut k = KNOWN.lock();
    if let Some(m) = m {
        if k.len() < 2000 { k.push((ext.into(), rate as u32, m)); }
        return m;
    }
    let mut like: Vec<f64> = k.iter().filter(|x| x.0 == ext && x.1 == rate as u32).map(|x| x.2).collect();
    like.sort_by(f64::total_cmp);
    like.get(like.len() / 2).copied().unwrap_or(0.0)
}

fn cue_color(color: i64, idx: i64) -> [u8; 3] {
    let green = [40, 226, 20];
    if !(idx > 0 || (idx == 0 && color == 255)) { return green; }
    match idx {
        0 => [255, 140, 0],
        1 => [48, 90, 255],
        5 => [80, 180, 255],
        6 => [80, 176, 242],
        8 => [69, 172, 219],
        9 => [0, 224, 255],
        14 => [31, 163, 146],
        18 => [16, 177, 118],
        19 => [48, 210, 110],
        21 => [60, 235, 80],
        22 => [40, 226, 20],
        23 => [125, 193, 61],
        25 => [155, 215, 35],
        26 => [165, 225, 22],
        30 => [180, 190, 4],
        32 => [195, 175, 4],
        36 => [255, 140, 0],
        38 => [224, 100, 27],
        41 => [224, 40, 35],
        42 => [230, 40, 40],
        43 => [255, 55, 111],
        45 => [255, 18, 123],
        46 => [245, 30, 140],
        49 => [222, 68, 207],
        56 => [180, 50, 255],
        60 => [170, 114, 255],
        62 => [100, 115, 255],
        _ => green,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Uses RekordBoss's anonymised sample library when it is available.
    #[test]
    fn reads_sample_library() {
        let Ok(p) = std::env::var("SPECTREDECK_TEST_DB") else { return };
        let l = Library::open(Path::new(&p), &std::env::var("SPECTREDECK_TEST_KEY").unwrap_or_default()).unwrap();
        fn count(p: &[Playlist]) -> usize { p.iter().map(|x| 1 + count(&x.children)).sum() }
        let pl = l.playlists().unwrap();
        let all = l.tracks(None).unwrap();
        let cues: usize = all.iter().map(|t| { let (h, m, _) = l.cues(&t.id).unwrap(); h.iter().flatten().count() + m.len() }).sum();
        println!("{} playlists, {} tracks, {cues} cues, first: {:?}", count(&pl), all.len(), all[0]);
        assert_eq!((count(&pl), all.len(), cues), (155, 12, 80));
        assert_eq!(all.iter().filter_map(|t| l.all_cues().unwrap().get(&t.id).map(|c| c.len())).sum::<usize>(), 80);
    }
    #[test]
    fn recorded_sets_are_left_alone() {
        use crate::analysis::wanted;
        assert!(wanted(0.0) && wanted(1800.0) && !wanted(1801.0));
        // 31 minutes, at a low rate to keep it small.
        let audio = crate::beats::tests::loop_at(128.0, 0.1, 60.0);
        let t = |rate: f64| Track { id: 1, audio: audio.clone().into(), wave: Default::default(), wave_off: 0.0, onsets: Default::default(), rate, first_sound: 0.0, meta: TrackMeta::default(), fine: Default::default() };
        let (mut song, mut set) = (t(44100.0), t(44100.0 * 60.0 / 1860.0));
        measure(&mut song, Path::new("a song"), false); measure(&mut set, Path::new("a set"), false);
        assert!((song.meta.bpm - 128.0).abs() < 0.1 && !song.meta.grid.is_empty());
        assert!(set.meta.bpm == 0.0 && set.meta.grid.is_empty());
        // An uneven grid from the library stays as it is.
        set.meta.grid = Grid::new((0..90).map(|i| i as f64 * 0.5 + (i % 7) as f64 * 0.02).collect(), 1);
        assert!(steady(&set, Path::new("a set")).is_none());
    }
}
