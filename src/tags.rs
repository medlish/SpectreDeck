//! What a music file says about itself: title, artist, key, tempo and artwork.
use std::path::Path;
use symphonia::core::{formats::FormatOptions, io::MediaSourceStream, meta::{MetadataOptions, MetadataRevision, StandardTagKey as K, Value}, probe::Hint};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tags { pub title: String, pub artist: String, pub genre: String, pub key: String, pub bpm: f64, pub year: i64, /** Seconds, 0 if the file does not say. */ pub length: f64, pub art: Vec<u8> }

pub const KINDS: &[&str] = &["mp3", "m4a", "aac", "flac", "wav", "aif", "aiff", "ogg"];
/// Files that can be played.
pub fn is_music(p: &Path) -> bool {
    p.extension().map_or(false, |e| KINDS.contains(&e.to_string_lossy().to_lowercase().as_str()))
}

pub fn read(p: &Path) -> Tags {
    // Some odd file must not end the thread that reads all the others.
    let p2 = p.to_path_buf();
    let mut t = std::panic::catch_unwind(move || look(&p2)).ok().flatten().unwrap_or_default();
    if t.title.trim().is_empty() {
        // "Artist - Title" is how most files are named.
        let name = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        (t.artist, t.title) = match name.split_once(" - ") { Some((a, b)) if t.artist.is_empty() => (a.trim().into(), b.trim().into()), _ => (t.artist, name) };
    }
    t
}

fn look(p: &Path) -> Option<Tags> {
    let mut hint = Hint::new();
    if let Some(e) = p.extension() { hint.with_extension(&e.to_string_lossy()); }
    let s = MediaSourceStream::new(Box::new(std::fs::File::open(p).ok()?), Default::default());
    let mut got = symphonia::default::get_probe().format(&hint, s, &FormatOptions::default(), &MetadataOptions::default()).ok()?;
    let mut t = Tags::default();
    if let Some(m) = got.metadata.get() { if let Some(r) = m.current() { take(&mut t, r); } }
    if let Some(r) = got.format.metadata().current() { take(&mut t, r); }
    if let Some(c) = got.format.default_track().map(|t| t.codec_params.clone()) {
        if let (Some(n), Some(r)) = (c.n_frames, c.sample_rate) { t.length = n as f64 / r as f64; }
    }
    Some(t)
}

fn take(t: &mut Tags, r: &MetadataRevision) {
    for x in r.tags() {
        let v = match &x.value { Value::String(s) => s.trim_matches(['\0', ' ']).to_string(), v => v.to_string() };
        if v.is_empty() || v.len() > 2000 { continue; }
        let into = match x.std_key {
            Some(K::TrackTitle) => &mut t.title,
            Some(K::Artist) => &mut t.artist,
            Some(K::Genre) => &mut t.genre,
            Some(K::Bpm) => { if let Ok(b) = v.replace(',', ".").parse::<f64>() { if (20.0..=400.0).contains(&b) { t.bpm = b; } } continue }
            Some(K::Date | K::ReleaseDate | K::OriginalDate) => { if let Some(y) = v.get(..4).and_then(|y| y.parse().ok()).filter(|y| (1900..2200).contains(y)) { if t.year == 0 { t.year = y; } } continue }
            _ if ["TKEY", "INITIALKEY", "INITIAL KEY", "KEY"].contains(&x.key.to_uppercase().rsplit(':').next().unwrap_or("")) => &mut t.key,
            _ => continue,
        };
        if into.is_empty() { *into = v; }
    }
    if t.art.is_empty() { if let Some(v) = r.visuals().first() { t.art = v.data.to_vec(); } }
}
