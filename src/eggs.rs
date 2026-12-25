//! Little surprises. They only ever draw a picture; no deck behaves differently.
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Egg { Wink, HighFive, Acid }
/// Time per picture, about what the jog displays can take.
pub const FRAME: Duration = Duration::from_millis(140);
pub const SIZE: usize = 240;
pub fn length(e: Egg) -> usize { match e { Egg::Wink => 24, Egg::HighFive => 16, Egg::Acid => 24 } }

type P = (f32, f32);
fn capsule(p: P, a: P, b: P, r: f32) -> f32 {
    let (x, y) = (b.0 - a.0, b.1 - a.1);
    let t = (((p.0 - a.0) * x + (p.1 - a.1) * y) / (x * x + y * y).max(1e-6)).clamp(0.0, 1.0);
    ((p.0 - a.0 - x * t).powi(2) + (p.1 - a.1 - y * t).powi(2)).sqrt() - r
}
/// The lower half of a circle line, from ear to ear.
fn smile(p: P, c: P, r: f32, w: f32) -> f32 {
    let (x, y) = (p.0 - c.0, p.1 - c.1);
    let a = x.atan2(y).clamp(-1.15, 1.15);
    ((x - r * a.sin()).powi(2) + (y - r * a.cos()).powi(2)).sqrt() - w
}
/// A raised hand of about 60 units, `s` = 1 or -1 for the side of the thumb.
fn hand(p: P, c: P, s: f32) -> f32 {
    let q = ((p.0 - c.0) * s, p.1 - c.1);
    let mut d = capsule(q, (-9.0, 12.0), (9.0, 12.0), 15.0).min(capsule(q, (-8.0, 22.0), (8.0, 22.0), 13.0));
    for (i, l) in [30.0, 37.0, 35.0, 26.0].into_iter().enumerate() { let x = -17.0 + i as f32 * 11.4; d = d.min(capsule(q, (x, 6.0), (x * 1.18, -l), 5.0)); }
    d.min(capsule(q, (14.0, 22.0), (32.0, 2.0), 5.5))
}

/// One picture, 0..1 in time, as r, g, b bytes.
pub fn draw(e: Egg, n: usize) -> Vec<u8> {
    let t = n as f32 / length(e) as f32;
    let mut o = Vec::with_capacity(SIZE * SIZE * 3);
    let ease = |x: f32| { let x = x.clamp(0.0, 1.0); x * x * (3.0 - 2.0 * x) };
    for y in 0..SIZE { for x in 0..SIZE {
        let p = (x as f32 - 119.5, y as f32 - 119.5);
        let mut c = [18f32; 3];
        // Colour over what is there, with a soft edge.
        let mut over = |d: f32, k: [f32; 3]| { let a = (0.5 - d).clamp(0.0, 1.0); for i in 0..3 { c[i] += (k[i] - c[i]) * a; } };
        match e {
            Egg::Wink | Egg::Acid => {
                let pop = ease(t * 8.0).min(ease((1.0 - t) * 8.0));
                let turn = if e == Egg::Acid { t * std::f32::consts::TAU } else { (t * 12.0).sin() * 0.10 };
                let k = 1.0 / (0.05 + 0.95 * pop);
                let q = ((p.0 * turn.cos() + p.1 * turn.sin()) * k, (p.1 * turn.cos() - p.0 * turn.sin()) * k);
                let ink = [30.0, 24.0, 10.0];
                over(capsule(q, (0.0, 0.0), (0.0, 0.0), 96.0) / k, [255.0, 214.0, 30.0]);
                over((capsule(q, (0.0, 0.0), (0.0, 0.0), 96.0).abs() - 3.0) / k, ink);
                over(capsule(q, (-32.0, -36.0), (-32.0, -18.0), 10.0) / k, ink);
                // The right eye closes twice.
                let shut = if e == Egg::Wink { let w = (t * 2.0).fract(); ease((w - 0.35) * 9.0).min(ease((0.75 - w) * 9.0)) } else { 0.0 };
                let h = 9.0 * (1.0 - shut);
                over(capsule(q, (32.0 - 12.0 * shut, -27.0 - h + 3.0 * shut), (32.0 + 12.0 * shut, -27.0 + h + 3.0 * shut), 10.0 - 5.5 * shut) / k, ink);
                over(smile(q, (6.0 * shut, -4.0), 58.0 + 3.0 * shut, 5.0) / k, ink);
            }
            Egg::HighFive => {
                // Two hands in the colours of the two DJs meet in the middle.
                let gap = if t < 0.35 { 95.0 * (1.0 - ease(t / 0.35)) } else if t < 0.55 { 0.0 } else { 14.0 * ease((t - 0.55) * 4.0) };
                let burst = ((t - 0.33) * 5.0).clamp(0.0, 1.0);
                if burst > 0.0 && burst < 1.0 { for i in 0..12 {
                    let a = i as f32 / 12.0 * std::f32::consts::TAU + 0.26;
                    let (r0, r1) = (58.0 + 40.0 * burst, 66.0 + 44.0 * burst);
                    over(capsule(p, (a.cos() * r0, a.sin() * r0), (a.cos() * r1, a.sin() * r1), 3.0 * (1.0 - burst)), [255.0, 255.0, 255.0]);
                } }
                over(hand(p, (-26.0 - gap, 4.0), -1.0), [74.0, 168.0, 255.0]);
                over(hand(p, (26.0 + gap, 4.0), 1.0), [208.0, 124.0, 255.0]);
            }
        }
        o.extend(c.map(|v| v as u8));
    } }
    o
}
/// The best moment as a JPEG, for the artwork view of a jog display.
pub fn still(e: Egg) -> Vec<u8> {
    let n = match e { Egg::Wink => 13, Egg::HighFive => 6, Egg::Acid => 8 };
    let mut j = vec![];
    let _ = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut j, 80).encode(&draw(e, n), SIZE as u32, SIZE as u32, image::ExtendedColorType::Rgb8);
    j
}
/// How many beats a surprise runs along the waveform of a jog display.
pub const BEATS: i64 = 8;
/// A surprise as a waveform: one figure per beat. The display mirrors every
/// column around the middle, so the figures lie on their side. `n` is the beat
/// from the start, `x` 0..1 the place within it; gives colour (0..7) and height (0..1).
pub fn wave(e: Egg, n: i64, x: f32) -> ([u16; 3], f32) {
    const YELLOW: [u16; 3] = [7, 6, 0];
    let c = x * 2.0 - 1.0;
    let ball = |r: f32| (1.0 - (c / r).powi(2)).max(0.0).sqrt();
    match e {
        // Smiling faces need eyes, which a column cannot have: suns and a heart.
        Egg::Wink if n % 4 == 3 => {
            // A heart with its point to the right: two round lobes, then straight in.
            let h = if c < -0.35 { 0.62 + 0.38 * (1.0 - ((c + 0.35) / 0.5).powi(2)).max(0.0).sqrt() } else { ((0.85 - c) / 1.2).max(0.0) };
            ([7, 0, 2], if c < -0.85 || c > 0.85 { 0.0 } else { h.min(1.0) })
        }
        Egg::Wink => (YELLOW, ball(0.8)),
        // The two DJs in turn, in their colours.
        Egg::HighFive => (if n % 2 == 0 { [2, 5, 7] } else { [6, 3, 7] }, (1.0 - c.abs() / 0.8).max(0.0)),
        Egg::Acid => {
            let k = (n as f32 + x) * 1.7;
            let w = |o: f32| ((k + o) * std::f32::consts::TAU / 3.0).sin().max(0.0) * 7.0;
            ([w(0.0) as u16, 7, w(1.5) as u16], 0.35 + 0.6 * ((n as f32 + x) * std::f32::consts::TAU).sin().abs())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn figures_stay_within_the_display() {
        for e in [Egg::Wink, Egg::HighFive, Egg::Acid] {
            assert!((0..length(e)).all(|n| draw(e, n).len() == SIZE * SIZE * 3));
            let j = still(e);
            assert!(j.len() > 1000 && j.len() <= crate::model::ART_MAX);
            if let Ok(d) = std::env::var("SPECTREDECK_EGGS") { std::fs::write(format!("{d}/{e:?}.jpg"), &j).unwrap(); }
            let mut px = vec![0u8; 8 * 60 * 64 * 3];
            for i in 0..480 {
                let (c, h) = wave(e, i as i64 / 60, (i % 60) as f32 / 60.0);
                assert!(c.iter().all(|v| *v < 8) && (0.0..=1.0).contains(&h), "{e:?} {i}: {c:?} {h}");
                for y in 0..64 { if (y as f32 - 31.5).abs() < h * 32.0 { for k in 0..3 { px[(y * 480 + i) * 3 + k] = (c[k] * 36) as u8; } } }
            }
            if let Ok(d) = std::env::var("SPECTREDECK_EGGS") { image::save_buffer(format!("{d}/{e:?}.png"), &px, 480, 64, image::ExtendedColorType::Rgb8).unwrap(); }
        }
    }
}
