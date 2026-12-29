//! Hot cues placed by themselves, from the parts of a track (`phrases`).
use crate::{library::Job, model::{Grid, HotCue, Spot, HOTS}, phrases::{Kind, Phrase}};
use serde::{Deserialize, Serialize};

/// Which places get a hot cue. A setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Places { pub drop: bool, pub lead64: bool, pub lead32: bool, pub breaks: bool, pub first: bool }
impl Default for Places { fn default() -> Self { Self { drop: true, lead64: true, lead32: false, breaks: true, first: false } } }

/// As many as one page of pads holds.
const MOST: usize = 8;

/// The cues for a track, in order of time. If there are more places than pads, the
/// drops after the longest breaks come first, each with what belongs to it.
pub fn choose(parts: &[Phrase], g: &Grid, want: &Places) -> Vec<HotCue> {
    let at = |beat: i64, spot: Spot| (g.time_of(beat as f64) >= 0.0).then(|| HotCue { start: g.time_of(beat as f64), end: None, rgb: spot.rgb(), spot: Some(spot) });
    let mut drops: Vec<(i64, Vec<HotCue>)> = vec![];
    for (i, p) in parts.iter().enumerate().filter(|(_, p)| p.kind == Kind::Drop) {
        // The quiet part before it, with its build-up.
        let quiet = parts[..i].iter().rev().take_while(|q| matches!(q.kind, Kind::Break | Kind::Build | Kind::Intro)).last().map_or(p.beat, |q| q.beat);
        let mut l = vec![];
        if want.drop { l.extend(at(p.beat, Spot::Drop)); }
        for (on, n) in [(want.lead64, 64), (want.lead32, 32)] { if on { l.extend(at(p.beat - n as i64, Spot::Lead(n))); } }
        if let Some(b) = parts[i + 1..].iter().find(|q| q.kind != Kind::Drop).filter(|q| want.breaks && matches!(q.kind, Kind::Break | Kind::Build)) { l.extend(at(b.beat, Spot::Break)); }
        drops.push((p.beat - quiet, l));
    }
    drops.sort_by_key(|d| -d.0);
    let mut out: Vec<HotCue> = vec![];
    // Two cues on one beat help nobody.
    let near = |l: &[HotCue], t: f64| l.iter().any(|c| (c.start - t).abs() < 30.0 / g.bpm_at(t).max(20.0));
    let first = parts.iter().find(|p| p.kind == Kind::Main).filter(|_| want.breaks).and_then(|_| parts.get(1)).filter(|p| matches!(p.kind, Kind::Break | Kind::Build)).and_then(|p| at(p.beat, Spot::Break));
    let start = parts.first().filter(|_| want.first).and_then(|p| at(p.beat, Spot::First));
    for c in start.into_iter().chain(drops.into_iter().flat_map(|d| d.1)).chain(first) { if out.len() < MOST && !near(&out, c.start) { out.push(c); } }
    out.sort_by(|a, b| a.start.total_cmp(&b.start));
    out
}

/// New cues beside the ones that are there, on the pads that are free, or in place of them.
pub fn merge(new: &[HotCue], old: &[Option<HotCue>; HOTS], replace: bool) -> [Option<HotCue>; HOTS] {
    if replace { return std::array::from_fn(|i| new.get(i).copied()); }
    let mut all = *old;
    let mut new = new.iter().filter(|c| !old.iter().flatten().any(|o| (o.start - c.start).abs() < 0.15));
    for h in all.iter_mut().take(MOST).filter(|h| h.is_none()) { *h = new.next().copied(); }
    all
}

/// The same for a track in the list, without loading it on a deck. Returns what
/// was kept before, or `None` if there was nothing to change.
pub fn track(job: Job, want: &Places, replace: bool) -> anyhow::Result<Option<crate::cues::Before>> {
    let path = job.row.path.clone();
    let t = job.run()?;
    if t.meta.grid.is_empty() { anyhow::bail!("no beat grid"); }
    let new = choose(&crate::phrases::find(&t.audio, t.rate, &t.meta.grid), &t.meta.grid, want);
    if new.is_empty() { anyhow::bail!("no drops or breaks found"); }
    let hot = merge(&new, &t.meta.hot, replace);
    if hot == t.meta.hot { return Ok(None); }
    let before = crate::cues::before(&t, &path);
    crate::cues::keep(&t, &path, &hot, &t.meta.memory);
    Ok(Some(before))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn p(beat: i64, kind: Kind) -> Phrase { Phrase { beat, start: beat as f64 * 0.5, kind } }
    #[test]
    fn cues_sit_on_drops_and_before_them() {
        let g = Grid::constant(120.0, 0.0, 400.0);
        let parts = [p(0, Kind::Intro), p(128, Kind::Drop), p(256, Kind::Break), p(288, Kind::Build), p(320, Kind::Drop), p(448, Kind::Outro)];
        let l = choose(&parts, &g, &Places::default());
        let beats: Vec<(i64, Spot)> = l.iter().map(|c| ((c.start * 2.0).round() as i64, c.spot.unwrap())).collect();
        // The break and "64 before the drop" are one place here: the break stays out of it once.
        assert_eq!(beats.iter().map(|b| b.0).collect::<Vec<_>>(), [64, 128, 256, 320]);
        let all = Places { drop: true, lead64: true, lead32: true, breaks: true, first: true };
        assert!(choose(&parts, &g, &all).len() <= MOST);
        assert!(choose(&[], &g, &all).is_empty());
    }
    #[test]
    fn your_own_cues_stay_unless_you_replace_them() {
        let c = |t: f64| HotCue { start: t, end: None, rgb: [0; 3], spot: None };
        let mut old = [None; HOTS];
        (old[1], old[9]) = (Some(c(10.0)), Some(c(99.0)));
        let m = merge(&[c(5.0), c(10.01), c(20.0)], &old, false);
        assert_eq!([m[0], m[1], m[2], m[3], m[9]].map(|x| x.map(|x| x.start)), [Some(5.0), Some(10.0), Some(20.0), None, Some(99.0)]);
        let m = merge(&[c(5.0)], &old, true);
        assert_eq!(m.iter().flatten().count(), 1);
    }
}
