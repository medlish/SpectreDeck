//! Listening to a track from the browser, in your own headphones only. The file
//! is read while it plays, so it starts at once however long it is.
use crate::audio::Meters;
use crate::engine::EngineMsg;
use anyhow::{anyhow, Context, Result};
use crossbeam_channel::{unbounded, Receiver, Sender};
use parking_lot::Mutex;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering::*};
use std::sync::Arc;
use std::time::Duration;
use symphonia::core::{audio::SampleBuffer, codecs::{Decoder, CODEC_TYPE_NULL}, errors::Error, formats::{FormatReader, SeekMode, SeekTo}, io::MediaSourceStream, probe::Hint, units::{Time, TimeBase}};

/// One frame of the file: its place in seconds, the playing it belongs to, and
/// how many frames the file has per second.
#[derive(Clone, Copy, Default)]
pub struct Frame { pub s: [f32; 2], pub pos: f32, pub run: u32, pub rate: f32 }

/// The sound engine's end.
pub struct Voice { rx: rtrb::Consumer<Frame>, want: Arc<AtomicU32>, run: u32, g: f32, x: f64, h: [Frame; 4], pub pos: f32 }
impl Voice {
    pub fn new(rx: rtrb::Consumer<Frame>, want: Arc<AtomicU32>) -> Self { Self { rx, want, run: 0, g: 0.0, x: 0.0, h: [Frame::default(); 4], pos: 0.0 } }
    /// The next frame at the engine's rate. Starts and stops with a short fade.
    #[inline]
    pub fn next(&mut self, sr: f64) -> [f32; 2] {
        let want = self.want.load(Relaxed);
        if want == 0 && self.run == 0 { return [0.0; 2]; }
        let on = want == self.run;
        if !on && self.g <= 0.0 {
            // Throw away what is left of the last one, a few frames at a time.
            for _ in 0..64 { match self.rx.peek() { Ok(f) if f.run != want => { let _ = self.rx.pop(); } _ => { self.run = want; self.x = 3.0; self.h = Default::default(); break; } } }
            return [0.0; 2];
        }
        while self.x >= 1.0 {
            match self.rx.peek() {
                Ok(f) if f.run == self.run => { self.h.rotate_left(1); self.h[3] = *f; let _ = self.rx.pop(); self.x -= 1.0; }
                // Nothing there yet, or already the next one: wait in silence.
                _ => { self.g = 0.0; return [0.0; 2]; }
            }
        }
        let t = self.x as f32;
        let [a, b, d, e] = self.h;
        self.x += b.rate.max(d.rate) as f64 / sr;
        self.pos = if on { b.pos } else { 0.0 };
        self.g = (self.g + if on { 1.0 } else { -1.0 } / (0.005 * sr as f32)).clamp(0.0, 1.0);
        std::array::from_fn(|c| {
            let (a, b, d, e) = (a.s[c], b.s[c], d.s[c], e.s[c]);
            let (m0, m1) = ((d - a) * 0.5, (e - b) * 0.5);
            (((2.0 * b - 2.0 * d + m0 + m1) * t + (3.0 * d - 3.0 * b - 2.0 * m0 - m1)) * t * t + m0 * t + b) * self.g
        })
    }
}

/// The file being read.
struct Source { fmt: Box<dyn FormatReader>, dec: Box<dyn Decoder>, id: u32, rate: u32, base: Option<TimeBase>, buf: Vec<[f32; 2]>, at: usize, pos: f64, end: bool }
impl Source {
    fn open(p: &Path, from: f64) -> Result<Self> {
        let mss = MediaSourceStream::new(Box::new(std::fs::File::open(p).context("The file could not be opened")?), Default::default());
        let mut hint = Hint::new();
        if let Some(e) = p.extension() { hint.with_extension(&e.to_string_lossy().to_lowercase()); }
        let mut fmt = symphonia::default::get_probe().format(&hint, mss, &Default::default(), &Default::default()).context("This file type is not supported")?.format;
        let t = fmt.tracks().iter().find(|t| t.codec_params.codec != CODEC_TYPE_NULL && t.codec_params.sample_rate.is_some()).ok_or_else(|| anyhow!("No audio in this file"))?;
        let (id, rate, base) = (t.id, t.codec_params.sample_rate.unwrap(), t.codec_params.time_base);
        let mut dec = symphonia::default::get_codecs().make(&t.codec_params, &Default::default()).context("This audio format is not supported")?;
        if from > 0.05 {
            // Past the end or not possible: from the beginning then.
            let _ = fmt.seek(SeekMode::Coarse, SeekTo::Time { time: Time::from(from), track_id: Some(id) });
            dec.reset();
        }
        Ok(Self { fmt, dec, id, rate, base, buf: vec![], at: 0, pos: from, end: false })
    }
    fn more(&mut self) {
        loop {
            let p = match self.fmt.next_packet() { Ok(p) => p, Err(_) => { self.end = true; return; } };
            if p.track_id() != self.id { continue; }
            if let Some(t) = self.base.map(|b| b.calc_time(p.ts())) { self.pos = t.seconds as f64 + t.frac; }
            let a = match self.dec.decode(&p) { Ok(a) => a, Err(Error::DecodeError(_)) => continue, Err(_) => { self.end = true; return; } };
            let ch = a.spec().channels.count();
            if a.frames() == 0 || ch == 0 { continue; }
            let mut b = SampleBuffer::<f32>::new(a.capacity() as u64, *a.spec());
            b.copy_interleaved_ref(a);
            self.buf.clear();
            self.buf.extend(b.samples().chunks_exact(ch).map(|f| [f[0], f[if ch > 1 { 1 } else { 0 }]]));
            self.at = 0;
            return;
        }
    }
}

/// What is being listened to: the track's id in the library, and its title.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Now { pub id: String, pub title: String }
enum Cmd { Connect(Sender<EngineMsg>), Play(PathBuf, f64), Stop }

#[derive(Clone)]
pub struct Preview { tx: Sender<Cmd>, now: Arc<Mutex<Option<Now>>>, meters: Arc<Meters> }
impl Preview {
    pub fn start(meters: Arc<Meters>, tell: impl Fn(String) + Send + 'static) -> Self {
        let (tx, rx) = unbounded();
        let now: Arc<Mutex<Option<Now>>> = Default::default();
        let n = now.clone();
        let _ = std::thread::Builder::new().name("preview".into()).spawn(move || work(rx, n, tell));
        Self { tx, now, meters }
    }
    /// A fresh connection to a sound engine: returns the engine's end.
    pub fn connect(&self) -> Option<EngineMsg> {
        let (a, b) = crossbeam_channel::bounded(1);
        self.tx.send(Cmd::Connect(a)).ok()?;
        b.recv_timeout(Duration::from_millis(500)).ok()
    }
    pub fn play(&self, now: Now, file: PathBuf, from: f64) {
        self.meters.preview.store((from as f32).to_bits(), Relaxed);
        *self.now.lock() = Some(now);
        let _ = self.tx.send(Cmd::Play(file, from));
    }
    pub fn stop(&self) { *self.now.lock() = None; let _ = self.tx.send(Cmd::Stop); }
    pub fn now(&self) -> Option<Now> { self.now.lock().clone() }
    /// Seconds into the track.
    pub fn pos(&self) -> f64 { f32::from_bits(self.meters.preview.load(Relaxed)) as f64 }
}

fn work(rx: Receiver<Cmd>, now: Arc<Mutex<Option<Now>>>, tell: impl Fn(String)) {
    let mut out: Option<rtrb::Producer<Frame>> = None;
    let mut want = Arc::new(AtomicU32::new(0));
    let (mut src, mut run) = (None::<Source>, 0u32);
    loop {
        // Idle: sleeps until something is asked for.
        let first = if src.is_some() { rx.recv_timeout(Duration::from_millis(8)).ok() } else { match rx.recv() { Ok(c) => Some(c), Err(_) => return } };
        for c in first.into_iter().chain(rx.try_iter().collect::<Vec<_>>()) {
            match c {
                Cmd::Connect(back) => {
                    let (p, c) = rtrb::RingBuffer::new(1 << 14);
                    out = Some(p);
                    // What was playing goes on with the new engine.
                    want = Arc::new(AtomicU32::new(if src.is_some() { run } else { 0 }));
                    let _ = back.send(EngineMsg::Preview(Box::new(Voice::new(c, want.clone()))));
                }
                Cmd::Stop => { want.store(0, Relaxed); src = None; }
                Cmd::Play(file, from) => {
                    want.store(0, Relaxed);
                    src = None;
                    match std::panic::catch_unwind(|| Source::open(&file, from)).unwrap_or_else(|_| Err(anyhow!("This file could not be read"))) {
                        Ok(s) => { run = run.wrapping_add(1).max(1); want.store(run, Relaxed); src = Some(s); }
                        Err(e) => { *now.lock() = None; tell(format!("{e:#}")); }
                    }
                }
            }
        }
        let (Some(s), Some(o)) = (&mut src, &mut out) else { continue };
        while o.slots() > 0 {
            if s.at >= s.buf.len() {
                if s.end { break; }
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| s.more())).is_err() { s.end = true; s.buf.clear(); s.at = 0; }
                continue;
            }
            let _ = o.push(Frame { s: s.buf[s.at], pos: (s.pos + s.at as f64 / s.rate as f64) as f32, run, rate: s.rate as f32 });
            s.at += 1;
        }
        if s.end && s.at >= s.buf.len() && o.slots() == o.buffer().capacity() {
            src = None;
            want.store(0, Relaxed);
            *now.lock() = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{engine::Engine, model::*};
    /// A 20 s stereo WAV at 44.1 kHz: 500 Hz, then 1000 Hz from the tenth second on.
    fn wav(name: &str) -> PathBuf {
        let n = 44100 * 20u32;
        let mut v = b"RIFF".to_vec();
        v.extend((36 + n * 4).to_le_bytes()); v.extend(b"WAVEfmt "); v.extend(16u32.to_le_bytes());
        for x in [1u16, 2] { v.extend(x.to_le_bytes()); }
        v.extend(44100u32.to_le_bytes()); v.extend((44100 * 4u32).to_le_bytes()); v.extend(4u16.to_le_bytes()); v.extend(16u16.to_le_bytes());
        v.extend(b"data"); v.extend((n * 4).to_le_bytes());
        for i in 0..n { let t = i as f64 / 44100.0; let s = ((t * std::f64::consts::TAU * if t < 10.0 { 500.0 } else { 1000.0 }).sin() * 12000.0) as i16; v.extend(s.to_le_bytes()); v.extend(s.to_le_bytes()); }
        let p = std::env::temp_dir().join(name);
        std::fs::write(&p, v).unwrap();
        p
    }
    #[test]
    fn only_in_the_headphones_from_the_place_you_click() {
        let file = wav("spectredeck-preview.wav");
        let m = Arc::new(Meters::default());
        let p = Preview::start(m.clone(), |e| panic!("{e}"));
        let mut e = Engine::new(48000.0);
        e.apply(p.connect().unwrap());
        e.apply(EngineMsg::Local(Local { phones: 1.0, master: 1.0, ..Default::default() }));
        let mut b = vec![0f32; 480 * 4];
        let mut last = 0f32;
        let mut hear = |secs: f64, e: &mut Engine| {
            let (mut master, mut ups, mut loud, mut jump) = (0f32, 0, 0f32, 0f32);
            for _ in 0..(secs * 100.0) as usize {
                e.render(&mut b, 4, 0.0, 1.0 / 48000.0);
                std::thread::sleep(Duration::from_millis(9));
                for f in b.chunks(4) { master = master.max(f[0].abs()); loud = loud.max(f[2].abs()); jump = jump.max((f[2] - last).abs()); if last < 0.0 && f[2] >= 0.0 { ups += 1; } last = f[2]; }
            }
            (master, ups as f64 / secs, loud, jump)
        };
        let now = Now { id: "7".into(), title: "x".into() };
        p.play(now.clone(), file.clone(), 0.0);
        hear(0.2, &mut e);
        let (master, hz, loud, jump) = hear(1.0, &mut e);
        assert!(master == 0.0 && (hz - 500.0).abs() < 8.0 && (0.3..0.4).contains(&loud) && jump < 0.04, "{master} {hz} {loud} {jump}");
        // A click further on.
        p.play(now.clone(), file.clone(), 12.0);
        hear(0.3, &mut e);
        let (_, hz, _, jump) = hear(1.0, &mut e);
        assert!((hz - 1000.0).abs() < 15.0 && jump < 0.07, "{hz} {jump}");
        assert!((12.5..14.0).contains(&(e.previewed().unwrap() as f64)), "{:?}", e.previewed());
        assert_eq!(p.now(), Some(now.clone()));
        p.stop();
        hear(0.1, &mut e);
        assert_eq!(hear(0.2, &mut e).2, 0.0);
        // It ends by itself.
        p.play(now, file.clone(), 19.5);
        hear(1.2, &mut e);
        assert_eq!(p.now(), None);
        let _ = std::fs::remove_file(file);
    }
}
