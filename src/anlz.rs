//! rekordbox analysis files. Ported from RekordBoss (AnlzBeatgridReader.cs,
//! AnlzWaveformReader.cs): big-endian tagged sections after a "PMAI" header.
use crate::model::Grid;

fn u32be(b: &[u8], o: usize) -> Option<usize> { Some(u32::from_be_bytes(b.get(o..o + 4)?.try_into().ok()?) as usize) }

fn section<'a>(b: &'a [u8], tag: &[u8; 4]) -> Option<(&'a [u8], usize)> {
    if b.get(..4)? != b"PMAI" { return None; }
    let mut o = u32be(b, 4)?;
    while o + 12 <= b.len() {
        let (h, len) = (u32be(b, o + 4)?, u32be(b, o + 8)?);
        if len < 12 { return None; }
        if &b[o..o + 4] == tag { return Some((&b[o..(o + len).min(b.len())], h)); }
        o = o.checked_add(len)?;
    }
    None
}

/// Beat grid ("PQTZ") from the .DAT file.
pub fn beat_grid(dat: &[u8]) -> Option<Grid> {
    let (s, h) = section(dat, b"PQTZ")?;
    let e = s.get(h..)?;
    let first = u16::from_be_bytes(e.get(..2)?.try_into().ok()?).clamp(1, 4) as u8;
    let mut beats: Vec<f64> = e.chunks_exact(8).map(|c| u32::from_be_bytes([c[4], c[5], c[6], c[7]]) as f64 / 1000.0).collect();
    let mut last = f64::NEG_INFINITY;
    beats.retain(|b| { let ok = *b > last; if ok { last = *b; } ok });
    (beats.len() >= 2).then(|| Grid::new(beats, first))
}

/// The colour waveform ("PWV5") from the .EXT file, 150 columns per second.
pub fn wave_columns(ext: &[u8]) -> Option<Vec<u16>> {
    let (s, h) = section(ext, b"PWV5")?;
    if u32be(s, 12)? != 2 { return None; }
    let n = u32be(s, 16)?;
    Some(s.get(h..)?.chunks_exact(2).take(n).map(|c| u16::from_be_bytes([c[0], c[1]])).collect())
}
pub fn height(c: u16) -> u8 { ((c >> 2) & 0x1f) as u8 }
/// Colour and height as drawn in RekordBoss (WaveformWithCuesControl.cs).
pub fn column(c: u16) -> [u8; 4] {
    const RAMP: [u8; 8] = [0, 42, 80, 120, 160, 200, 230, 255];
    let k = |s: u16| RAMP[((c >> s) & 7) as usize];
    [k(13), k(10), k(7), (height(c) as f32 / 31.0 * 255.0) as u8]
}

/// How many seconds later a moment sits in our decoded audio than in
/// rekordbox's timeline. Decoders disagree about the padding at the start of
/// MP3 and AAC files, which would put every beat and cue off by up to 50 ms.
pub fn measure_offset(heights: &[u8], audio: &[f32], rate: f64) -> Option<f64> {
    const MS: usize = 80;
    let frames = audio.len() / 2;
    let per_ms = rate / 1000.0;
    // Peak of every millisecond, for up to three minutes.
    let n_ms = ((frames as f64 / per_ms) as usize).min(180_000);
    if n_ms < 5_000 { return None; }
    let peaks: Vec<f32> = (0..n_ms).map(|i| {
        let (a, b) = ((i as f64 * per_ms) as usize, ((i + 1) as f64 * per_ms) as usize);
        audio[a * 2..(b * 2).min(audio.len())].iter().fold(0f32, |m, x| m.max(x.abs()))
    }).collect();
    if heights.is_empty() { return None; }
    let cols = heights.len().min(((n_ms - 2 * MS) as f64 * 0.15) as usize);
    let score = |shift: i32| -> f64 {
        let (mut sx, mut sy, mut sxx, mut syy, mut sxy, mut n) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
        for c in 0..cols {
            let a = (c as f64 / 0.15) as i32 + shift;
            let b = ((c + 1) as f64 / 0.15) as i32 + shift;
            if a < 0 || b as usize > n_ms { continue; }
            let y = peaks[a as usize..b as usize].iter().fold(0f32, |m, x| m.max(*x)) as f64;
            let x = heights[c] as f64;
            sx += x; sy += y; sxx += x * x; syy += y * y; sxy += x * y; n += 1.0;
        }
        let v = (sxx - sx * sx / n) * (syy - sy * sy / n);
        if v <= 0.0 { 0.0 } else { (sxy - sx * sy / n) / v.sqrt() }
    };
    let (best, s) = (-(MS as i32)..=MS as i32).map(|k| (k, score(k))).max_by(|a, b| a.1.total_cmp(&b.1))?;
    (s > 0.6 && best.unsigned_abs() < MS as u32).then_some(best as f64 / 1000.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sec(tag: &[u8; 4], head: &[u8], body: &[u8]) -> Vec<u8> {
        let mut v = tag.to_vec();
        v.extend(((12 + head.len()) as u32).to_be_bytes());
        v.extend(((12 + head.len() + body.len()) as u32).to_be_bytes());
        v.extend(head); v.extend(body); v
    }
    fn file(s: Vec<Vec<u8>>) -> Vec<u8> {
        let mut v = b"PMAI".to_vec();
        v.extend(28u32.to_be_bytes()); v.extend([0; 20]);
        for x in s { v.extend(x); } v
    }
    #[test]
    fn grid_is_parsed_and_rounding_removed() {
        let k = 60.0 / 127.0;
        let body: Vec<u8> = (0..400).flat_map(|i| {
            let mut v = ((i % 4 + 1) as u16).to_be_bytes().to_vec();
            v.extend(12700u16.to_be_bytes());
            v.extend((((0.321 + k * i as f64) * 1000.0).round() as u32).to_be_bytes()); v
        }).collect();
        let g = beat_grid(&file(vec![sec(b"PPTH", &[0; 4], b"x"), sec(b"PQTZ", &[0; 12], &body)])).unwrap();
        assert!((g.bpm_at(60.0) - 127.0).abs() < 0.001);
        assert!((g.time_of(200.0) - (0.321 + k * 200.0)).abs() < 0.0002);
        assert!(beat_grid(b"garbage").is_none() && beat_grid(&[0x50, 0x4d, 0x41, 0x49, 255, 255, 255, 255]).is_none());
    }
    #[test]
    fn offset_is_measured() {
        let sr = 44100.0;
        let hit = |t: f64| if t < 0.0 { 0.0 } else { let p = t % 0.47; (-p * 18.0).exp() * (0.6 + 0.4 * (t * 0.9).sin()) };
        for off in [0.0, 0.026, -0.012, 0.049] {
            let audio: Vec<f32> = (0..(sr as usize) * 60).flat_map(|i| { let t = i as f64 / sr; let s = (hit(t - off) * (t * 700.0).sin()) as f32; [s, s] }).collect();
            let h: Vec<u8> = (0..150 * 60).map(|c| { let t = c as f64 / 150.0; let m = (0..20).map(|k| { let u = t + k as f64 / 3000.0; hit(u) }).fold(0.0, f64::max); (m * 31.0) as u8 }).collect();
            let m = measure_offset(&h, &audio, sr).unwrap();
            assert!((m - off).abs() < 0.003, "{off} -> {m}");
        }
    }
    /// Loud club music, limited until its waveform is almost a solid block.
    #[test]
    fn offset_of_very_loud_tracks() {
        let sr = 44100.0;
        let mut seed = 1u32;
        let mut noise = move || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed as f32 / u32::MAX as f32 * 2.0 - 1.0 };
        for drive in [1.0f32, 3.0, 8.0, 20.0] { for off in [0.0, 0.026, -0.025, 0.049] {
            let n = sr as usize * 90;
            // The track in rekordbox's time, then ours, later by `off`.
            let x: Vec<f32> = (0..n).map(|i| {
                let t = i as f64 / sr; let p = t % 0.46875; let h = (t + 0.234) % 0.46875;
                let kick = ((-p * 9.0).exp() * (300.0 * p + 25.0 * (1.0 - (-p * 40.0).exp())).sin()) as f32;
                let bass = ((t * 345.0).sin() * 0.3 * (1.0 - (-p * 14.0).exp())) as f32;
                ((kick + bass + noise() * 0.25 * (-h * 25.0).exp() as f32) * drive).clamp(-0.98, 0.98)
            }).collect();
            let h: Vec<u8> = (0..150 * 89).map(|c| { let (a, b) = (c * 294, (c + 1) * 294); (x[a..b].iter().fold(0f32, |m, v| m.max(v.abs())) * 31.0) as u8 }).collect();
            let s = (off * sr).round() as i64;
            let audio: Vec<f32> = (0..n as i64).flat_map(|i| { let v = x.get((i - s).max(0) as usize).copied().unwrap_or(0.0); [v, v] }).collect();
            let m = measure_offset(&h, &audio, sr);
            println!("drive {drive}: {off} -> {m:?}");
            if let Some(m) = m { assert!((m - off).abs() < 0.0025, "drive {drive}: {off} -> {m}"); }
        } }
    }
}
