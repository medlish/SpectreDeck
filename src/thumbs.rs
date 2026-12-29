//! Artwork and small waveforms for the track list, read in the background.
use crate::anlz;
use crossbeam_channel::{unbounded, Receiver, Sender};
use eframe::egui::{Color32, ColorImage, Context, TextureHandle, TextureOptions};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const COLS: usize = 200;
#[derive(Default, Clone)]
pub struct Thumb { pub wave: Vec<[u8; 4]>, pub art: Option<TextureHandle> }

/// Where a browser row's little waveform comes from. rekordbox ships one in its
/// `.EXT` analysis file; other sources (VirtualDJ, dropped files) have none, so we
/// read the audio and make it ourselves.
pub enum WaveSrc { None, Ext(PathBuf), /** With the length in seconds, 0 if unknown. */ Audio(PathBuf, i64) }
type Job = (String, WaveSrc, Option<PathBuf>);

/// A thumbnail waveform straight from the audio; tempo and beat grid are measured on
/// the way and kept (see `analysis`). Heavier than reading rekordbox's,
/// so it is size-capped and only ever runs on this background thread, for rows the
/// browser actually shows.
fn audio_wave(p: &Path, seconds: f64) -> Vec<[u8; 4]> {
    if let Some(f) = crate::analysis::known(p) { return f.wave(); }
    let big = std::fs::metadata(p).map_or(true, |m| !m.is_file() || m.len() > 100 * 1024 * 1024);
    // A recorded set would take long and much memory, only for a small picture.
    if big || !crate::analysis::wanted(seconds) { return vec![]; }
    let Ok(bytes) = std::fs::read(p) else { return vec![] };
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    // One odd file must not end the thread that makes all the others.
    let made = std::panic::catch_unwind(|| crate::decode::decode(bytes.into(), &ext).map(|(audio, rate)| {
        if crate::analysis::wanted(audio.len() as f64 / 2.0 / rate) { crate::analysis::of(p, &audio, rate).wave() } else { shrink(&crate::decode::waveform(&audio, rate), COLS) }
    }));
    made.ok().and_then(|r| r.ok()).unwrap_or_default()
}
type Done = (String, Vec<[u8; 4]>, Option<ColorImage>);

pub struct Thumbs { ask: Sender<Job>, done: Receiver<Done>, have: HashMap<String, Option<Thumb>> }

/// A picture from an image file, or the artwork inside a music file.
pub fn picture(p: &Path) -> Option<Vec<u8>> {
    let b = if crate::tags::is_music(p) { crate::tags::read(p).art } else { std::fs::read(p).ok()? };
    (!b.is_empty()).then_some(b)
}
/// The loudest column of each stretch, as rekordbox's preview does it.
pub fn shrink(w: &[[u8; 4]], n: usize) -> Vec<[u8; 4]> {
    if w.is_empty() { return vec![]; }
    (0..n).map(|i| {
        let (a, b) = (i * w.len() / n, ((i + 1) * w.len() / n).max(i * w.len() / n + 1).min(w.len()));
        w[a.min(w.len() - 1)..b].iter().copied().max_by_key(|c| c[3]).unwrap_or_default()
    }).collect()
}

impl Thumbs {
    /// Ask anew for everything, as the settings have changed.
    pub fn forget(&mut self) { self.have.clear(); }
    pub fn new(ctx: &Context) -> Self {
        let (ask, jobs) = unbounded::<Job>();
        let (tx, done) = unbounded();
        let ctx = ctx.clone();
        let _ = std::thread::Builder::new().name("thumbs".into()).spawn(move || while let Ok((id, src, art)) = jobs.recv() {
            let wave = match src {
                WaveSrc::Ext(p) => std::fs::read(p.with_extension("EXT")).ok().and_then(|b| anlz::wave_columns(&b)).map(|c| shrink(&c.into_iter().map(anlz::column).collect::<Vec<_>>(), COLS)).unwrap_or_default(),
                WaveSrc::Audio(p, s) => audio_wave(&p, s as f64),
                WaveSrc::None => vec![],
            };
            let art = art.and_then(|p| picture(&p)).filter(|b| b.len() < 20_000_000).and_then(|b| image::load_from_memory(&b).ok()).map(|i| {
                let i = i.resize_to_fill(96, 96, image::imageops::FilterType::Triangle).to_rgba8();
                ColorImage::from_rgba_unmultiplied([96, 96], &i)
            });
            if tx.send((id, wave, art)).is_err() { return; }
            ctx.request_repaint();
        });
        Self { ask, done, have: HashMap::new() }
    }
    /// Take in what is ready. True if there was something.
    pub fn poll(&mut self, ctx: &Context) -> bool {
        let new = !self.done.is_empty();
        while let Ok((id, wave, art)) = self.done.try_recv() {
            let art = art.map(|i| ctx.load_texture(format!("art-{id}"), i, TextureOptions::LINEAR));
            self.have.insert(id, Some(Thumb { wave, art }));
        }
        new
    }
    /// The thumbnail if it is ready; otherwise fetches it for later.
    pub fn get(&mut self, id: &str, files: impl FnOnce() -> (WaveSrc, Option<PathBuf>)) -> Option<&Thumb> {
        if !self.have.contains_key(id) {
            if self.have.len() > 6000 { self.have.clear(); }
            self.have.insert(id.into(), None);
            let (wave, art) = files();
            let _ = self.ask.send((id.into(), wave, art));
        }
        self.have.get(id).and_then(|t| t.as_ref())
    }
    pub fn ready(&self, id: &str) -> Option<&Thumb> { self.have.get(id).and_then(|t| t.as_ref()) }
}
/// Artwork as a square JPEG small enough for a jog display.
pub fn jpeg(b: &[u8]) -> Option<Vec<u8>> {
    if b.len() > 20_000_000 { return None; }
    let i = image::load_from_memory(b).ok()?.resize_to_fill(240, 240, image::imageops::FilterType::Triangle).to_rgb8();
    [80u8, 60, 40, 20].into_iter().find_map(|q| {
        let mut o = vec![];
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut o, q).encode_image(&i).ok()?;
        (o.len() <= crate::model::ART_MAX).then_some(o)
    })
}
pub fn texture(ctx: &Context, jpg: &[u8]) -> Option<TextureHandle> {
    if jpg.is_empty() { return None; }
    let i = image::load_from_memory(jpg).ok()?.to_rgba8();
    Some(ctx.load_texture("deck-art", ColorImage::from_rgba_unmultiplied([i.width() as usize, i.height() as usize], &i), TextureOptions::LINEAR))
}
pub fn rgb(c: &[u8; 4], dim: f32) -> Color32 { Color32::from_rgb((c[0] as f32 * dim) as u8, (c[1] as f32 * dim) as u8, (c[2] as f32 * dim) as u8) }
