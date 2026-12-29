//! The parts of a track: intro, breaks, build-ups, drops, outro.
//!
//! A drop is where the bass comes back, a break where it leaves. So every bar is
//! told to be full or thin, by its bass above all, with as few changes as the music
//! allows and preferably every eight bars. Measured against the cues of a DJ on 81
//! tracks: 9 of 10 drops that have a cue nearby are on it to the beat.
use crate::{beats, model::Grid};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind { Intro, /** Loud from the very start: nothing drops here. */ Main, Break, Build, Drop, Outro }
impl Kind {
    pub fn name(self) -> &'static str { match self { Kind::Intro => "INTRO", Kind::Main => "MAIN", Kind::Break => "BREAK", Kind::Build => "BUILD", Kind::Drop => "DROP", Kind::Outro => "OUTRO" } }
}
/// Lasts until the next one begins. `beat` counts like the grid does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Phrase { pub beat: i64, pub start: f64, pub kind: Kind }

/// The parts of a track, in order. None where there is no grid to go by.
pub fn find(audio: &[f32], rate: f64, g: &Grid) -> Vec<Phrase> {
    if g.beats.len() < 64 || audio.is_empty() { return vec![]; }
    let len = audio.len() as f64 / 2.0 / rate;
    let (hop, loud) = beats::loudness(audio, rate);
    // Loudness of each beat in bass, mids and highs, against the loud beats of the track.
    let last = g.beat_at(len).floor().min(20_000.0) as i64;
    let first = (0..4).find(|i| g.is_downbeat(*i)).unwrap_or(0);
    let bars = ((last - first) / 4).max(0) as usize;
    if bars < 16 { return vec![]; }
    let at = |b: i64| ((g.time_of(b as f64).max(0.0) / hop) as usize).min(loud[0].len());
    let mut beat: Vec<[f32; 3]> = (0..bars as i64 * 4).map(|i| {
        let (a, b) = (at(first + i), at(first + i + 1));
        std::array::from_fn(|k| loud[k][a..b.max(a)].iter().sum::<f32>() / (b.max(a) - a).max(1) as f32)
    }).collect();
    for k in 0..3 {
        let mut s: Vec<f32> = beat.iter().map(|b| b[k]).collect();
        s.sort_by(f32::total_cmp);
        let top = s[s.len() * 92 / 100].max(1e-6);
        for b in &mut beat { b[k] = (b[k] / top).min(1.2); }
    }
    let bar: Vec<[f32; 3]> = beat.chunks_exact(4).map(|c| std::array::from_fn(|k| c.iter().map(|b| b[k]).sum::<f32>() / 4.0)).collect();
    let parts = even(split(&bar), bars);
    let mut out = vec![];
    for (i, &(from, full)) in parts.iter().enumerate() {
        let to = parts.get(i + 1).map(|p| p.0);
        let kind = match (i, full, to) { (0, true, _) => Kind::Main, (0, false, _) => Kind::Intro, (_, true, _) => Kind::Drop, (_, false, Some(_)) => Kind::Break, (_, false, None) => Kind::Outro };
        out.push((from, kind));
        if let (false, Some(to)) = (full, to) { if let Some(b) = build(&bar[from..to]) { if b == 0 { out.pop(); } out.push((from + b, Kind::Build)); } }
    }
    out.into_iter().map(|(b, kind)| { let beat = first + 4 * b as i64; Phrase { beat, start: g.time_of(beat as f64).max(0.0), kind } }).collect()
}

/// Bars where full and thin parts begin.
fn split(bar: &[[f32; 3]]) -> Vec<(usize, bool)> {
    let n = bar.len();
    let e: Vec<f32> = bar.iter().map(|b| 0.8 * b[0] + 0.1 * b[1] + 0.1 * b[2]).collect();
    // What is full and what is thin the track itself tells: two groups of bars.
    let mut s = e.clone();
    s.sort_by(f32::total_cmp);
    let (mut a, mut b) = (s[n / 10], s[n * 85 / 100]);
    let mut mid = 0.0;
    for _ in 0..12 {
        mid = (a + b) / 2.0;
        let mean = |f: &dyn Fn(f32) -> bool, or: f32| { let v: Vec<f32> = e.iter().copied().filter(|x| f(*x)).collect(); if v.is_empty() { or } else { v.iter().sum::<f32>() / v.len() as f32 } };
        (a, b) = (mean(&|x| x < mid, a), mean(&|x| x >= mid, b));
    }
    // One loudness all through: only what is clearly thinner counts.
    if b - a < 0.18 { mid = mid.min(b * 0.7); }
    let sure: Vec<f32> = e.iter().map(|x| ((x - mid) / 0.12).clamp(-2.5, 2.5)).collect();
    // On which of eight bars the changes fall.
    let mut change = [0f32; 8];
    for i in 2..n - 2 { change[i % 8] += (0..3).map(|k| (bar[i][k] + bar[i + 1][k] - bar[i - 1][k] - bar[i - 2][k]).abs()).sum::<f32>(); }
    let one = (0..8).fold(0, |m, i| if change[i] > change[m] { i } else { m });
    let cost = |i: usize| 8.4 * match (i + 8 - one) % 8 { 0 => 1.0, 4 => 1.35, 2 | 6 => 1.7, _ => 2.1 };
    // The most fitting way through, given that every change costs something.
    let mut v = [-sure[0], sure[0]];
    let mut from = vec![[0usize, 1]; n];
    for i in 1..n {
        let c = cost(i);
        let w = [if v[0] >= v[1] - c { (v[0], 0) } else { (v[1] - c, 1) }, if v[1] >= v[0] - c { (v[1], 1) } else { (v[0] - c, 0) }];
        from[i] = [w[0].1, w[1].1];
        v = [w[0].0 - sure[i], w[1].0 + sure[i]];
    }
    let mut now = (v[1] > v[0]) as usize;
    let mut out = vec![];
    for i in (0..n).rev() {
        let before = if i == 0 { 2 } else { from[i][now] };
        if before != now { out.push((i, now == 1)); }
        if i > 0 { now = before; }
    }
    out.reverse();
    out
}

/// Parts last eight bars or a multiple of that. One that misses by a bar or two,
/// often for a fill, moves if that suits its neighbours.
fn even(mut p: Vec<(usize, bool)>, bars: usize) -> Vec<(usize, bool)> {
    for _ in 0..2 {
        for i in 1..p.len() {
            let fit = |t: usize| p[i.saturating_sub(2)..i].iter().chain(p.iter().skip(i + 1).take(2)).filter(|q| q.0.abs_diff(t) % 8 == 0).count();
            let (lo, hi) = (p[i - 1].0 + 2, p.get(i + 1).map_or(bars, |q| q.0).saturating_sub(2));
            let to = [-1isize, 1, -2, 2].into_iter().filter_map(|k| p[i].0.checked_add_signed(k)).filter(|t| (lo..=hi).contains(t)).fold(None, |m: Option<usize>, t| if m.map_or(true, |m| fit(t) > fit(m)) { Some(t) } else { m });
            if let Some(t) = to.filter(|t| fit(*t) >= fit(p[i].0) + 2) { p[i].0 = t; }
        }
    }
    p
}

/// Where in the bars before a drop the tension begins to rise, if it does.
fn build(b: &[[f32; 3]]) -> Option<usize> {
    let n = b.len();
    if n < 4 { return None; }
    let up: Vec<f32> = b.iter().map(|x| 0.5 * x[1] + 0.5 * x[2]).collect();
    let mean = |a: usize, b: usize| up[a..b].iter().sum::<f32>() / (b - a).max(1) as f32;
    let mut best = None;
    let mut top = 0.10;
    for l in [4, 8, 16] {
        if l > n { break; }
        let a = n - l;
        // Louder than what came before it, or rising all the way.
        let step = if a >= 2 { mean(a, n) - mean(a.saturating_sub(l), a) } else { 0.0 };
        let rise = mean(n - l / 2, n) - mean(a, a + l / 2);
        let s = step.max(rise);
        if s > top { (top, best) = (s * 1.1, Some(a)); }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Kick and bass where the part is full, hats alone where it is thin.
    fn song(parts: &[(usize, bool)]) -> (Vec<f32>, Grid) {
        let (rate, beat) = (11025.0, 0.5);
        let mut a = vec![];
        let mut noise = 1u32;
        for &(beats, full) in parts {
            for i in 0..(beats as f64 * beat * rate) as usize {
                let t = (i as f64 / rate) % beat;
                noise ^= noise << 13; noise ^= noise >> 17; noise ^= noise << 5;
                let hat = (noise as f64 / u32::MAX as f64 - 0.5) * 0.1 * (-t * 30.0).exp();
                let low = if full { ((-t * 6.0).exp() * 0.6 + 0.2) * (t * 345.0).sin() } else { 0.0 };
                a.extend([(hat + low) as f32; 2]);
            }
        }
        let len = a.len() as f64 / 2.0 / rate;
        (a, Grid::constant(120.0, 0.0, len))
    }
    #[test]
    fn drops_and_breaks_are_found_to_the_beat() {
        // The bass also leaves for a bar, as a fill: that is no break.
        let (a, g) = song(&[(64, false), (60, true), (4, false), (64, true), (64, false), (128, true), (32, false)]);
        let p: Vec<(i64, Kind)> = find(&a, 11025.0, &g).iter().filter(|p| p.kind != Kind::Build).map(|p| (p.beat, p.kind)).collect();
        assert_eq!(p, [(0, Kind::Intro), (64, Kind::Drop), (192, Kind::Break), (256, Kind::Drop), (384, Kind::Outro)]);
    }
    #[test]
    fn odd_input_does_no_harm() {
        let (a, g) = song(&[(256, true)]);
        assert_eq!(find(&a, 11025.0, &g).iter().map(|p| p.kind).collect::<Vec<_>>(), [Kind::Main]);
        assert!(find(&[], 44100.0, &g).is_empty());
        assert!(find(&a, 11025.0, &Grid::default()).is_empty());
        find(&vec![0.0; 11025 * 200], 11025.0, &g);
        // A grid that begins before the sound does or runs on after it.
        for (bpm, at) in [(120.0, -3.0), (200.0, 50.0), (31.0, 0.2), (400.0, 0.0)] { find(&a, 11025.0, &Grid::constant(bpm, at, 5000.0)); }
    }
}
