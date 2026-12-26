//! ASIO output, for controllers whose Windows driver offers its master and
//! headphone outputs only this way (such as the DDJ-FLX10).
//!
//! Written against the published ASIO 2.3 interface, which Steinberg licenses
//! under GPLv3 among others. ASIO is a trademark of Steinberg Media Technologies GmbH.
use crate::audio::{AudioCfg, AudioInfo, Rt};
use anyhow::{anyhow, bail, Result};
use parking_lot::Mutex;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering::*};
use windows_sys::core::GUID;
use windows_sys::Win32::System::{Com::*, Registry::*, Threading::*};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

#[repr(C)]
struct Vtbl {
    query: usize, add_ref: usize,
    release: unsafe extern "system" fn(*mut Drv) -> u32,
    init: unsafe extern "system" fn(*mut Drv, *mut c_void) -> i32,
    name: usize, version: usize,
    error: unsafe extern "system" fn(*mut Drv, *mut u8),
    start: unsafe extern "system" fn(*mut Drv) -> i32,
    stop: unsafe extern "system" fn(*mut Drv) -> i32,
    channels: unsafe extern "system" fn(*mut Drv, *mut i32, *mut i32) -> i32,
    latencies: unsafe extern "system" fn(*mut Drv, *mut i32, *mut i32) -> i32,
    buffer_size: unsafe extern "system" fn(*mut Drv, *mut i32, *mut i32, *mut i32, *mut i32) -> i32,
    can_rate: unsafe extern "system" fn(*mut Drv, f64) -> i32,
    get_rate: unsafe extern "system" fn(*mut Drv, *mut f64) -> i32,
    set_rate: unsafe extern "system" fn(*mut Drv, f64) -> i32,
    clocks: usize, set_clock: usize, sample_pos: usize,
    channel_info: unsafe extern "system" fn(*mut Drv, *mut ChannelInfo) -> i32,
    create: unsafe extern "system" fn(*mut Drv, *mut BufferInfo, i32, i32, *const Callbacks) -> i32,
    dispose: unsafe extern "system" fn(*mut Drv) -> i32,
    panel: unsafe extern "system" fn(*mut Drv) -> i32,
    future: usize,
    ready: unsafe extern "system" fn(*mut Drv) -> i32,
}
#[repr(C)]
struct Drv { v: *const Vtbl }
#[repr(C, packed(4))]
#[derive(Clone, Copy)]
struct BufferInfo { input: i32, channel: i32, buf: [*mut c_void; 2] }
#[repr(C, packed(4))]
struct ChannelInfo { channel: i32, input: i32, active: i32, group: i32, ty: i32, name: [u8; 32] }
#[repr(C)]
struct Callbacks {
    switch: unsafe extern "C" fn(i32, i32),
    rate: unsafe extern "C" fn(f64),
    message: unsafe extern "C" fn(i32, i32, *mut c_void, *mut f64) -> i32,
    switch_time: unsafe extern "C" fn(*mut c_void, i32, i32) -> *mut c_void,
}

/// ASIO callbacks carry no user pointer, so the one open stream lives here.
struct Stream { rt: Rt, drv: *mut Drv, out: [Option<([*mut c_void; 2], i32)>; 4], frames: usize, tmp: Vec<f32>, ready: bool, boosted: bool }
static STREAM: AtomicPtr<Stream> = AtomicPtr::new(std::ptr::null_mut());
static RESET: AtomicBool = AtomicBool::new(false);
static PANEL: AtomicBool = AtomicBool::new(false);
static OPEN: Mutex<()> = Mutex::new(());
pub fn show_panel() { PANEL.store(true, Relaxed); }

unsafe extern "C" fn on_switch(i: i32, _: i32) {
    TURNS.fetch_add(1, Relaxed);
    let s = STREAM.load(Acquire);
    if s.is_null() { return; }
    let s = &mut *s;
    if !s.boosted {
        s.boosted = true;
        let w: Vec<u16> = "Pro Audio\0".encode_utf16().collect();
        let mut t = 0;
        AvSetMmThreadCharacteristicsW(w.as_ptr(), &mut t);
    }
    s.rt.fill(&mut s.tmp, 4);
    for (c, o) in s.out.iter().enumerate() {
        let Some((b, ty)) = o else { continue };
        put(b[(i & 1) as usize] as *mut u8, *ty, &s.tmp, c, s.frames);
    }
    if s.ready { ((*(*s.drv).v).ready)(s.drv); }
}
unsafe fn put(p: *mut u8, ty: i32, src: &[f32], c: usize, n: usize) {
    for k in 0..n {
        let x = src[k * 4 + c].clamp(-1.0, 1.0);
        match ty {
            16 => (p as *mut i16).add(k).write_unaligned((x * 32767.0) as i16),
            17 => { let b = ((x * 8_388_607.0) as i32).to_le_bytes(); std::ptr::copy_nonoverlapping(b.as_ptr(), p.add(k * 3), 3) }
            18 => (p as *mut i32).add(k).write_unaligned((x as f64 * 2_147_483_647.0) as i32),
            19 => (p as *mut f32).add(k).write_unaligned(x),
            20 => (p as *mut f64).add(k).write_unaligned(x as f64),
            24 => (p as *mut i32).add(k).write_unaligned((x * 32767.0) as i32),
            25 => (p as *mut i32).add(k).write_unaligned((x * 131_071.0) as i32),
            26 => (p as *mut i32).add(k).write_unaligned((x * 524_287.0) as i32),
            _ => (p as *mut i32).add(k).write_unaligned((x * 8_388_607.0) as i32),
        }
    }
}
unsafe extern "C" fn on_rate(_: f64) { RESET.store(true, Relaxed); }
unsafe extern "C" fn on_message(sel: i32, val: i32, _: *mut c_void, _: *mut f64) -> i32 {
    match sel {
        1 => (1..=6).contains(&val) as i32,
        2 => 2,
        3 | 4 => { RESET.store(true, Relaxed); 1 }
        5 | 6 => 1,
        _ => 0,
    }
}
unsafe extern "C" fn on_switch_time(_: *mut c_void, i: i32, d: i32) -> *mut c_void { on_switch(i, d); std::ptr::null_mut() }
static CALLBACKS: Callbacks = Callbacks { switch: on_switch, rate: on_rate, message: on_message, switch_time: on_switch_time };

fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain([0]).collect() }
fn read(key: &str, value: &str) -> Option<String> {
    let mut b = [0u16; 256];
    let mut n = 512u32;
    let r = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, wide(key).as_ptr(), wide(value).as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), b.as_mut_ptr().cast(), &mut n) };
    (r == 0).then(|| String::from_utf16_lossy(&b[..(n as usize / 2).saturating_sub(1)]))
}

pub fn drivers() -> Vec<String> {
    let mut v = vec![];
    unsafe {
        let mut k = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, wide("SOFTWARE\\ASIO").as_ptr(), 0, KEY_READ, &mut k) != 0 { return v; }
        for i in 0..64 {
            let mut b = [0u16; 256];
            let mut n = 256;
            if RegEnumKeyExW(k, i, b.as_mut_ptr(), &mut n, std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) != 0 { break; }
            v.push(String::from_utf16_lossy(&b[..n as usize]));
        }
        RegCloseKey(k);
    }
    v
}

/// Counts the blocks the driver has asked for.
static TURNS: AtomicU32 = AtomicU32::new(0);
struct Guard(*mut Drv);
impl Guard {
    fn v(&self) -> &Vtbl { unsafe { &*(*self.0).v } }
    fn why(&self, what: &str) -> anyhow::Error {
        let mut b = [0u8; 256];
        unsafe { (self.v().error)(self.0, b.as_mut_ptr()) };
        let s = String::from_utf8_lossy(&b[..b.iter().position(|x| *x == 0).unwrap_or(0)]).into_owned();
        if s.is_empty() { anyhow!("{what}") } else { anyhow!("{what} ({s})") }
    }
}
impl Drop for Guard { fn drop(&mut self) { unsafe { (self.v().release)(self.0); } } }

/// Loads the driver and connects it to its device.
unsafe fn load(driver: &str) -> Result<Guard> {
    let id = read(&format!("SOFTWARE\\ASIO\\{driver}"), "CLSID").ok_or_else(|| anyhow!("The {driver} driver is no longer installed"))?;
    CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
    let mut clsid: GUID = std::mem::zeroed();
    if CLSIDFromString(wide(&id).as_ptr(), &mut clsid) != 0 { bail!("The {driver} driver is not installed correctly"); }
    let mut p = std::ptr::null_mut();
    // ASIO drivers use their class id as interface id, too.
    if CoCreateInstance(&clsid, std::ptr::null_mut(), CLSCTX_INPROC_SERVER, &clsid, &mut p) != 0 || p.is_null() { bail!("The {driver} driver could not be loaded"); }
    let g = Guard(p as *mut Drv);
    let (d, v) = (g.0, g.v());
    if (v.init)(d, GetDesktopWindow() as *mut c_void) == 0 { return Err(g.why(&format!("{driver} did not start. Connect the controller and close other DJ software"))); }
    Ok(g)
}
/// Whether the driver finds its device now.
pub fn ready(driver: &str) -> Result<()> { let _one = OPEN.lock(); unsafe { load(driver).map(|_| ()) } }

/// Which Windows this is, for the log.
pub fn windows() -> String {
    let k = "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion";
    format!("{} {}, build {}", read(k, "ProductName").unwrap_or_default(), read(k, "DisplayVersion").unwrap_or_default(), read(k, "CurrentBuild").unwrap_or_default())
}
/// Runs until `stop`. Returns `Ok(true)` when the driver asks to be reopened.
pub fn run(driver: &str, cfg: &AudioCfg, make: &mut dyn FnMut(f64) -> Option<Rt>, info: &Mutex<AudioInfo>, stop: &AtomicBool) -> Result<bool> {
    let _one = OPEN.lock();
    RESET.store(false, Relaxed);
    unsafe {
        let g = load(driver)?;
        let (d, v) = (g.0, g.v());
        let (mut ni, mut no) = (0, 0);
        if (v.channels)(d, &mut ni, &mut no) != 0 || no < 2 { return Err(g.why("This driver has no outputs")); }

        let mut rate = 0.0;
        if (v.get_rate)(d, &mut rate) != 0 || rate < 8000.0 { rate = 44100.0; if (v.can_rate)(d, rate) == 0 { (v.set_rate)(d, rate); } }
        let (mut lo, mut hi, mut pref, mut gran) = (0, 0, 0, 0);
        if (v.buffer_size)(d, &mut lo, &mut hi, &mut pref, &mut gran) != 0 { return Err(g.why("The driver did not report its buffer size")); }
        let want = (cfg.ms as f64 / 1000.0 * rate) as i32;
        let sizes: Vec<i32> = if gran < 0 { (0..16).map(|k| 1 << k).filter(|x| (lo..=hi).contains(x)).collect() } else if gran == 0 || lo == hi { vec![pref] } else { (0..).map(|k| lo + k * gran).take_while(|x| *x <= hi).take(4096).collect() };
        let size = sizes.iter().copied().min_by_key(|x| (x - want).abs()).unwrap_or(pref);

        // Which outputs? Pioneer drivers name them; otherwise 1/2 and 3/4.
        let mut names = vec![];
        for c in 0..no.min(32) {
            let mut i = ChannelInfo { channel: c, input: 0, active: 0, group: 0, ty: 0, name: [0; 32] };
            (v.channel_info)(d, &mut i);
            let n = i.name;
            names.push(String::from_utf8_lossy(&n[..n.iter().position(|x| *x == 0).unwrap_or(32)]).to_uppercase());
        }
        let find = |w: &[&str]| -> Option<i32> { names.windows(2).position(|p| w.iter().any(|w| p[0].contains(w) && p[1].contains(w))).map(|x| x as i32) };
        // A driver for several devices (such as ASIO4ALL) may list the PC's own sound
        // first: the controller's name is a better sign then.
        let ddj = names.iter().position(|n| ["DDJ", "XDJ"].iter().any(|w| n.contains(w))).map(|x| x as i32);
        let main = if (0..no - 1).contains(&cfg.main) { cfg.main } else { find(&["MASTER", "MAIN"]).or(ddj.filter(|d| d + 1 < no)).unwrap_or(0) };
        let phones = find(&["PHONES", "HEADPHONE"]).or((main + 3 < no).then_some(main + 2)).filter(|p| *p != main);
        let phones = if (0..no - 1).contains(&cfg.phones) && cfg.phones != main { Some(cfg.phones) } else { phones };
        let mut bufs = vec![];
        for c in [main, main + 1].into_iter().chain(phones.into_iter().flat_map(|p| [p, p + 1])) { bufs.push(BufferInfo { input: 0, channel: c, buf: [std::ptr::null_mut(); 2] }); }

        let mut frames = size;
        if (v.create)(d, bufs.as_mut_ptr(), bufs.len() as i32, size, &CALLBACKS) != 0 {
            frames = pref;
            if (v.create)(d, bufs.as_mut_ptr(), bufs.len() as i32, pref, &CALLBACKS) != 0 { return Err(g.why("The driver refused the buffer size")); }
        }
        let mut out = [None; 4];
        for (k, b) in bufs.iter().enumerate() {
            let mut i = ChannelInfo { channel: b.channel, input: 0, active: 0, group: 0, ty: 0, name: [0; 32] };
            (v.channel_info)(d, &mut i);
            if !matches!(i.ty, 16..=20 | 24..=27) { (v.dispose)(d); bail!("{driver} uses a sample format SpectreDeck does not know ({})", { i.ty }); }
            let buf = b.buf;
            out[k] = Some((buf, i.ty));
        }
        let Some(rt) = make(rate) else { (v.dispose)(d); return Ok(false) };
        let ready = (v.ready)(d) == 0;
        let s = Box::into_raw(Box::new(Stream { rt, drv: d, out, frames: frames as usize, tmp: vec![0.0; frames as usize * 4], ready, boosted: false }));
        STREAM.store(s, Release);
        let close = || {
            (v.stop)(d);
            STREAM.store(std::ptr::null_mut(), Release);
            std::thread::sleep(std::time::Duration::from_millis(30));
            (v.dispose)(d);
            drop(Box::from_raw(s));
        };
        if (v.start)(d) != 0 { let e = g.why("The driver did not start playing"); close(); return Err(e); }
        let lo_size = lo;
        let (mut li, mut lo) = (0, 0);
        (v.latencies)(d, &mut li, &mut lo);
        crate::log::note(format!("Sound runs: {driver} (ASIO), {rate} Hz, block {frames} of {lo_size}..{hi}, outputs {names:?}, master {main}, headphones {phones:?}"));
        *info.lock() = AudioInfo { outs: names.clone(), pair: (main, phones.unwrap_or(-1)), text: driver.to_string(), error: None, block_s: frames as f64 / rate, latency_ms: lo.max(frames) as f64 / rate * 1000.0, headphones: phones.is_some(), asio: true, reopen: false };

        // Some drivers talk to their panel through this thread's message queue.
        let mut m: MSG = std::mem::zeroed();
        let (mut turns, mut last) = (TURNS.load(Relaxed), std::time::Instant::now());
        while !stop.load(Relaxed) && !RESET.load(Relaxed) {
            while PeekMessageW(&mut m, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 { TranslateMessage(&m); DispatchMessageW(&m); }
            // An unplugged controller says nothing: the driver just stops asking for sound.
            let n = TURNS.load(Relaxed);
            if n != turns { turns = n; last = std::time::Instant::now(); }
            if last.elapsed().as_secs() >= 3 { close(); bail!("{driver} stopped responding. Is the controller switched on and connected?"); }
            if PANEL.swap(false, Relaxed) { (v.panel)(d); }
            Sleep(5);
        }
        close();
        Ok(!stop.load(Relaxed))
    }
}
