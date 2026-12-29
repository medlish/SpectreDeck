//! Our own tempo and beat grid, for tracks no library has analysed.
//!
//! Club music keeps one tempo from start to end, so the whole track is measured
//! at once: the longer a track runs, the more exactly its tempo is known.
use crate::model::Grid;

/// What the ear would tap along to: how suddenly the sound gets louder, in steps
/// of about 2.5 ms, and how loud it is.
pub struct Envelope {
    /// Seconds per step.
    pub hop: f64,
    /// Attacks in the bass, mids and highs, then loudness of the same.
    pub bands: [Vec<f32>; 6],
}

/// How loud bass, mids and highs are, in steps of about 2.5 ms, and the seconds per step.
pub fn loudness(audio: &[f32], rate: f64) -> (f64, [Vec<f32>; 3]) {
    let step = (rate / 400.0).round().max(1.0) as usize;
    let hop = step as f64 / rate;
    let k = |f: f64| (1.0 - (-std::f64::consts::TAU * f / rate).exp()) as f32;
    let (kl, kh) = (k(140.0), k(3000.0));
    let (mut l1, mut l2, mut l3, mut h1) = (0f32, 0f32, 0f32, 0f32);
    // Loudness follows a rise at once and falls slowly, else every wave of a
    // bass note would count as an attack of its own.
    let fall = [0.030, 0.015, 0.008].map(|s: f64| (-hop / s).exp() as f32);
    let mut held = [0f32; 3];
    let mut loud: [Vec<f32>; 3] = Default::default();
    for c in audio.chunks_exact(step * 2) {
        let mut m = [0f32; 3];
        for f in c.chunks_exact(2) {
            let x = (f[0] + f[1]) * 0.5;
            l1 += (x - l1) * kl; l2 += (l1 - l2) * kl; l3 += (l2 - l3) * kl; h1 += (x - h1) * kh;
            m[0] = m[0].max(l3.abs()); m[1] = m[1].max((h1 - l1).abs()); m[2] = m[2].max((x - h1).abs());
        }
        for b in 0..3 { held[b] = m[b].max(held[b] * fall[b]); loud[b].push(held[b]); }
    }
    (hop, loud)
}

impl Envelope {
    pub fn of(audio: &[f32], rate: f64) -> Self {
        let (hop, loud) = loudness(audio, rate);
        let rise = |v: &Vec<f32>| -> Vec<f32> {
            let mut s = v.clone();
            s.sort_by(f32::total_cmp);
            let top = s.get(s.len() * 95 / 100).copied().unwrap_or(0.0).max(1e-6);
            let l: Vec<f32> = v.iter().map(|x| (1.0 + 30.0 * x / top).ln()).collect();
            (0..l.len()).map(|i| if i < 4 { 0.0 } else { (l[i] - l[i - 4]).max(0.0) }).collect()
        };
        let [a, b, c] = loud;
        Self { hop, bands: [rise(&a), rise(&b), rise(&c), a, b, c] }
    }
}

/// Tempos the search covers. Nearly all club music sits well inside.
const SLOW: f64 = 70.0;
const FAST: f64 = 200.0;

/// The beat grid, or `None` for a track without a beat to speak of.
pub fn find(e: &Envelope) -> Option<Grid> {
    let (few, wide) = tapping(e)?;
    at(e, settle(&few, wide, coarse(&few, wide)?))
}

/// The beat grid nearest to a tempo that someone tapped.
pub fn near(e: &Envelope, tapped: f64) -> Option<Grid> {
    let (few, wide) = tapping(e)?;
    at(e, exact(&few, wide, tapped, 0.03))
}

/// All attacks in one line, in steps of 10 ms: they do for the tempo.
fn tapping(e: &Envelope) -> Option<(Vec<f32>, f64)> {
    if e.bands[0].len() as f64 * e.hop < 8.0 { return None; }
    let all: Vec<f32> = level((0..e.bands[0].len()).map(|i| e.bands[0][i] * 1.5 + e.bands[1][i] + e.bands[2][i] * 0.7).collect());
    let q = (0.010 / e.hop).round().max(1.0) as usize;
    Some((all.chunks(q).map(|c| c.iter().sum()).collect(), e.hop * q as f64))
}

/// The beat grid where the tempo is known already.
pub fn at(e: &Envelope, bpm: f64) -> Option<Grid> {
    let len = e.bands[0].len() as f64 * e.hop;
    if len < 8.0 || !(20.0..=400.0).contains(&bpm) { return None; }
    let mut g = Grid::constant(bpm, phase(e, 60.0 / bpm), len);
    g.first = bar(e, &g);
    Some(g)
}

/// Without its average, so that a loud passage does not outweigh the rest.
fn level(v: Vec<f32>) -> Vec<f32> {
    let m = v.iter().sum::<f32>() / v.len().max(1) as f32;
    v.into_iter().map(|x| (x - m).min(m * 12.0)).collect()
}

/// The tempo to within about half a percent: how alike the track is to itself
/// one, two, three ... beats later.
fn coarse(v: &[f32], hop: f64) -> Option<f64> {
    let beats = [(1.0, 1.0), (2.0, 1.0), (3.0, 0.5), (4.0, 1.5), (8.0, 1.0), (16.0, 1.0)];
    let most = (16.0 * 60.0 / SLOW / hop) as usize + 3;
    if v.len() < most * 2 { return None; }
    let same: Vec<f32> = (0..most).map(|l| v.iter().zip(&v[l..]).map(|(a, b)| a * b).sum::<f32>() / (v.len() - l) as f32).collect();
    let near = |t: f64| { let x = t / hop; let i = x as usize; let f = (x - i as f64) as f32; (same[i] * (1.0 - f) + same[i + 1] * f) as f64 };
    let mut best = (0.0, 0.0);
    let mut b = SLOW;
    while b <= FAST {
        let s: f64 = beats.iter().map(|(n, w)| w * near(n * 60.0 / b)).sum();
        let s = s * usual(b);
        if s > best.1 { best = (b, s); }
        b *= 1.001;
    }
    (best.1 > 0.0).then_some(best.0)
}

/// Half and double of a tempo fit just as well. What people dance to decides, so
/// a track at 90 with busy hats can come out as 180.
fn usual(bpm: f64) -> f64 { let x = (bpm / 135.0).log2() / 0.7; (-0.5 * x * x).exp() }

/// Dotted and three-against-four rhythms can pass for the beat. The real one is
/// where the attacks of the whole track fall on top of each other.
fn settle(v: &[f32], hop: f64, rough: f64) -> f64 {
    let first = exact(v, hop, rough, 0.008);
    let (mut best, mut top) = (first, stacked(v, hop, first) * 1.25);
    for k in [2.0 / 3.0, 0.75, 4.0 / 3.0, 1.5] {
        if !(SLOW..=FAST).contains(&(rough * k)) { continue; }
        let b = exact(v, hop, rough * k, 0.008);
        let s = stacked(v, hop, b);
        // Slower ones come first, and win where one is the double of the other.
        if s > top { (best, top) = (b, s * 1.1); }
    }
    best
}

/// The track laid over itself beat by beat.
fn fold(v: &[f32], hop: f64, beat: f64, n: usize) -> Vec<f64> {
    let mut sum = vec![0f64; n];
    for (i, x) in v.iter().enumerate() { sum[(((i as f64 * hop / beat).fract() * n as f64) as usize).min(n - 1)] += *x as f64; }
    sum
}
fn stacked(v: &[f32], hop: f64, bpm: f64) -> f64 {
    let f = fold(v, hop, 60.0 / bpm, 40);
    f.iter().fold(0.0, |m: f64, x| m.max(*x)) / v.iter().map(|x| x.abs() as f64).sum::<f64>().max(1e-9)
}

/// How strongly the whole track pulses at this tempo.
fn pulse(v: &[f32], hop: f64, bpm: f64) -> f64 {
    [1.0, 2.0, 4.0].iter().map(|h| {
        let (s, c) = (std::f64::consts::TAU * h * bpm / 60.0 * hop).sin_cos();
        let (mut x, mut y, mut re, mut im) = (1f64, 0f64, 0f64, 0f64);
        for a in v {
            re += *a as f64 * x; im += *a as f64 * y;
            (x, y) = (x * c - y * s, x * s + y * c);
        }
        (re * re + im * im).sqrt()
    }).sum()
}

/// The exact tempo near a rough one, at most this share off. Most music is made at a whole number, so
/// that is taken where the track fits it about as well.
fn exact(v: &[f32], hop: f64, rough: f64, by: f64) -> f64 {
    let turn = 60.0 / (v.len() as f64 * hop) * 0.12;
    let (mut best, mut top) = (rough, 0.0);
    let n = (rough * by / turn).ceil() as i32;
    for i in -n..=n { let b = rough + i as f64 * turn; let p = pulse(v, hop, b); if p > top { (best, top) = (b, p); } }
    let mut d = turn / 2.0;
    while d > 0.0005 { for b in [best - d, best + d] { let p = pulse(v, hop, b); if p > top { (best, top) = (b, p); } } d /= 2.0; }
    for (whole, need) in [(best.round(), 0.90), ((best * 2.0).round() / 2.0, 0.95), ((best * 100.0).round() / 100.0, 0.98)] {
        if (whole - best).abs() < 0.12 && pulse(v, hop, whole) > top * need { return whole; }
    }
    best
}

/// Where in the first beat the beats fall: the whole track laid over itself beat
/// by beat, and the kick drum looked for in it.
fn phase(e: &Envelope, beat: f64) -> f64 {
    let n = (beat / e.hop).round() as usize;
    let f = [0, 1, 2].map(|b| fold(&e.bands[b], e.hop, beat, n));
    let sum: Vec<f64> = (0..n).map(|i| f[0][i] * 2.0 + f[1][i] + f[2][i] * 0.6).collect();
    let at = |k: isize| sum[k.rem_euclid(n as isize) as usize];
    let s = |k: isize| at(k - 2) * 0.3 + at(k - 1) * 0.7 + at(k) + at(k + 1) * 0.7 + at(k + 2) * 0.3;
    let k = (0..n as isize).max_by(|a, b| s(*a).total_cmp(&s(*b))).unwrap_or(0);
    let (a, b, c) = (s(k - 1), s(k), s(k + 1));
    let f = if a + c < 2.0 * b { 0.5 * (a - c) / (a - 2.0 * b + c) } else { 0.0 };
    ((k as f64 + 0.5 + f) / n as f64 * beat - LATE).rem_euclid(beat)
}
/// An attack is noticed this much after it begins.
const LATE: f64 = 0.003;

/// Which beat of the bar the first one is. Three things speak for a one: new
/// parts of a track begin there, the track itself does, and the kick is strongest.
fn bar(e: &Envelope, g: &Grid) -> u8 {
    let n = g.beats.len() - 1;
    let end = e.bands[0].len();
    let step = |t: f64| ((t / e.hop) as usize).min(end - 1);
    let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len().max(1) as f32;
    // How loud each beat is, against the loud beats of the same track.
    let loud: Vec<[f32; 3]> = (0..n).map(|i| std::array::from_fn(|k| mean(&e.bands[3 + k][step(g.beats[i])..step(g.beats[i + 1])]))).collect();
    let top: [f32; 3] = std::array::from_fn(|k| { let mut s: Vec<f32> = loud.iter().map(|x| x[k]).collect(); s.sort_by(f32::total_cmp); s[n * 9 / 10].max(1e-6) });
    let loud: Vec<[f32; 3]> = loud.iter().map(|x| std::array::from_fn(|k| (0.05 + x[k] / top[k]).ln())).collect();
    let start = loud.iter().position(|x| x.iter().any(|y| *y > -2.0)).unwrap_or(0);
    // How different the four beats from here on are from the four before, once
    // there is music.
    let part = |a: usize, k: usize| loud[a..a + 4].iter().map(|x| x[k]).sum::<f32>() / 4.0;
    let new: Vec<f32> = (0..n).map(|i| if i < start + 4 || i + 4 > n { 0.0 } else { (0..3).map(|k| (part(i, k) - part(i - 4, k)).abs()).sum() }).collect();
    let (mut change, mut kick) = ([0f32; 4], [0f32; 4]);
    for i in 1..n - 1 { change[i % 4] += (new[i] - 0.5 * new[i - 1].max(new[i + 1])).max(0.0).powi(2); }
    for i in 0..n { let a = step(g.beats[i]); kick[i % 4] += e.bands[0][a.saturating_sub(4)..(a + 24).min(end)].iter().sum::<f32>(); }
    let (all, kicks) = (change.iter().sum::<f32>().max(1e-6), kick.iter().sum::<f32>().max(1e-6));
    let sure = |k: usize| change[k] / all + kick[k] / kicks + if k == start % 4 { 0.1 } else { 0.0 };
    let one = (0..4).max_by(|a, b| sure(*a).total_cmp(&sure(*b))).unwrap_or(0);
    ((4 - one) % 4 + 1) as u8
}

#[cfg(test)]
pub mod tests {
    use super::*;
    /// A plain house loop: kick on every beat, hats in between, and a bass line
    /// that comes and goes every eight bars. The first beat, a one, is at `start`.
    pub fn loop_at(bpm: f64, start: f64, seconds: f64) -> Vec<f32> {
        let (rate, beat) = (44100.0, 60.0 / bpm);
        let mut seed = 1u32;
        (0..(seconds * rate) as usize).flat_map(|i| {
            seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5;
            let noise = seed as f64 / u32::MAX as f64 * 2.0 - 1.0;
            let t = i as f64 / rate - start;
            if t < 0.0 { return [0.0; 2]; }
            let (p, h) = (t % beat, (t + beat / 2.0) % beat);
            let bass = if (t / beat / 32.0) as i64 % 2 == 1 { (t * 350.0).sin() * 0.2 } else { 0.0 };
            let x = ((-p * 12.0).exp() * (p * 330.0).sin() * 0.7 + noise * 0.15 * (-h * 40.0).exp() + bass) as f32;
            [x, x]
        }).collect()
    }
    #[test]
    fn tempo_beat_and_bar_are_found() {
        for (bpm, start) in [(100.0, 0.4), (124.0, 0.013), (128.0, 1.3), (133.7, 0.25), (150.0, 0.1), (174.0, 0.05)] {
            let g = find(&Envelope::of(&loop_at(bpm, start, 120.0), 44100.0)).unwrap();
            assert!((g.bpm_at(60.0) - bpm).abs() < 0.02, "{bpm}: {}", g.bpm_at(60.0));
            let b = g.beat_at(start);
            assert!((b - b.round()).abs() * 60.0 / bpm < 0.008, "{bpm}: {} ms off", (b - b.round()) * 60e3 / bpm);
            assert!(g.is_downbeat(b.round() as i64), "{bpm}: wrong bar");
        }
    }
    #[test]
    fn a_known_tempo_is_kept() {
        let g = at(&Envelope::of(&loop_at(126.0, 0.3, 60.0), 44100.0), 126.0).unwrap();
        let b = g.beat_at(0.3);
        assert!((g.bpm_at(30.0) - 126.0).abs() < 1e-6 && (b - b.round()).abs() < 0.02);
    }
    #[test]
    fn no_beat_no_grid_no_crash() {
        assert!(find(&Envelope::of(&[], 44100.0)).is_none());
        assert!(find(&Envelope::of(&vec![0.0; 44100 * 6], 44100.0)).is_none());
        assert!(find(&Envelope::of(&vec![0.0; 44100 * 120], 44100.0)).is_none());
        assert!(at(&Envelope::of(&vec![0.0; 44100 * 120], 44100.0), 0.0).is_none());
        // Just long enough, and at rates nobody uses.
        for n in [8, 9, 12, 25, 27, 30] { let a = loop_at(128.0, 0.0, n as f64); let _ = find(&Envelope::of(&a, 44100.0)); let _ = find(&Envelope::of(&a, 8000.0)); let _ = at(&Envelope::of(&a, 192_000.0), 20.0); }
    }
    #[test]
    fn tapping_leads_to_the_exact_tempo() {
        let e = Envelope::of(&loop_at(90.0, 0.4, 120.0), 44100.0);
        // On its own it takes this one for 180. A few uneven taps settle that.
        for tapped in [88.0, 90.4, 92.0] { let g = near(&e, tapped).unwrap(); assert!((g.bpm_at(9.0) - 90.0).abs() < 0.02, "{tapped}"); let b = g.beat_at(0.4); assert!((b - b.round()).abs() < 0.02); }
    }
}
