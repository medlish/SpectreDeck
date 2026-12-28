//! Sound card output. On Windows: WASAPI exclusive mode (lowest latency), or
//! low-latency shared mode. Elsewhere: a silent stand-in that keeps real time.
use crate::engine::{Engine, EngineMsg};
use crate::model::TrackRef;
use parking_lot::Mutex;
use rtrb::{Consumer, Producer};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*};
use std::sync::Arc;
use std::time::Instant;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioCfg { /** ASIO: first channel of master and headphones, or -1 to find them. */ #[serde(default = "auto")] pub main: i32, #[serde(default = "auto")] pub phones: i32, pub device: String, pub exclusive: bool, pub ms: f32, /** A second device that also plays the master, or empty. */ pub second: String }
fn auto() -> i32 { -1 }
impl Default for AudioCfg { fn default() -> Self { Self { main: -1, phones: -1, device: String::new(), exclusive: true, ms: 3.0, second: String::new() } } }

/// Local time plus the offset to the session's shared clock.
pub struct Clock { start: Instant, offset: AtomicU64 }
impl Clock {
    pub fn new() -> Self { Self { start: Instant::now(), offset: AtomicU64::new(0) } }
    pub fn local(&self) -> f64 { self.start.elapsed().as_secs_f64() }
    pub fn offset(&self) -> f64 { f64::from_bits(self.offset.load(Relaxed)) }
    pub fn set_offset(&self, o: f64) { self.offset.store(o.to_bits(), Relaxed) }
    pub fn session(&self) -> f64 { self.local() + self.offset() }
}
impl Default for Clock { fn default() -> Self { Self::new() } }

#[derive(Default)]
pub struct Meters { pub level: [AtomicU32; crate::model::DECKS + 1], pub dropouts: AtomicU32, /** The longest of them since last asked, in milliseconds. */ pub gap: AtomicU32, /** Seconds into the previewed track (f32). */ pub preview: AtomicU32, pub load: AtomicU32, /** Frames per second of the running engine. */ pub rate: AtomicU32 }

#[derive(Clone, Debug, Default)]
pub struct AudioInfo { /** ASIO: names of all outputs, and the pairs in use. */ pub outs: Vec<String>, pub pair: (i32, i32), pub text: String, pub error: Option<String>, pub block_s: f64, pub latency_ms: f64, pub headphones: bool, pub asio: bool, pub reopen: bool }
/// What the second output says about itself.
pub type SecondInfo = Arc<Mutex<String>>;

pub struct Output { stop: Arc<AtomicBool>, thread: Option<std::thread::JoinHandle<()>>, second: Option<std::thread::JoinHandle<()>> }
impl Drop for Output {
    fn drop(&mut self) { self.stop.store(true, Relaxed); for t in [self.thread.take(), self.second.take()].into_iter().flatten() { let _ = t.join(); } }
}

/// Where the sound thread hands things over: freed tracks, and the master for a second device.
pub struct Ends { pub trash: Producer<TrackRef>, pub second: Option<Producer<[f32; 2]>> }

/// Plays the master on a second device. The two devices run on their own
/// crystals, so the speed is adjusted by a hair to keep the buffer level.
pub struct Second { rx: Consumer<[f32; 2]>, meters: Arc<Meters>, h: [[f32; 2]; 4], x: f64, fill: f64, running: bool, out_rate: f64 }
impl Second {
    /// Seconds of sound kept in between: enough for shared mode's rhythm.
    const KEEP: f64 = 0.020;
    pub fn new(rx: Consumer<[f32; 2]>, meters: Arc<Meters>, out_rate: f64) -> Self { Self { rx, meters, h: [[0.0; 2]; 4], x: 0.0, fill: 0.0, running: false, out_rate } }
    pub fn fill(&mut self, out: &mut [f32], ch: usize) {
        quick_zeros();
        let rate = self.meters.rate.load(Relaxed) as f64;
        let n = out.len() / ch;
        let need = n as f64 * rate / self.out_rate;
        let keep = Self::KEEP * rate + need;
        let have = self.rx.slots() as f64;
        if rate <= 0.0 || !self.running && have < keep { out.fill(0.0); return; }
        if !self.running { self.running = true; self.fill = have; while self.rx.slots() as f64 > keep + 1.0 { let _ = self.rx.pop(); } }
        // Far behind, for example after the computer slept: skip ahead.
        if have > keep * 4.0 + 4096.0 { while self.rx.slots() as f64 > keep { let _ = self.rx.pop(); } self.fill = keep; }
        self.fill += (have - self.fill) * 0.02;
        let step = rate / self.out_rate * (1.0 + ((self.fill - keep) / keep * 0.01).clamp(-0.005, 0.005));
        for f in out.chunks_exact_mut(ch) {
            self.x += step;
            while self.x >= 1.0 {
                self.x -= 1.0;
                let Ok(s) = self.rx.pop() else { self.running = false; f.fill(0.0); return };
                self.h.rotate_left(1); self.h[3] = s;
            }
            let t = self.x as f32;
            for c in 0..ch {
                f[c] = if c < 2 {
                    let [a, b, d, e] = self.h.map(|v| v[c]);
                    let (m0, m1) = ((d - a) * 0.5, (e - b) * 0.5);
                    ((2.0 * b - 2.0 * d + m0 + m1) * t + (3.0 * d - 3.0 * b - 2.0 * m0 - m1)) * t * t + m0 * t + b
                } else { 0.0 };
            }
        }
    }
}

/// Sounds that have almost died away (echoes, filters) make some processors a
/// hundred times slower. This lets them count as silence.
pub(crate) fn quick_zeros() {
    #[cfg(target_arch = "x86_64")]
    #[allow(deprecated)]
    unsafe { use std::arch::x86_64::*; _mm_setcsr(_mm_getcsr() | 0x8040); }
}
/// What the sound thread carries around.
pub struct Rt {
    engine: Engine, rx: Consumer<EngineMsg>, trash: Ends, clock: Arc<Clock>, meters: Arc<Meters>,
    /// Smooths callback times: the start time of the next block, and frame length.
    next: Option<f64>, dt: f64, nominal: f64,
}
impl Rt {
    pub fn new(sr: f64, rx: Consumer<EngineMsg>, trash: Ends, clock: Arc<Clock>, meters: Arc<Meters>) -> Self {
        meters.rate.store(sr as u32, Relaxed);
        Self { engine: Engine::new(sr), rx, trash, clock, meters, next: None, dt: 1.0 / sr, nominal: 1.0 / sr }
    }
    pub fn fill(&mut self, out: &mut [f32], ch: usize) {
        // Here, as this is where every kind of output passes on its own thread.
        quick_zeros();
        let now = self.clock.local();
        while let Ok(m) = self.rx.pop() {
            if let Some(t) = self.engine.apply(m) { let _ = self.trash.trash.push(t); }
        }
        let n = (out.len() / ch) as f64;
        let period = n * self.dt;
        // A delay-locked loop: Windows wakes us with jitter, the sound card runs steadily.
        let t0 = match self.next {
            Some(t) if (now - t).abs() < period.max(0.004) * 3.0 => {
                let e = now - t;
                let w = std::f64::consts::TAU * 0.25 * period;
                self.dt = (self.dt + w * w * e / n).clamp(self.nominal * 0.998, self.nominal * 1.002);
                self.next = Some(t + std::f64::consts::SQRT_2 * w * e + n * self.dt);
                t
            }
            Some(t) => { self.meters.dropouts.fetch_add(1, Relaxed); self.meters.gap.fetch_max(((now - t).abs() * 1000.0) as u32, Relaxed); self.dt = self.nominal; self.next = Some(now + period); now }
            None => { self.next = Some(now + period); now }
        };
        let end = self.next.unwrap();
        self.engine.render(out, ch, t0 + self.clock.offset(), (end - t0) / n);
        if let Some(p) = self.engine.previewed().filter(|p| *p > 0.0) { self.meters.preview.store(p.to_bits(), Relaxed); }
        if let Some(s) = &mut self.trash.second { for f in out.chunks_exact(ch) { let _ = s.push([f[0], f[1.min(ch - 1)]]); } }
        for i in 0..=crate::model::DECKS {
            let p = std::mem::take(&mut self.engine.peaks[i]);
            let old = f32::from_bits(self.meters.level[i].load(Relaxed)) * 0.985f32.powf(period as f32 * 200.0);
            self.meters.level[i].store(p.max(old).to_bits(), Relaxed);
        }
        self.meters.load.store(((self.clock.local() - now) / period * 1000.0) as u32, Relaxed);
    }
}

pub fn start(cfg: AudioCfg, rx: Consumer<EngineMsg>, trash: Producer<TrackRef>, clock: Arc<Clock>, meters: Arc<Meters>, info: Arc<Mutex<AudioInfo>>, about: SecondInfo) -> Output {
    let stop = Arc::new(AtomicBool::new(false));
    let s = stop.clone();
    about.lock().clear();
    let mut trash = Ends { trash, second: None };
    let mut second = None;
    if !cfg.second.is_empty() {
        if cfg.second == cfg.device { *about.lock() = "This is already the main output.".into(); } else {
            let (p, c) = rtrb::RingBuffer::new(1 << 15);
            trash.second = Some(p);
            let (id, m, s) = (cfg.second.clone(), meters.clone(), stop.clone());
            second = std::thread::Builder::new().name("second output".into()).spawn(move || {
                let (mut c, mut last) = (Some(c), String::new());
                while let Err(e) = os::second(&id, &mut c, &m, &about, &s) {
                    let e = e.to_string();
                    if last != e { crate::log::note(format!("Second output: {e}")); last = e.clone(); }
                    *about.lock() = e;
                    let mut w = Waiting::new(os::seen(&id), true);
                    let t0 = Instant::now();
                    while !w.due(t0.elapsed().as_secs_f64(), || os::seen(&id)) { if s.load(Relaxed) { return; } std::thread::sleep(PAUSE); }
                }
            }).ok();
        }
    }
    *info.lock() = AudioInfo { text: "Starting sound…".into(), block_s: 0.005, ..Default::default() };
    let thread = std::thread::Builder::new().name("audio".into()).spawn(move || {
        crate::log::note(format!("Opening sound: {cfg:?}"));
        if let Err(e) = os::run(cfg.clone(), rx, trash, clock, meters, &info, &s) {
            crate::log::note(format!("No sound: {e:#}. There are: {:?}", os::seen(&cfg.device)));
            let mut i = info.lock();
            i.text = "No sound".into();
            i.error = Some(e.to_string());
            drop(i);
            // The controller may be switched on later, or plugged in again.
            let mut w = Waiting::new(os::seen(&cfg.device), !cfg.device.starts_with("asio:"));
            let t0 = Instant::now();
            loop {
                while !w.due(t0.elapsed().as_secs_f64(), || os::seen(&cfg.device)) { if s.load(Relaxed) { return; } std::thread::sleep(PAUSE); }
                match os::ready(&cfg) {
                    Ok(()) => { crate::log::note("The sound device is there now"); info.lock().reopen = true; return; }
                    Err(e) => if w.last_try() { crate::log::note(format!("Still no sound: {e:#}")); },
                }
            }
        }
    }).ok();
    Output { stop, thread, second }
}
pub use os::devices;

const PAUSE: std::time::Duration = std::time::Duration::from_millis(50);
/// When to look for a missing sound device again. At first, and whenever something
/// was plugged in or removed, several times, because drivers need a moment. Besides that, every
/// few seconds, unless trying may bring up a driver's own messages (ASIO).
struct Waiting { seen: Vec<String>, look: f64, tries: Vec<f64>, steady: Option<f64> }
impl Waiting {
    const EVERY: f64 = 3.0;
    fn soon(t: f64) -> Vec<f64> { [15.0, 10.0, 6.0, 3.0, 1.0].iter().map(|s| t + s).collect() }
    fn new(seen: Vec<String>, steady: bool) -> Self { Self { seen, look: 1.0, tries: Self::soon(0.0), steady: steady.then_some(Self::EVERY) } }
    fn due(&mut self, t: f64, seen: impl FnOnce() -> Vec<String>) -> bool {
        if t >= self.look {
            self.look = t + 1.0;
            let now = seen();
            if now != self.seen { crate::log::note(format!("Devices changed: {now:?}")); self.seen = now; self.tries = Self::soon(t); }
        }
        if self.tries.last().map_or(false, |x| t >= *x) { self.tries.pop(); return true; }
        if self.steady.map_or(false, |x| t >= x) { self.steady = Some(t + Self::EVERY); return true; }
        false
    }
    /// The last attempt after a change: worth a line in the log.
    fn last_try(&self) -> bool { self.tries.len() == 1 }
}

#[cfg(not(windows))]
mod os {
    use super::*;
    pub fn devices() -> Vec<(String, String)> { vec![("null".into(), "Silent test output".into())] }
    pub fn second(_: &str, _: &mut Option<Consumer<[f32; 2]>>, _: &Arc<Meters>, _: &Mutex<String>, _: &AtomicBool) -> anyhow::Result<()> { Ok(()) }
    /// For tests: a device named "file:…" is connected while that file exists.
    fn there(device: &str) -> bool { device.strip_prefix("file:").map_or(true, |p| std::path::Path::new(p).exists()) }
    pub fn seen(device: &str) -> Vec<String> { there(device).then(|| device.to_string()).into_iter().collect() }
    pub fn ready(cfg: &AudioCfg) -> anyhow::Result<()> { if there(&cfg.device) { Ok(()) } else { Err(anyhow::anyhow!("This sound device is not connected")) } }
    pub fn run(cfg: AudioCfg, rx: Consumer<EngineMsg>, trash: Ends, clock: Arc<Clock>, meters: Arc<Meters>, info: &Mutex<AudioInfo>, stop: &AtomicBool) -> anyhow::Result<()> {
        ready(&cfg)?;
        const N: usize = 256;
        let mut rt = Rt::new(48000.0, rx, trash, clock, meters);
        *info.lock() = AudioInfo { text: "Silent test output".into(), error: None, block_s: N as f64 / 48000.0, latency_ms: 0.0, headphones: true, asio: false, reopen: false, ..Default::default() };
        let mut buf = vec![0f32; N * 4];
        let start = Instant::now();
        let mut k = 0u64;
        while !stop.load(Relaxed) {
            rt.fill(&mut buf, 4);
            k += 1;
            let due = std::time::Duration::from_secs_f64(k as f64 * N as f64 / 48000.0);
            if let Some(d) = due.checked_sub(start.elapsed()) { std::thread::sleep(d); }
        }
        Ok(())
    }
}

#[cfg(windows)]
mod os {
    use super::*;
    use anyhow::{anyhow, bail, Context, Result};
    use wasapi::*;
    use windows_sys::Win32::System::Threading::{AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, AvSetMmThreadPriority, AVRT_PRIORITY_CRITICAL};

    pub fn devices() -> Vec<(String, String)> {
        let mut v: Vec<_> = crate::asio::drivers().into_iter().map(|n| (format!("asio:{n}"), format!("{n} (ASIO driver)"))).collect();
        v.extend(wasapi_devices());
        v
    }
    /// Everything that comes and goes with a controller: sound devices and MIDI ports.
    pub fn seen(_: &str) -> Vec<String> {
        let mut v: Vec<String> = wasapi_devices().into_iter().map(|d| d.1).collect();
        if let Ok(m) = midir::MidiInput::new("SpectreDeck look") { v.extend(m.ports().iter().filter_map(|p| m.port_name(p).ok()).map(|n| format!("MIDI {n}"))); }
        v
    }
    /// Whether the device could be opened now.
    pub fn ready(cfg: &AudioCfg) -> Result<()> {
        if let Some(name) = cfg.device.strip_prefix("asio:") { return crate::asio::ready(name); }
        let _ = initialize_mta();
        let en = DeviceEnumerator::new()?;
        let dev = if cfg.device.is_empty() { en.get_default_device(Direction::Render)? } else { en.get_device(&cfg.device)? };
        open(&dev, cfg).map(|_| ())
    }
    fn wasapi_devices() -> Vec<(String, String)> {
        // Listing needs COM, so it gets its own short-lived thread.
        std::thread::spawn(|| {
            let _ = initialize_mta();
            let mut v = vec![];
            if let Ok(c) = DeviceEnumerator::new().and_then(|e| e.get_device_collection(Direction::Render)) {
                for i in 0..c.get_nbr_devices().unwrap_or(0) {
                    if let Ok(d) = c.get_device_at_index(i) {
                        if let (Ok(id), Ok(n)) = (d.get_id(), d.get_friendlyname()) { v.push((id, n)); }
                    }
                }
            }
            v
        }).join().unwrap_or_default()
    }

    fn formats(mix: &WaveFormat) -> Vec<WaveFormat> {
        let (mc, mr) = (mix.get_nchannels() as usize, mix.get_samplespersec() as usize);
        let mut v = vec![];
        // Four channels first: that is how DDJ controllers offer their headphone output.
        let mut chans = vec![4, mc, 2];
        chans.dedup();
        for ch in chans {
            for r in [mr, 48000, 44100, 96000] {
                for (store, valid, ty) in [(32, 32, SampleType::Float), (32, 32, SampleType::Int), (32, 24, SampleType::Int), (24, 24, SampleType::Int), (16, 16, SampleType::Int)] {
                    v.push(WaveFormat::new(store, valid, ty, r, ch, None));
                }
            }
        }
        v
    }

    fn open(dev: &Device, cfg: &AudioCfg) -> Result<(AudioClient, WaveFormat, bool)> {
        let mut c = dev.get_iaudioclient()?;
        let mix = c.get_mixformat()?;
        let mut why = String::new();
        if cfg.exclusive {
            match formats(&mix).iter().find_map(|f| c.is_supported_exclusive_with_quirks(f).ok()) {
                None => why = "no matching format".into(),
                Some(f) => {
                    let (_, min) = c.get_device_period()?;
                    let mut period = c.calculate_aligned_period_near(((cfg.ms as f64 * 10_000.0) as i64).max(min), Some(128), &f)?;
                    for _ in 0..3 {
                        match c.initialize_client(&f, Direction::Render, StreamMode::EventsExclusive { period_hns: period }, None) {
                            Ok(()) => return Ok((c, f, true)),
                            Err(e) => {
                                why = e.to_string();
                                // The driver wants an aligned size: ask which, then retry with it.
                                let n = c.get_buffer_size().unwrap_or(0);
                                c = dev.get_iaudioclient()?;
                                period = if n > 0 { calculate_period_100ns(n as i64, f.get_samplespersec() as i64) } else { period * 2 };
                            }
                        }
                    }
                }
            }
        }
        c = dev.get_iaudioclient()?;
        if let Ok(p) = c.get_shared_mode_engine_period(&mix) {
            if c.initialize_shared_audio_stream(&mix, TimingMode::Events, p.min).is_ok() { return Ok((c, mix, false)); }
            c = dev.get_iaudioclient()?;
        }
        c.initialize_client(&mix, Direction::Render, StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: 0 }, None)
            .with_context(|| if why.is_empty() { "Windows refused to open this sound device".to_string() } else { format!("Windows refused to open this sound device ({why})") })?;
        Ok((c, mix, false))
    }

    /// The second output always uses shared mode, so other programs keep their sound there.
    /// `slot` gets the connection back, so that it can go on when the device returns.
    pub fn second(id: &str, slot: &mut Option<Consumer<[f32; 2]>>, meters: &Arc<Meters>, about: &Mutex<String>, stop: &AtomicBool) -> Result<()> {
        let _ = initialize_mta();
        let en = DeviceEnumerator::new()?;
        let dev = if id == "default" { en.get_default_device(Direction::Render) } else { en.get_device(id) }.map_err(|_| anyhow!("This device is not connected."))?;
        let name = dev.get_friendlyname().unwrap_or_default();
        let mut c = dev.get_iaudioclient()?;
        let mix = c.get_mixformat()?;
        let (sr, ch) = (mix.get_samplespersec() as usize, mix.get_nchannels() as usize);
        let fmt = WaveFormat::new(32, 32, SampleType::Float, sr, ch, None);
        c.initialize_client(&fmt, Direction::Render, StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: 0 }, None).map_err(|_| anyhow!("{name} is in use by another program."))?;
        let event = c.set_get_eventhandle()?;
        let render = c.get_audiorenderclient()?;
        let total = c.get_buffer_size()? as usize;
        let Some(mut rx) = slot.take() else { return Ok(()) };
        while rx.pop().is_ok() {}
        let mut out = Second::new(rx, meters.clone(), sr as f64);
        let (mut f, mut b) = (vec![0f32; total * ch], vec![0u8; total * ch * 4]);
        let mut play = || -> Result<()> {
            c.start_stream()?;
            *about.lock() = format!("Playing on {name}, about {:.0} ms after the main output", (Second::KEEP + 2.0 * total as f64 / sr as f64) * 1000.0);
            while !stop.load(Relaxed) {
                if event.wait_for_event(500).is_err() { c.get_available_space_in_frames().map_err(|_| anyhow!("{name} was disconnected."))?; continue; }
                let n = c.get_available_space_in_frames().map_err(|_| anyhow!("{name} was disconnected."))? as usize;
                if n == 0 { continue; }
                out.fill(&mut f[..n * ch], ch);
                for (o, x) in b.chunks_exact_mut(4).zip(&f[..n * ch]) { o.copy_from_slice(&x.clamp(-1.0, 1.0).to_le_bytes()); }
                render.write_to_device(&b[..n * ch * 4], None).map_err(|_| anyhow!("{name} was disconnected."))?;
            }
            Ok(())
        };
        let r = play();
        let _ = c.stop_stream();
        *slot = Some(out.rx);
        r
    }

    pub fn run(cfg: AudioCfg, rx: Consumer<EngineMsg>, trash: Ends, clock: Arc<Clock>, meters: Arc<Meters>, info: &Mutex<AudioInfo>, stop: &AtomicBool) -> Result<()> {
        if let Some(name) = cfg.device.strip_prefix("asio:") {
            // The driver may ask to be reopened (for example after its buffer size changed).
            // The control thread then builds a fresh engine, so report that instead of looping here.
            let mut parts = Some((rx, trash, clock, meters));
            let again = crate::asio::run(name, &cfg, &mut |sr| parts.take().map(|(a, b, c, d)| Rt::new(sr, a, b, c, d)), info, stop)?;
            if again { info.lock().reopen = true; }
            return Ok(());
        }
        let _ = initialize_mta();
        let en = DeviceEnumerator::new()?;
        let dev = if cfg.device.is_empty() { en.get_default_device(Direction::Render).map_err(|_| anyhow!("No sound device found. Connect one, then choose it in Preferences."))? } else { en.get_device(&cfg.device).map_err(|_| anyhow!("This sound device is no longer connected. Choose another one."))? };
        let name = dev.get_friendlyname().unwrap_or_default();
        let (client, fmt, exclusive) = open(&dev, &cfg)?;
        let (sr, ch) = (fmt.get_samplespersec() as f64, fmt.get_nchannels() as usize);
        let bytes = fmt.get_bitspersample() as usize / 8;
        let float = matches!(fmt.get_subformat(), Ok(SampleType::Float));
        if !matches!((float, bytes), (true, 4) | (false, 2..=4)) { bail!("Unsupported sample format on {name}"); }
        let total = client.get_buffer_size()? as usize;
        let event = client.set_get_eventhandle()?;
        let render = client.get_audiorenderclient()?;
        let mut rt = Rt::new(sr, rx, trash, clock, meters);
        let mut f = vec![0f32; total * ch];
        let mut b = vec![0u8; total * ch * bytes];
        render.write_to_device(&b, None)?;

        let mut task = 0u32;
        let wide: Vec<u16> = "Pro Audio\0".encode_utf16().collect();
        let mm = unsafe { AvSetMmThreadCharacteristicsW(wide.as_ptr(), &mut task) };
        if !mm.is_null() { unsafe { AvSetMmThreadPriority(mm, AVRT_PRIORITY_CRITICAL) }; }

        client.start_stream()?;
        let mut told = false;
        let mut misses = 0;
        while !stop.load(Relaxed) {
            if event.wait_for_event(500).is_err() {
                misses += 1;
                if misses > 3 { bail!("{name} stopped responding. Reconnect it, then choose it again."); }
                continue;
            }
            misses = 0;
            let n = if exclusive { total } else { client.get_available_space_in_frames().map_err(|_| anyhow!("{name} was disconnected"))? as usize };
            if n == 0 { continue; }
            let fs = &mut f[..n * ch];
            rt.fill(fs, ch);
            let bs = &mut b[..n * ch * bytes];
            for (o, x) in bs.chunks_exact_mut(bytes).zip(fs.iter()) {
                let x = x.clamp(-1.0, 1.0);
                match (float, bytes) {
                    (true, _) => o.copy_from_slice(&x.to_le_bytes()),
                    (_, 2) => o.copy_from_slice(&((x * 32767.0) as i16).to_le_bytes()),
                    (_, 3) => o.copy_from_slice(&((x * 8_388_607.0) as i32).to_le_bytes()[..3]),
                    _ => o.copy_from_slice(&((x as f64 * 2_147_483_647.0) as i32).to_le_bytes()),
                }
            }
            render.write_to_device(bs, None).map_err(|_| anyhow!("{name} was disconnected"))?;
            if !told {
                told = true;
                let ms = total as f64 / sr * 1000.0 * if exclusive { 2.0 } else { 1.0 };
                crate::log::note(format!("Sound runs: {name}, {sr} Hz, {ch} channels, {} bytes, block {n}, exclusive {exclusive}", bytes));
                *info.lock() = AudioInfo { text: format!("{name}, {} mode", if exclusive { "exclusive" } else { "shared" }), error: None, block_s: n as f64 / sr, latency_ms: ms, headphones: ch >= 4, asio: false, reopen: false, ..Default::default() };
            }
        }
        let _ = client.stop_stream();
        if !mm.is_null() { unsafe { AvRevertMmThreadCharacteristics(mm) }; }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn looks_again_when_something_is_plugged_in() {
        let run = |steady: bool| -> Vec<f64> {
            let mut w = Waiting::new(vec!["PC".into()], steady);
            (0..1200).map(|i| i as f64 * 0.05).filter(|t| w.due(*t, || if *t < 20.0 { vec!["PC".into()] } else { vec!["PC".into(), "DDJ-FLX10".into()] })).collect()
        };
        // ASIO: a few times at first, then only after the change.
        let t = run(false);
        assert_eq!(t.len(), 10, "{t:?}");
        assert!(t[4] < 15.2 && t[5] > 20.9 && t[5] < 22.2 && t[9] < 36.5, "{t:?}");
        let t = run(true);
        assert!(t.iter().filter(|x| **x < 20.0).count() >= 5 && t.windows(2).all(|w| w[1] - w[0] <= 3.1), "{t:?}");
    }
    #[test]
    fn second_output_follows_another_clock() {
        // Main at 44.1 kHz in blocks of 64; second at 48 kHz in blocks of 480, its crystal 0.02% fast.
        let m = Arc::new(Meters::default());
        m.rate.store(44100, Relaxed);
        let (mut p, c) = rtrb::RingBuffer::new(1 << 15);
        let mut s = Second::new(c, m, 48000.0);
        let (mut i, mut t, mut out) = (0u64, 0.0f64, Vec::<f32>::new());
        let mut next = 0.0;
        while t < 60.0 {
            for _ in 0..64 { let x = (i as f64 / 44100.0 * 441.0 * std::f64::consts::TAU).sin() as f32 * 0.5; let _ = p.push([x, x]); i += 1; }
            t += 64.0 / 44100.0;
            while next < t { let mut b = [0f32; 960]; s.fill(&mut b, 2); out.extend(b.iter().step_by(2)); next += 480.0 / 48009.6; }
        }
        let tail = &out[48000 * 5..];
        // A smooth sine all the way: no gaps, no jumps.
        let jump = tail.windows(3).map(|w| (w[2] - 2.0 * w[1] + w[0]).abs()).fold(0f32, f32::max);
        let level = (tail.iter().map(|x| x * x).sum::<f32>() / tail.len() as f32).sqrt();
        println!("largest bend {jump:.5}, level {level:.4}, buffer {:.0} frames", s.fill);
        assert!(jump < 0.0025 && (level - 0.3535).abs() < 0.002);
    }
}
