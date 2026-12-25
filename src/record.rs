//! Records the master as FLAC. Armed, it waits for music: only when it has gone
//! on for ten seconds does the recording begin, and it includes those seconds.
//! The file is written as it grows and is complete at any moment, so even a crash
//! costs only the last instants.
use crate::audio::Meters;
use crate::engine::EngineMsg;
use anyhow::{anyhow, Context, Result};
use crossbeam_channel::{bounded, unbounded, Receiver, Sender};
use flacenc::{bitsink::ByteSink, component::{BitRepr, StreamInfo}, config, error::Verify, source::{Fill, FrameBuf}};
use parking_lot::Mutex;
use std::collections::VecDeque;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{atomic::Ordering::Relaxed, Arc};
use std::time::Duration;

/// How long music has to go on before it counts, in seconds.
pub const WAIT: f64 = 10.0;
/// Silence that may lie in between, and what is kept from before the first sound.
const GAP: f64 = 3.0;
const LEAD: f64 = 0.5;
/// -45 dB: hiss and hum stay below, any music is above.
const LOUD: f32 = 0.0056;
/// -60 dB: only below this does a running recording count as silent. Quiet
/// passages of a track are above it.
const HUSH: f32 = 0.001;
/// Seconds kept after the last sound; longer silence at the end is cut off.
const TAIL: f64 = 2.0;
/// Seconds of silence held back at most, waiting for more music or the end.
const HOLD: f64 = 150.0;
const BLOCK: usize = 4096;

#[derive(Clone, Debug, Default, PartialEq)]
pub enum State { #[default] Off, /** Waiting; seconds of music heard so far. */ Armed(f64), /** Seconds recorded, and where. */ On(f64, PathBuf) }
enum Cmd { Connect(Sender<EngineMsg>), /** Folder; begin at once instead of waiting; seconds of silence that end it (0 = never). */ Arm(PathBuf, bool, u32), Stop(Option<Sender<()>>) }

#[derive(Clone)]
pub struct Recorder { tx: Sender<Cmd>, state: Arc<Mutex<State>> }
impl Recorder {
    /// `tell` gets a message when a recording has ended or failed, with the file if there is one.
    pub fn start(meters: Arc<Meters>, tell: impl Fn(String, Option<PathBuf>) + Send + 'static) -> Self {
        let (tx, rx) = unbounded();
        let state: Arc<Mutex<State>> = Default::default();
        let s = state.clone();
        let _ = std::thread::Builder::new().name("recorder".into()).spawn(move || work(rx, s, meters, tell));
        Self { tx, state }
    }
    pub fn state(&self) -> State { self.state.lock().clone() }
    pub fn arm(&self, dir: PathBuf, now: bool, silence: u32) { let _ = self.tx.send(Cmd::Arm(dir, now, silence)); }
    pub fn stop(&self) { let _ = self.tx.send(Cmd::Stop(None)); }
    /// Ends a recording and waits until its file is finished.
    pub fn close(&self) { let (a, b) = bounded(1); if self.tx.send(Cmd::Stop(Some(a))).is_ok() { let _ = b.recv_timeout(Duration::from_secs(5)); } }
    /// A fresh connection to a sound engine.
    pub fn connect(&self) -> Option<EngineMsg> { let (a, b) = bounded(1); self.tx.send(Cmd::Connect(a)).ok()?; b.recv_timeout(Duration::from_millis(500)).ok() }
}

/// Where recordings go unless you choose another folder.
pub fn folder() -> PathBuf {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from).unwrap_or_default();
    home.join("Music").join("SpectreDeck")
}

/// Waits for music.
struct Ear { rate: f64, kept: VecDeque<[f32; 2]>, /** Frames since the first sound, and of silence since the last. */ heard: Option<usize>, quiet: usize }
impl Ear {
    fn new(rate: f64) -> Self { Self { rate, kept: VecDeque::new(), heard: None, quiet: 0 } }
    /// True as soon as it is worth recording; everything since the first sound is in `kept`.
    fn listen(&mut self, x: &[[f32; 2]]) -> bool {
        let loud = x.iter().any(|f| f[0].abs().max(f[1].abs()) > LOUD);
        self.kept.extend(x);
        if loud { self.quiet = 0; self.heard.get_or_insert(0); } else { self.quiet += x.len(); }
        if let Some(h) = &mut self.heard { *h += x.len(); if self.quiet as f64 > GAP * self.rate { self.heard = None; } }
        if self.heard.is_none() { let keep = (LEAD * self.rate) as usize; if self.kept.len() > keep { self.kept.drain(..self.kept.len() - keep); } }
        // Only up to the last sound: silence proves nothing.
        self.heard.map_or(false, |h| (h - self.quiet.min(h)) as f64 >= WAIT * self.rate)
    }
    fn secs(&self) -> f64 { self.heard.map_or(0.0, |h| (h - self.quiet.min(h)) as f64 / self.rate) }
}

/// A growing FLAC file, 16 bit stereo.
struct Flac { f: std::fs::File, path: PathBuf, rate: u32, info: StreamInfo, cfg: flacenc::error::Verified<config::Encoder>, buf: Vec<i32>, frames: usize, total: u64, told: u64, noise: u32 }
impl Flac {
    fn create(dir: &Path, rate: u32) -> Result<Self> {
        std::fs::create_dir_all(dir).with_context(|| format!("The folder {} could not be created", dir.display()))?;
        let name = chrono::Local::now().format("%Y-%m-%d %H-%M").to_string();
        let (f, path) = (1..1000).find_map(|i| {
            let p = dir.join(if i == 1 { format!("{name}.flac") } else { format!("{name} ({i}).flac") });
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&p) { Ok(f) => Some(Ok((f, p))), Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => None, Err(e) => Some(Err(e)) }
        }).ok_or_else(|| anyhow!("No free file name"))?.with_context(|| format!("No file could be created in {}", dir.display()))?;
        let mut c = config::Encoder::default();
        c.block_size = BLOCK;
        c.multithread = false;
        let cfg = c.into_verified().map_err(|e| anyhow!("{:?}", e.1))?;
        let info = StreamInfo::new(rate as usize, 2, 16).map_err(|e| anyhow!("{e:?}"))?;
        let mut o = Self { f, path, rate, info, cfg, buf: vec![], frames: 0, total: 0, told: 0, noise: 1 };
        o.head()?;
        Ok(o)
    }
    /// The start of the file: format and length so far.
    fn head(&mut self) -> Result<()> {
        let mut h = b"fLaC\x80\x00\x00\x22".to_vec();
        for _ in 0..2 { h.extend((BLOCK as u16).to_be_bytes()); }
        h.extend([0; 6]);
        // 20 bits rate, 3 bits channels - 1, 5 bits depth - 1, 36 bits length.
        h.extend(((self.rate as u64) << 44 | 1 << 41 | 15 << 36 | self.total & 0xF_FFFF_FFFF).to_be_bytes());
        h.extend([0; 16]);
        self.f.seek(SeekFrom::Start(0))?;
        self.f.write_all(&h)?;
        self.f.seek(SeekFrom::End(0))?;
        self.told = self.total;
        Ok(())
    }
    fn write(&mut self, x: impl IntoIterator<Item = [f32; 2]>) -> Result<()> {
        for f in x {
            for s in f {
                // A little noise instead of the harsh rounding of quiet sound.
                let mut r = || { self.noise ^= self.noise << 13; self.noise ^= self.noise >> 17; self.noise ^= self.noise << 5; self.noise as f32 / u32::MAX as f32 };
                let d = if s == 0.0 { 0.0 } else { r() - r() };
                self.buf.push(if s.is_finite() { (s * 32767.0 + d).round().clamp(-32768.0, 32767.0) as i32 } else { 0 });
            }
            if self.buf.len() == BLOCK * 2 { self.block()?; }
        }
        Ok(())
    }
    fn block(&mut self) -> Result<()> {
        let n = self.buf.len() / 2;
        if n == 0 { return Ok(()); }
        let mut fb = FrameBuf::with_size(2, n).map_err(|e| anyhow!("{e:?}"))?;
        fb.fill_interleaved(&self.buf).map_err(|e| anyhow!("{e:?}"))?;
        let frame = flacenc::encode_fixed_size_frame(&self.cfg, &fb, self.frames, &self.info).map_err(|e| anyhow!("{e:?}"))?;
        let mut o = ByteSink::new();
        frame.write(&mut o).map_err(|e| anyhow!("{e:?}"))?;
        self.f.write_all(o.as_slice())?;
        self.frames += 1;
        self.total += n as u64;
        self.buf.clear();
        // The length in the head follows every ten seconds.
        if self.total - self.told > 10 * self.rate as u64 { self.head()?; }
        Ok(())
    }
    fn secs(&self) -> f64 { (self.total as f64 + self.buf.len() as f64 / 2.0) / self.rate as f64 }
    /// Writes the rest. The last block may be shorter; players need at least 16 frames.
    fn finish(mut self) -> Result<(PathBuf, f64)> {
        while !self.buf.is_empty() && self.buf.len() < 32 { self.buf.push(0); }
        self.block()?;
        self.head()?;
        self.f.sync_all()?;
        let s = self.secs();
        Ok((self.path, s))
    }
}

/// A recording under way. Silence is held back until it is clear whether music
/// follows; at the end only a little of it is kept.
struct Take { f: Flac, hush: Vec<[f32; 2]>, heard: bool, /** Seconds of silence that end it. */ limit: u32 }
impl Take {
    /// True when it has been silent for so long that the recording is over.
    fn add(&mut self, x: &[[f32; 2]]) -> Result<bool> {
        match x.iter().rposition(|f| f[0].abs().max(f[1].abs()) > HUSH) {
            Some(i) => {
                self.heard = true;
                self.f.write(self.hush.drain(..))?;
                self.f.write(x[..=i].iter().copied())?;
                self.hush.extend(&x[i + 1..]);
            }
            None => self.hush.extend(x),
        }
        let quiet = self.hush.len() as f64 / self.f.rate as f64;
        if self.limit > 0 && self.heard && quiet >= self.limit as f64 { return Ok(true); }
        if quiet > HOLD { self.f.write(self.hush.drain(..))?; }
        Ok(false)
    }
    fn secs(&self) -> f64 { self.f.secs() + self.hush.len() as f64 / self.f.rate as f64 }
    fn finish(mut self) -> Result<(PathBuf, f64)> {
        self.hush.truncate((TAIL * self.f.rate as f64) as usize);
        self.f.write(self.hush.drain(..))?;
        self.f.finish()
    }
}

fn work(rx: Receiver<Cmd>, state: Arc<Mutex<State>>, meters: Arc<Meters>, tell: impl Fn(String, Option<PathBuf>)) {
    let mut sound: Option<rtrb::Consumer<[f32; 2]>> = None;
    let (mut ear, mut file) = (None::<Ear>, None::<Take>);
    let (mut dir, mut limit) = (PathBuf::new(), 0);
    let time = |s: f64| if s >= 3600.0 { format!("{}:{:02}:{:02}", s as u64 / 3600, s as u64 / 60 % 60, s as u64 % 60) } else { format!("{}:{:02}", s as u64 / 60, s as u64 % 60) };
    let end = |f: Take, why: &str, tell: &dyn Fn(String, Option<PathBuf>)| match f.finish() {
        Ok((p, s)) => tell(format!("Recording saved{why}, {}: {}", time(s), p.display()), Some(p)),
        Err(e) => tell(format!("The recording ended with an error: {e:#}"), None),
    };
    let mut x: Vec<[f32; 2]> = vec![];
    loop {
        let first = match rx.recv_timeout(Duration::from_millis(20)) { Ok(c) => Some(c), Err(crossbeam_channel::RecvTimeoutError::Timeout) => None, Err(_) => { if let Some(f) = file.take() { end(f, "", &tell); } return; } };
        // Everything played until now belongs before what was just asked.
        x.clear();
        if let Some(s) = &mut sound { while let Ok(f) = s.pop() { x.push(f); } }
        let rate = meters.rate.load(Relaxed);
        let mut go = false;
        if let Some(e) = &mut ear { for c in x.chunks(512) { go |= e.listen(c); } }
        let mut res = Ok(());
        let mut over = false;
        if let Some(f) = &mut file { for c in x.chunks(512) { match f.add(c) { Ok(o) => over |= o, Err(e) => { res = Err(e); break; } } if over { break; } } }
        if over { let why = format!(" after {limit} seconds of silence"); end(file.take().unwrap(), &why, &tell); }
        for c in first.into_iter().chain(rx.try_iter().collect::<Vec<_>>()) {
            match c {
                Cmd::Connect(back) => {
                    let (p, c) = rtrb::RingBuffer::new(1 << 18);
                    sound = Some(c);
                    // The new sound device may run at another rate, known a moment later.
                    let _ = back.send(EngineMsg::Record(p));
                }
                Cmd::Arm(d, now, silence) => if file.is_none() { dir = d; limit = silence; go = now; ear = Some(Ear::new(rate.max(1) as f64)); }
                Cmd::Stop(done) => {
                    ear = None; go = false;
                    if let Some(f) = file.take() { end(f, "", &tell); }
                    *state.lock() = State::Off;
                    if let Some(d) = done { let _ = d.send(()); }
                }
            }
        }
        // A FLAC file has one rate: go on in a new one.
        if file.as_ref().map_or(false, |f| rate > 0 && f.f.rate != rate) { end(file.take().unwrap(), "", &tell); ear = Some(Ear::new(rate as f64)); go = true; }
        if ear.as_ref().map_or(false, |e| rate > 0 && e.rate != rate as f64) { ear = Some(Ear::new(rate as f64)); }
        if go && rate > 0 {
            if let Some(e) = ear.take() {
                match Flac::create(&dir, rate) {
                    Ok(f) => { let mut f = Take { f, hush: vec![], heard: false, limit }; let kept: Vec<_> = e.kept.into(); res = kept.chunks(512).try_for_each(|c| f.add(c).map(|_| ())); file = Some(f); }
                    Err(e) => tell(format!("Recording could not start. {e:#}"), None),
                }
            }
        }
        if let Err(e) = res {
            // Most likely a full disk. What is there stays playable.
            let p = file.take().map(|mut t| { let p = t.f.path.clone(); t.f.buf.clear(); let _ = t.f.finish(); p });
            tell(format!("Recording stopped: {e:#}"), p);
        }
        *state.lock() = match (&file, &ear) { (Some(f), _) => State::On(f.secs(), f.f.path.clone()), (_, Some(e)) => State::Armed(e.secs()), _ => State::Off };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tone(from: usize, n: usize, a: f32) -> Vec<[f32; 2]> { (from..from + n).map(|i| { let s = (i as f32 * 0.05).sin() * a; [s, s * 0.5] }).collect() }
    /// Decodes with another program's decoder.
    fn read(p: &Path) -> (u32, Vec<f32>) { let (a, r) = crate::decode::decode(std::fs::read(p).unwrap().into(), "flac").unwrap(); (r as u32, a) }

    #[test]
    fn short_sound_checks_do_not_count() {
        let mut e = Ear::new(1000.0);
        let mut play = |n: usize, a: f32| tone(0, n, a).chunks(50).map(|c| e.listen(c)).any(|g| g);
        assert!(!play(8000, 0.5), "eight seconds");
        assert!(!play(5000, 0.0), "then silence");
        assert!(!play(9000, 0.5), "nine more: counted anew");
        let mut e = Ear::new(1000.0);
        assert!(!tone(0, 60_000, 0.002).chunks(50).map(|c| e.listen(c)).any(|g| g), "a minute of hiss");
        assert!(e.kept.len() <= 500);
        // A break of two seconds is part of the music.
        for (n, a, go) in [(6000, 0.5, false), (2000, 0.0, false), (2500, 0.5, true)] { assert_eq!(tone(0, n, a).chunks(50).map(|c| e.listen(c)).any(|g| g), go); }
        assert!(e.kept.len() >= 10_000 && e.kept.len() < 11_100, "{}", e.kept.len());
    }

    #[test]
    fn recorded_from_the_first_sound_and_always_complete() {
        let dir = std::env::temp_dir().join(format!("spectredeck-rec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let m = Arc::new(Meters::default());
        m.rate.store(44100, Relaxed);
        let said: Arc<Mutex<Vec<String>>> = Default::default();
        let s = said.clone();
        let r = Recorder::start(m, move |t, _| s.lock().push(t));
        let Some(EngineMsg::Record(mut p)) = r.connect() else { panic!() };
        r.arm(dir.clone(), false, 30);
        std::thread::sleep(Duration::from_millis(60));
        let mut feed = |x: Vec<[f32; 2]>| for c in x.chunks(44100) { for f in c { while p.push(*f).is_err() { std::thread::sleep(Duration::from_millis(1)); } } std::thread::sleep(Duration::from_millis(45)); };
        feed(vec![[0.0; 2]; 44100 * 2]);
        feed(tone(0, 44100 * 9, 0.5));
        assert!(matches!(r.state(), State::Armed(s) if (8.0..9.1).contains(&s)), "{:?}", r.state());
        assert!(!dir.exists(), "no file before it counts");
        feed(tone(44100 * 9, 44100 * 14, 0.5));
        let State::On(secs, path) = r.state() else { panic!("{:?}", r.state()) };
        assert!((23.0..23.8).contains(&secs), "{secs}");
        // As after a crash: the file as it lies there can be played already.
        let (rate, now) = read(&path);
        assert!(rate == 44100 && now.len() > 44100 * 2 * 20, "{}", now.len() / 88200);
        r.close();
        assert_eq!(r.state(), State::Off);
        let (_, a) = read(&path);
        let frames = a.len() / 2;
        assert!((44100 * 23..44100 * 24).contains(&frames), "{frames}");
        // Sample by sample what went in, after half a second of lead.
        let start = a.chunks(2).position(|f| f[0].abs() > 0.02).unwrap();
        assert!((0.3..0.7).contains(&(start as f64 / 44100.0)), "{start}");
        let want = tone(0, 44100 * 23, 0.5);
        let off = (0..3).map(|k| start as i64 - k).min_by_key(|o| (0..2000).map(|i| ((a[2 * (*o as usize + i)] - want[i][0]).abs() * 1e6) as i64).sum::<i64>()).unwrap() as usize;
        for i in (0..44100 * 23).step_by(97) { for c in 0..2 { assert!((a[2 * (off + i) + c] - want[i][c]).abs() < 1e-4, "frame {i}: {} {}", a[2 * (off + i) + c], want[i][c]); } }
        assert!(said.lock()[0].starts_with("Recording saved, 0:23"), "{:?}", said.lock());
        // At once, and never over an existing file.
        r.arm(dir.clone(), true, 30);
        std::thread::sleep(Duration::from_millis(100));
        r.close();
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn long_silence_ends_it_and_is_cut_off() {
        let dir = std::env::temp_dir().join(format!("spectredeck-hush-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let take = |limit| Take { f: Flac::create(&dir, 8000).unwrap(), hush: vec![], heard: false, limit };
        let play = |t: &mut Take, secs: usize, a: f32| tone(0, 8000 * secs, a).chunks(512).position(|c| t.add(c).unwrap()).map(|i| (i * 512) as f64 / 8000.0);
        let mut t = take(30);
        assert_eq!(play(&mut t, 60, 0.0), None, "silence before the first sound does not end it");
        assert_eq!(play(&mut t, 20, 0.5), None);
        assert_eq!(play(&mut t, 25, 0.0), None, "a long break");
        assert_eq!(play(&mut t, 40, 0.002), None, "a very quiet passage");
        assert_eq!(play(&mut t, 20, 0.5), None);
        let at = play(&mut t, 40, 0.0).unwrap();
        assert!((29.9..30.1).contains(&at), "{at}");
        let (p, s) = t.finish().unwrap();
        assert!((s - 167.0).abs() < 0.01, "breaks stay, two seconds after the end: {s}");
        assert_eq!(read(&p).1.len(), (167.0 * 8000.0) as usize * 2);
        // Never by itself, and even then the end is trimmed.
        let mut t = take(0);
        assert_eq!((play(&mut t, 20, 0.5), play(&mut t, 100, 0.0)), (None, None));
        assert!((t.secs() - 120.0).abs() < 0.01);
        assert!((t.finish().unwrap().1 - 22.0).abs() < 0.01);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
