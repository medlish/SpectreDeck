//! Turns a music file into samples and a waveform.
use crate::model::*;
use anyhow::{anyhow, bail, Context, Result};
use std::sync::Arc;
use symphonia::core::{audio::SampleBuffer, codecs::CODEC_TYPE_NULL, errors::Error, formats::FormatOptions, io::MediaSourceStream, probe::Hint};

/// The parts of a file that hold the sound, without title, artwork and other
/// tags: two DJs who bought the same track have the same sound but often
/// different tags. The whole file if its build is not known.
fn sound(b: &[u8]) -> Vec<&[u8]> {
    let be = |i: usize| b.get(i..i + 4).map_or(0, |x| u32::from_be_bytes(x.try_into().unwrap()) as usize);
    let le = |i: usize| b.get(i..i + 4).map_or(0, |x| u32::from_le_bytes(x.try_into().unwrap()) as usize);
    let cut = |a: usize, n: usize| &b[a.min(b.len())..a.saturating_add(n).min(b.len())];
    let mut out: Vec<&[u8]> = vec![];
    // ID3v2 in front (also before FLAC), its size in four 7-bit bytes.
    let mut at = 0;
    while b.get(at..at + 3) == Some(b"ID3") && b.len() > at + 10 {
        at += 10 + b[at + 6..at + 10].iter().fold(0usize, |n, x| n << 7 | (x & 0x7F) as usize) + if b[at + 5] & 0x10 != 0 { 10 } else { 0 };
    }
    let tag = |i: usize| b.get(i..i + 4).unwrap_or(&[]);
    if tag(at) == b"fLaC" {
        let mut i = at + 4;
        while let Some(h) = b.get(i) {
            let n = be(i) & 0xFF_FFFF;
            if h & 0x7F == 0 { out.push(cut(i + 4, n)); }
            i += 4 + n;
            if h & 0x80 != 0 { out.push(cut(i, b.len())); break; }
        }
    } else if tag(0) == b"RIFF" || tag(0) == b"FORM" {
        let little = tag(0) == b"RIFF";
        let mut i = 12;
        while i + 8 <= b.len() {
            let n = if little { le(i + 4) } else { be(i + 4) };
            if matches!(tag(i), b"fmt " | b"data" | b"COMM" | b"SSND") { out.push(cut(i + 8, n)); }
            i = i.saturating_add(8 + n + (n & 1));
        }
    } else if tag(4) == b"ftyp" {
        let mut i = 0;
        while i + 8 <= b.len() {
            let (n, h) = match be(i) { 0 => (b.len() - i, 8), 1 => (be(i + 8) << 32 | be(i + 12), 16), n => (n, 8) };
            if tag(i + 4) == b"mdat" { out.push(cut(i + h, n.saturating_sub(h))); }
            i = i.saturating_add(n.max(8));
        }
    } else if b.get(at) == Some(&0xFF) && b.get(at + 1).map_or(false, |x| x & 0xE0 == 0xE0) {
        // MP3: tags behind the sound are ID3v1 and APE.
        let mut end = b.len();
        if end >= at + 128 && &b[end - 128..end - 125] == b"TAG" { end -= 128; }
        if end >= at + 32 && &b[end - 32..end - 24] == b"APETAGEX" {
            let n = le(end - 20) + if b[end - 9] & 0x80 != 0 { 32 } else { 0 };
            end = end.saturating_sub(n).max(at);
        }
        out.push(&b[at..end]);
    }
    if out.iter().map(|x| x.len()).sum::<usize>() < 4096 { return vec![b]; }
    out
}
fn sound_hash(b: &[u8]) -> blake3::Hash {
    let mut h = blake3::Hasher::new();
    for p in sound(b) { h.update(&(p.len() as u64).to_le_bytes()); h.update(p); }
    h.finalize()
}

pub fn track_id(bytes: &[u8]) -> u64 {
    u64::from_le_bytes(sound_hash(bytes).as_bytes()[..8].try_into().unwrap()).max(1)
}

/// Longest track we accept, so a broken file cannot eat all memory.
const MAX_SECONDS: usize = 3 * 3600;

pub fn decode(bytes: Arc<[u8]>, ext: &str) -> Result<(Vec<f32>, f64)> {
    struct Src(Arc<[u8]>);
    impl AsRef<[u8]> for Src { fn as_ref(&self) -> &[u8] { &self.0 } }
    let mss = MediaSourceStream::new(Box::new(std::io::Cursor::new(Src(bytes))), Default::default());
    let mut hint = Hint::new();
    if !ext.is_empty() { hint.with_extension(ext); }
    let mut fmt = symphonia::default::get_probe()
        .format(&hint, mss, &FormatOptions { enable_gapless: true, ..Default::default() }, &Default::default())
        .context("This file type is not supported")?.format;
    let t = fmt.tracks().iter().find(|t| t.codec_params.codec != CODEC_TYPE_NULL && t.codec_params.sample_rate.is_some()).ok_or_else(|| anyhow!("No audio in this file"))?;
    let (id, rate) = (t.id, t.codec_params.sample_rate.unwrap());
    let mut dec = symphonia::default::get_codecs().make(&t.codec_params, &Default::default()).context("This audio format is not supported")?;
    let mut out = Vec::with_capacity(t.codec_params.n_frames.unwrap_or(0).min(rate as u64 * 1800) as usize * 2);
    let mut buf: Option<SampleBuffer<f32>> = None;
    loop {
        let p = match fmt.next_packet() { Ok(p) => p, Err(Error::ResetRequired) => bail!("This file changes format midway"), Err(_) => break };
        if p.track_id() != id { continue; }
        let a = match dec.decode(&p) { Ok(a) => a, Err(Error::DecodeError(_)) => continue, Err(_) => break };
        let ch = a.spec().channels.count();
        if a.frames() == 0 || ch == 0 { continue; }
        if buf.as_ref().map_or(true, |b| b.capacity() < a.capacity() * ch) { buf = Some(SampleBuffer::new(a.capacity() as u64, *a.spec())); }
        let b = buf.as_mut().unwrap();
        b.copy_interleaved_ref(a);
        for f in b.samples().chunks_exact(ch) { out.push(f[0]); out.push(f[if ch > 1 { 1 } else { 0 }]); }
        if out.len() > MAX_SECONDS * rate as usize * 2 { bail!("This track is longer than three hours"); }
    }
    if out.is_empty() { bail!("No audio could be read from this file"); }
    Ok((out, rate as f64))
}

/// A colour waveform for files rekordbox has not analysed: bass red, mids
/// green, highs blue, in the proportions rekordbox uses.
/// The downbeat phase, in seconds within `[0, period)`, that best lines a steady
/// grid of the given beat `period` up with these onset times. Used when a source
/// knows the tempo but not where the beats fall (VirtualDJ). It is the circular
/// mean of each onset's position within a beat, so a few off-beat hits don't sway it.
pub fn beat_phase(onsets: &[f64], period: f64) -> f64 {
    if period <= 0.0 || onsets.len() < 4 { return 0.0; }
    let (mut x, mut y) = (0.0f64, 0.0f64);
    for &t in onsets {
        let a = std::f64::consts::TAU * (t / period).rem_euclid(1.0);
        x += a.cos();
        y += a.sin();
    }
    (y.atan2(x) / std::f64::consts::TAU * period).rem_euclid(period)
}

pub fn waveform(audio: &[f32], rate: f64) -> Vec<[u8; 4]> {
    let step = rate / WAVE_HZ;
    let n = audio.len() / 2;
    let k = |f: f64| (1.0 - (-std::f64::consts::TAU * f / rate).exp()) as f32;
    let (kl, kh) = (k(180.0), k(2500.0));
    let (mut l1, mut l2, mut h1) = (0f32, 0f32, 0f32);
    let mut out = Vec::with_capacity((n as f64 / step) as usize + 1);
    let (mut m, mut peak, mut edge) = ([0f32; 3], 0f32, step);
    for i in 0..n {
        let x = (audio[2 * i] + audio[2 * i + 1]) * 0.5;
        l1 += (x - l1) * kl; l2 += (l1 - l2) * kl; h1 += (x - h1) * kh;
        m[0] = m[0].max(l2.abs() * 1.3); m[1] = m[1].max((h1 - l2).abs() * 0.8); m[2] = m[2].max((x - h1).abs() * 1.7);
        peak = peak.max(x.abs());
        if i as f64 >= edge {
            let top = m[0].max(m[1]).max(m[2]).max(1e-6);
            let c = m.map(|v| (v / top * 7.0).round() as u16);
            let h = (peak.min(1.0) * 31.0).round() as u16;
            out.push(crate::anlz::column(c[0] << 13 | c[1] << 10 | c[2] << 7 | h << 2));
            m = [0.0; 3]; peak = 0.0; edge += step;
        }
    }
    out
}

/// The big waveform from the sound itself: rekordbox's file has only 32 heights
/// and 150 columns a second, which looks coarse up close. Its colours are kept.
/// Zoomed-out levels are made once, so nothing flickers while it scrolls.
pub fn fine(audio: &[f32], rate: f64, wave: &[[u8; 4]], off: f64) -> Vec<Vec<[u8; 5]>> {
    let step = rate / FINE_HZ;
    let n = ((audio.len() / 2) as f64 / step) as usize;
    let mut a: Vec<([f32; 3], f32, f32)> = (0..n).map(|i| {
        let (from, to) = ((i as f64 * step) as usize, ((i + 1) as f64 * step) as usize);
        let (mut p, mut e) = (0f32, 0f32);
        for s in &audio[2 * from..2 * to] { p = p.max(s.abs()); e += s * s; }
        let x = ((i as f64 + 0.5) / FINE_HZ - off) * WAVE_HZ - 0.5;
        let (j, f) = (x.max(0.0) as usize, x.max(0.0).fract() as f32);
        let c = |j: usize| wave.get(j).copied().unwrap_or([0; 4]);
        let (c0, c1) = (c(j), c(j + 1));
        (std::array::from_fn(|k| c0[k] as f32 * (1.0 - f) + c1[k] as f32 * f), p, e / (2 * (to - from).max(1)) as f32)
    }).collect();
    // Every track fills the height, whatever its volume; single spikes do not count.
    let mut top: Vec<f32> = a.iter().map(|x| x.1).collect();
    top.sort_by(f32::total_cmp);
    let gain = 0.95 / top.get(n.saturating_sub(1 + n / 200)).copied().unwrap_or(1.0).clamp(0.05, 1.0);
    for x in &mut a { x.1 = (x.1 * gain).min(1.0); x.2 *= gain * gain; }
    let mut out = vec![];
    loop {
        out.push(a.iter().map(|(c, p, e)| [c[0] as u8, c[1] as u8, c[2] as u8, (p.min(1.0) * 255.0) as u8, ((e.sqrt() * 1.5).min(*p).min(1.0) * 255.0) as u8]).collect());
        if out.len() >= 7 || a.len() < 64 { return out; }
        a = a.chunks(2).map(|x| {
            let (l, r) = (x[0], x[x.len() - 1]);
            // The louder one gives the colour, more so the louder it is.
            let w = l.1 * l.1 / (l.1 * l.1 + r.1 * r.1 + 1e-9);
            (std::array::from_fn(|k| l.0[k] * w + r.0[k] * (1.0 - w)), l.1.max(r.1), (l.2 + r.2) * 0.5)
        }).collect();
    }
}

/// Finds the start of drums and other sharp sounds. Master Tempo puts these
/// exactly on time and makes its joins between them.
pub fn onsets(audio: &[f32], rate: f64) -> Vec<f64> {
    let hop = ((rate * 0.002) as usize).max(8);
    let n = audio.len() / 2 / hop;
    if n < 16 { return vec![]; }
    let mut last = 0f32;
    // Energy overall, and of the changes from sample to sample (clicks, hats).
    let e: Vec<[f32; 2]> = (0..n).map(|i| {
        let mut o = [0f32; 2];
        for k in i * hop..(i + 1) * hop {
            let x = audio[2 * k] + audio[2 * k + 1];
            o[0] += x * x; o[1] += (x - last) * (x - last); last = x;
        }
        o
    }).collect();
    let mut top = e.iter().map(|x| x[0]).collect::<Vec<_>>();
    top.sort_by(f32::total_cmp);
    let floor = top[(n as f64 * 0.95) as usize] * 0.02 + 1e-7;
    let mut out: Vec<(f64, f32)> = vec![];
    for i in 8..n - 2 {
        let mut s = 0f32;
        for (b, need) in [(0, 2.5), (1, 5.0)] {
            let before = e[i - 7..i].iter().map(|x| x[b]).sum::<f32>() / 7.0;
            let now = (e[i][b] + e[i + 1][b]) * 0.5;
            if e[i][0].max(e[i + 1][0]) > floor && now > before * need { s = s.max(now / (before + floor * 0.1) / need); }
        }
        if s <= 0.0 { continue; }
        let t = (i * hop) as f64 / rate;
        match out.last_mut() {
            // One start per 60 ms; the first of a rise counts unless a far stronger one follows.
            Some(l) if t - l.0 < 0.060 => if s > l.1 * 4.0 && t - l.0 > 0.012 { *l = (t, s); } else { l.1 = l.1.max(s); },
            _ => out.push((t, s)),
        }
    }
    out.into_iter().map(|x| x.0).collect()
}

/// Use rekordbox's own waveform if the track brings one.
pub fn use_rgb(t: &mut Track) {
    if t.meta.rgb.is_empty() { return; }
    t.wave = t.meta.rgb.iter().map(|c| crate::anlz::column(*c)).collect();
    t.wave_off = t.meta.rgb_off;
}

pub fn build(bytes: Arc<[u8]>, ext: &str, meta: TrackMeta) -> Result<Track> {
    let id = track_id(&bytes);
    let (audio, rate) = decode(bytes, ext)?;
    let first = audio.iter().position(|x| x.abs() > 0.002).unwrap_or(0) / 2;
    let mut t = Track { id, wave: waveform(&audio, rate), wave_off: 0.0, onsets: onsets(&audio, rate), rate, first_sound: first as f64 / rate, meta, audio, fine: vec![] };
    use_rgb(&mut t);
    t.fine = fine(&t.audio, t.rate, &t.wave, t.wave_off);
    Ok(t)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn beat_phase_finds_the_downbeat() {
        let p = 60.0 / 128.0;
        // Beats at 0.3 + k·period, with a couple of off-beat onsets that must not sway it.
        let mut on: Vec<f64> = (0..32).map(|k| 0.3 + k as f64 * p).collect();
        on.push(1.1); on.push(5.7);
        let phi = beat_phase(&on, p);
        assert!((phi - 0.3).abs() < 0.02 || (phi - 0.3 + p).abs() < 0.02, "{phi}");
        assert_eq!(beat_phase(&[], p), 0.0);
    }
    #[test]
    fn tags_do_not_change_a_track() {
        let noise: Vec<u8> = (0..20_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
        let cat = |p: &[&[u8]]| p.concat();
        let chunk = |t: &[u8], d: &[u8], le: bool| { let n = d.len() as u32; cat(&[t, &if le { n.to_le_bytes() } else { n.to_be_bytes() }, d]) };
        let id3 = |n: usize| cat(&[b"ID3\x04\0\0", &[0, 0, (n >> 7) as u8, (n & 127) as u8], &vec![7u8; n]]);
        // MP3
        let mp3 = cat(&[&[0xFF, 0xFB, 0x90, 0x00], &noise]);
        let v1 = cat(&[b"TAG", &[1u8; 125]]);
        let mut foot = b"APETAGEX".to_vec(); foot.extend(2000u32.to_le_bytes()); foot.extend(132u32.to_le_bytes()); foot.extend([0; 16]);
        for f in [cat(&[&id3(1000), &mp3]), cat(&[&id3(300), &mp3, &v1]), cat(&[&mp3, &[9u8; 100], &foot, &v1])] { assert_eq!(track_id(&f), track_id(&mp3)); }
        assert_ne!(track_id(&mp3), track_id(&mp3[..mp3.len() - 1]));
        // WAV and AIFF
        for (form, fmt, data, le) in [(b"RIFF", b"fmt ", b"data", true), (b"FORM", b"COMM", b"SSND", false)] {
            let a = cat(&[form, &[0; 4], b"WAVE", &chunk(fmt, &[1; 16], le), &chunk(data, &noise, le)]);
            let b = cat(&[form, &[9; 4], b"WAVE", &chunk(fmt, &[1; 16], le), &chunk(b"LIST", &[3; 50], le), &chunk(data, &noise, le), &chunk(b"id3 ", &[3; 70], le)]);
            assert_eq!(track_id(&a), track_id(&b));
            let c = cat(&[form, &[0; 4], b"WAVE", &chunk(fmt, &[2; 16], le), &chunk(data, &noise, le)]);
            assert_ne!(track_id(&a), track_id(&c), "another sample format is another sound");
        }
        // FLAC and M4A
        let flac = |tags: usize| cat(&[b"fLaC", &[0, 0, 0, 34], &[5; 34], &[0x84, 0, (tags >> 8) as u8, tags as u8], &vec![4; tags], &noise]);
        assert_eq!(track_id(&flac(10)), track_id(&flac(900)));
        let m4a = |tags: usize| cat(&[&[0, 0, 0, 16], b"ftypM4A \0\0\0\0", &((tags + 8) as u32).to_be_bytes(), b"moov", &vec![4; tags], &((noise.len() + 8) as u32).to_be_bytes(), b"mdat", &noise]);
        assert_eq!(track_id(&m4a(10)), track_id(&m4a(900)));
        // Cut-off and odd files must not trip it up.
        for f in [&mp3, &flac(9), &m4a(9)] { for n in [0, 3, 7, 11, 40, 5000] { track_id(&f[..n]); } }
    }
}
