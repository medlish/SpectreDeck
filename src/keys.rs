//! Musical keys: how they are written, and which ones go together.
use crate::midi::key_number;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Style { /** As rekordbox stores it. */ #[default] Library, Camelot, Musical }

/// A place on the Camelot wheel: 1 to 12, and whether it is minor (A).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Key { pub n: i32, pub minor: bool }
impl Key {
    /// From any way of writing it, moved by `shift` semitones.
    pub fn read(k: &str, shift: i32) -> Option<Self> {
        let x = key_number(k) as i32;
        if x == 0 { return None; }
        let root = (x - 1) / 2 + shift;
        Some(Self { n: (root * 7 + 7).rem_euclid(12) + 1, minor: x % 2 == 0 })
    }
    pub fn camelot(self) -> String { format!("{}{}", self.n, if self.minor { 'A' } else { 'B' }) }
    pub fn musical(self) -> &'static str {
        const MAJOR: [&str; 12] = ["B", "F#", "Db", "Ab", "Eb", "Bb", "F", "C", "G", "D", "A", "E"];
        const MINOR: [&str; 12] = ["Abm", "Ebm", "Bbm", "Fm", "Cm", "Gm", "Dm", "Am", "Em", "Bm", "F#m", "Dbm"];
        if self.minor { MINOR[self.n as usize - 1] } else { MAJOR[self.n as usize - 1] }
    }
    /// Steps apart on the wheel: 0 is the same key, 1 a neighbour or the relative
    /// key (8A with 7A, 9A and 8B), and so on.
    pub fn far(self, o: Self) -> i32 {
        let d = (self.n - o.n).rem_euclid(12);
        d.min(12 - d) + (self.minor != o.minor) as i32
    }
}
/// A key as text. Keys nobody knows stay as they are.
pub fn text(k: &str, style: Style, shift: i32) -> String {
    let Some(x) = Key::read(k, shift) else { return k.into() };
    match style {
        Style::Library if shift == 0 => k.into(),
        Style::Library if !k.trim().starts_with(|c: char| c.is_ascii_digit()) => x.musical().into(),
        Style::Musical => x.musical().into(),
        _ => x.camelot(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keys_translate_both_ways() {
        for (c, m) in [("8A", "Am"), ("8B", "C"), ("1A", "Abm"), ("1B", "B"), ("12A", "Dbm"), ("12B", "E"), ("5A", "Cm"), ("11B", "A"), ("6A", "Gm"), ("2B", "F#"), ("3A", "Bbm")] {
            assert_eq!((text(c, Style::Musical, 0).as_str(), text(m, Style::Camelot, 0).as_str()), (m, c));
        }
        // Every key survives the way there and back; other spellings are understood.
        for n in 1..=12 { for minor in [false, true] { let k = Key { n, minor }; assert_eq!((Key::read(&k.camelot(), 0), Key::read(k.musical(), 0)), (Some(k), Some(k))); } }
        assert_eq!((text("G#m", Style::Camelot, 0), text("D♭", Style::Camelot, 0), text("?", Style::Camelot, 0), text("8A", Style::Library, 0)), ("1A".into(), "3B".into(), "?".into(), "8A".into()));
        // Shifted: one semitone is seven steps on the wheel.
        assert_eq!((text("8A", Style::Library, 1), text("Am", Style::Library, 1), text("8A", Style::Musical, -2)), ("3A".into(), "Bbm".into(), "Gm".into()));
    }
    #[test]
    fn distance_on_the_wheel() {
        let k = |s: &str| Key::read(s, 0).unwrap();
        for (a, b, d) in [("8A", "Am", 0), ("8A", "9A", 1), ("8A", "7A", 1), ("8A", "8B", 1), ("8A", "9B", 2), ("12A", "1A", 1), ("12A", "2B", 3), ("8A", "2A", 6)] { assert_eq!((k(a).far(k(b)), k(b).far(k(a))), (d, d), "{a} {b}"); }
    }
}
