#![windows_subsystem = "windows"]
use spectredeck::app::{run, Args};

/// Only one at a time: two would fight over the sound device and the controller.
/// Brings the running one to the front instead. `--again` starts another anyway.
#[cfg(windows)]
fn already_running() -> bool {
    use windows_sys::Win32::{Foundation::{GetLastError, ERROR_ALREADY_EXISTS}, System::Threading::CreateMutexW, UI::WindowsAndMessaging::*};
    let w = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    unsafe {
        // Kept until the program ends.
        let m = CreateMutexW(std::ptr::null(), 0, w("SpectreDeck is running").as_ptr());
        if m.is_null() || GetLastError() != ERROR_ALREADY_EXISTS { return false; }
        let h = FindWindowW(std::ptr::null(), w(&format!("{} {}", spectredeck::app::NAME, spectredeck::app::VERSION)).as_ptr());
        if h.is_null() { MessageBoxW(std::ptr::null_mut(), w("Another SpectreDeck is already open. Close it first.").as_ptr(), w("SpectreDeck").as_ptr(), MB_ICONINFORMATION); }
        else { if IsIconic(h) != 0 { ShowWindow(h, SW_RESTORE); } SetForegroundWindow(h); }
    }
    true
}

fn main() -> eframe::Result {
    #[cfg(windows)]
    if !std::env::args().any(|a| a == "--again") && already_running() { return Ok(()); }
    let mut a = Args::default();
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        let deck = |s: Option<String>| s.map(|s| { let (p, b) = s.rsplit_once('@').unwrap_or((&s, "0")); (p.into(), b.parse().unwrap_or(0.0)) });
        match k.as_str() {
            "--db" => a.db = it.next().map(Into::into),
            "--load1" => a.load[0] = deck(it.next()),
            "--load2" => a.load[1] = deck(it.next()),
            "--load3" => a.load[2] = deck(it.next()),
            "--load4" => a.load[3] = deck(it.next()),
            "--rows" => for (d, x) in it.next().unwrap_or_default().split(',').enumerate().take(4) { a.rows[d] = x.parse().ok(); },
            "--window" => a.window = true,
            "--host-file" => a.host_file = it.next().map(Into::into),
            "--join-file" => a.join_file = it.next().map(Into::into),
            "--name" => a.name = it.next(),
            "--play" => a.play = true,
            "--knobs" => a.knobs = true,
            "--example" => a.example = true,
            "--settings" => a.settings = true,
            _ => {}
        }
    }
    run(a)
}
