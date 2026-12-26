//! What happened, for finding faults: one small text file per start, written by
//! its own thread, so that sound and controllers never wait for the disk. It holds
//! no track names, no session codes and no library key; your user folder is
//! written as "~".
use crossbeam_channel::{bounded, unbounded, Sender};
use parking_lot::Mutex;
use std::collections::VecDeque;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

const FILES: usize = 10;
const LARGEST: usize = 2 << 20;
/// Lines kept for the report.
const TAIL: usize = 300;

enum Msg { Line(String), Done(Sender<()>) }
struct Log { tx: Sender<Msg>, tail: Mutex<VecDeque<String>>, home: Option<String>, dir: PathBuf }
static LOG: OnceLock<Log> = OnceLock::new();

/// Begins the log in this folder. Crashes are written to it as well.
pub fn start(dir: PathBuf) {
    let home = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).ok().filter(|h| h.len() > 3);
    let (tx, rx) = unbounded();
    if LOG.set(Log { tx, tail: Default::default(), home, dir: dir.clone() }).is_err() { return; }
    let _ = std::thread::Builder::new().name("log".into()).spawn(move || {
        let mut f = create(&dir);
        let mut size = 0;
        for m in rx {
            match m {
                Msg::Line(l) => if size < LARGEST {
                    size += l.len() + 2;
                    if let Some(f) = &mut f { let _ = write!(f, "{l}\r\n"); if size >= LARGEST { let _ = write!(f, "The log is full.\r\n"); } }
                },
                Msg::Done(t) => { if let Some(f) = &mut f { let _ = f.sync_data(); } let _ = t.send(()); }
            }
        }
    });
    let old = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |p| {
        let what = p.payload().downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.payload().downcast_ref::<String>().cloned()).unwrap_or_default();
        note(format!("CRASH in thread {:?} at {}: {what}", std::thread::current().name().unwrap_or("?"), p.location().map_or(String::new(), |l| format!("{}:{}", l.file(), l.line()))));
        flush();
        old(p);
    }));
}
/// A new file; only the newest ones are kept.
fn create(dir: &Path) -> Option<std::fs::File> {
    std::fs::create_dir_all(dir).ok()?;
    let mut have: Vec<PathBuf> = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).filter(|p| p.file_name().map_or(false, |n| { let n = n.to_string_lossy(); n.starts_with("SpectreDeck ") && n.ends_with(".txt") })).collect();
    have.sort();
    for p in have.iter().take((have.len() + 1).saturating_sub(FILES)) { let _ = std::fs::remove_file(p); }
    std::fs::File::create(dir.join(chrono::Local::now().format("SpectreDeck %Y-%m-%d %H-%M-%S.txt").to_string())).ok()
}
pub fn note(s: impl AsRef<str>) {
    let Some(l) = LOG.get() else { return };
    let mut s = s.as_ref().replace(['\r', '\n'], " ");
    if let Some(h) = &l.home { s = s.replace(h.as_str(), "~"); }
    let s = format!("{} {s}", chrono::Local::now().format("%H:%M:%S%.3f"));
    { let mut t = l.tail.lock(); if t.len() >= TAIL { t.pop_front(); } t.push_back(s.clone()); }
    let _ = l.tx.send(Msg::Line(s));
}
/// Waits until everything is on the disk.
pub fn flush() {
    let Some(l) = LOG.get() else { return };
    let (a, b) = bounded(1);
    if l.tx.send(Msg::Done(a)).is_ok() { let _ = b.recv_timeout(Duration::from_secs(1)); }
}
/// The newest lines.
pub fn tail() -> String { LOG.get().map_or(String::new(), |l| l.tail.lock().iter().map(|s| format!("{s}\n")).collect()) }
pub fn folder() -> Option<PathBuf> { LOG.get().map(|l| l.dir.clone()) }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_the_newest_files_and_no_user_name() {
        let dir = std::env::temp_dir().join(format!("spectredeck-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for i in 10..30 { std::fs::write(dir.join(format!("SpectreDeck 2020-01-{i} 00-00-00.txt")), "x").unwrap(); }
        std::fs::write(dir.join("mine.txt"), "stays").unwrap();
        start(dir.clone());
        let home = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).unwrap();
        note(format!("Opened {home}/x\nnext"));
        let _ = std::thread::Builder::new().name("shaky".into()).spawn(|| { if dir_is_sad() { panic!("on purpose"); } }).unwrap().join();
        flush();
        let mut f: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().into_string().unwrap()).collect();
        f.sort();
        assert_eq!(f.len(), FILES + 1);
        assert!(f.contains(&"mine.txt".to_string()) && f.contains(&"SpectreDeck 2020-01-29 00-00-00.txt".to_string()));
        let t = std::fs::read_to_string(dir.join(&f[f.len() - 2])).unwrap();
        assert!(t.contains("Opened ~/x next") && !t.contains(&home), "{t}");
        assert!(t.contains("CRASH in thread \"shaky\"") && t.contains("on purpose"), "{t}");
        let _ = std::fs::remove_dir_all(&dir);
    }
    fn dir_is_sad() -> bool { true }
}
