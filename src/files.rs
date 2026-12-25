//! Which tracks of the open list can be played: looks for the files on a thread
//! of its own, because a sleeping disk or a network drive can take seconds.
use crossbeam_channel::{unbounded, RecvTimeoutError, Sender};
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gone { /** The file is not where rekordbox says. */ Missing, /** From a streaming service: there never was a file. */ Streaming }

/// Looks at a path. A drive letter or a slash makes it a file; "service:id" does not.
pub fn look(p: &str) -> Option<Gone> {
    let b = p.as_bytes();
    let local = b.first().map_or(false, |c| *c == b'/' || *c == b'\\') || b.len() > 2 && b[1] == b':' && b[0].is_ascii_alphabetic();
    if Path::new(p).is_file() { None } else if local || p.is_empty() { Some(Gone::Missing) } else { Some(Gone::Streaming) }
}
/// Where a file lives: the first part of its path, so a removed drive is noticed
/// by asking for one of its files.
fn home(p: &str) -> String { p.split(['/', '\\']).filter(|s| !s.is_empty()).take(2).collect::<Vec<_>>().join("/") }

pub struct Files { tx: Sender<Vec<String>>, gone: Arc<Mutex<HashMap<String, Gone>>> }
impl Files {
    pub fn start() -> Self { Self::every(Duration::from_secs(10)) }
    fn every(pause: Duration) -> Self {
        let (tx, rx) = unbounded::<Vec<String>>();
        let gone: Arc<Mutex<HashMap<String, Gone>>> = Default::default();
        let out = gone.clone();
        let _ = std::thread::Builder::new().name("files".into()).spawn(move || {
            // An empty card reader must not open a Windows message.
            #[cfg(windows)]
            unsafe { windows_sys::Win32::System::Diagnostics::Debug::SetThreadErrorMode(windows_sys::Win32::System::Diagnostics::Debug::SEM_FAILCRITICALERRORS, std::ptr::null_mut()); }
            let mut list: Vec<String> = vec![];
            let mut all = false;
            loop {
                match rx.recv_timeout(if all { Duration::ZERO } else { pause }) {
                    Ok(l) => { list = rx.try_iter().last().unwrap_or(l); all = true; }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
                if std::mem::take(&mut all) {
                    for p in &list {
                        if !rx.is_empty() { break; }
                        match look(p) { Some(g) => { out.lock().insert(p.clone(), g); } None => { out.lock().remove(p); } }
                    }
                    continue;
                }
                // Between times only what may have come back, and one file of every
                // place to see whether it is still there.
                let known = out.lock().clone();
                let mut seen = HashSet::new();
                for p in list.iter().filter(|p| known.get(*p) == Some(&Gone::Missing)).take(300) { all |= look(p).is_none(); }
                for p in list.iter().filter(|p| !known.contains_key(*p) && seen.insert(home(p))) { all |= look(p).is_some(); }
            }
        });
        Self { tx, gone }
    }
    /// The list now on screen.
    pub fn check(&self, paths: Vec<String>) { let _ = self.tx.send(paths); }
    pub fn gone(&self, path: &str) -> Option<Gone> { self.gone.lock().get(path).copied() }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn notices_files_that_go_and_come_back() {
        let dir = std::env::temp_dir().join(format!("spectredeck-files-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = |n: &str| dir.join(n).to_string_lossy().into_owned();
        std::fs::write(p("a.mp3"), b"x").unwrap();
        let f = Files::every(Duration::from_millis(20));
        let wait = |what: &dyn Fn() -> bool| { for _ in 0..200 { if what() { return true; } std::thread::sleep(Duration::from_millis(10)); } false };
        let list = vec![p("a.mp3"), p("b.mp3"), "tidal:tracks:123".into(), String::new()];
        f.check(list.clone());
        assert!(wait(&|| f.gone(&list[1]) == Some(Gone::Missing) && f.gone(&list[2]) == Some(Gone::Streaming) && f.gone("") == Some(Gone::Missing)));
        assert_eq!(f.gone(&list[0]), None);
        // The missing one appears, the other one goes: both show without reopening the list.
        std::fs::rename(p("a.mp3"), p("b.mp3")).unwrap();
        assert!(wait(&|| f.gone(&list[0]) == Some(Gone::Missing) && f.gone(&list[1]).is_none()));
        assert_eq!(look("C:/x/none.mp3"), Some(Gone::Missing));
        let _ = std::fs::remove_dir_all(dir);
    }
}
