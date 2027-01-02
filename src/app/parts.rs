//! The parts of a track in its waveforms, and hot cues set from them.
use super::*;
use crate::{autocue::{self, Places}, cues, own, phrases::{self, Kind, Phrase}};

/// The parts of the track on a deck. They are looked for beside the window, and again when the beat grid changes.
#[derive(Default)]
pub(super) struct Parts { of: Option<TrackRef>, pub list: Vec<Phrase>, rx: Option<crossbeam_channel::Receiver<Vec<Phrase>>> }

/// Hot cues being set for tracks of the list.
pub(super) struct AutoRun { rx: crossbeam_channel::Receiver<Result<Option<cues::Before>, String>>, of: usize, done: usize, failed: Vec<String>, before: CueUndo }
/// The hot cues as they were: of tracks on decks, and of others.
#[derive(Default)]
pub(super) struct CueUndo { decks: Vec<(usize, u64, [Option<HotCue>; HOTS])>, list: Vec<cues::Before>, grids: Vec<crate::analysis::Before>, /** Loaded ones, which have to be told. */ loaded: Vec<Row> }

/// What you changed about a track of another library, in words.
pub(super) fn edited(path: &str) -> Option<&'static str> {
    match (cues::ours(path), crate::analysis::fixed_bpm(path).is_some()) { (false, false) => None, (true, false) => Some("cues"), (false, true) => Some("beat grid"), _ => Some("cues and beat grid") }
}
const EDITED: Color32 = Color32::from_rgb(0xD8, 0xB2, 0x5A);
/// A small sign for that. Returns its left edge.
pub(super) fn edited_sign(ui: &Ui, right: Pos2, what: &str, library: &str) -> f32 {
    let g = ui.painter().layout_no_wrap("EDITED".into(), bold(10.5), EDITED);
    let r = Rect::from_min_max(right - vec2(g.size().x + 8.0, 7.5), right + vec2(0.0, 7.5));
    ui.painter().rect_stroke(r, 2.0, stroke(1.0, EDITED.gamma_multiply(0.6)), StrokeKind::Inside);
    ui.painter().galley(pos2(r.left() + 4.0, r.center().y - g.size().y / 2.0), g, EDITED);
    if ui.rect_contains_pointer(r) { tip_at(ui, r, format!("You changed the {what} of this track in SpectreDeck. {library} still has its own.\nRight-click the track in the list to go back to them.")); }
    r.left()
}
fn tip_at(ui: &Ui, r: Rect, s: String) { ui.interact(r, ui.id().with(("edited", r.min.x as i32, r.min.y as i32)), Sense::hover()).on_hover_text(s); }

pub(super) fn color(k: Kind) -> Color32 {
    match k { Kind::Intro | Kind::Outro => Color32::from_gray(0x78), Kind::Main => Color32::from_rgb(0x9A, 0x4A, 0x46), Kind::Break => Color32::from_rgb(0x30, 0x7A, 0xFF), Kind::Build => Color32::from_rgb(0xFF, 0xB0, 0x20), Kind::Drop => Color32::from_rgb(0xF0, 0x34, 0x2E) }
}

/// A line of colours along the bottom of the small waveform.
pub(super) fn strip(p: &Painter, r: Rect, l: &[Phrase], len: f64) {
    for (i, x) in l.iter().enumerate() {
        let at = |t: f64| r.left() + (t / len).clamp(0.0, 1.0) as f32 * r.width();
        let (a, b) = (at(if i == 0 { 0.0 } else { x.start }), at(l.get(i + 1).map_or(len, |n| n.start)));
        p.rect_filled(Rect::from_min_max(pos2(a, r.top()), pos2((b - 1.0).max(a), r.bottom())), 0.0, color(x.kind));
    }
}
/// The same in the large one, with names and how many beats are left.
pub(super) fn banner(p: &Painter, r: Rect, l: &[Phrase], x_of: &dyn Fn(f64) -> f32, beat: f64) {
    for (i, x) in l.iter().enumerate() {
        let (a, b) = (if i == 0 { r.left() } else { x_of(x.start).max(r.left()) }, l.get(i + 1).map_or(r.right(), |n| x_of(n.start)).min(r.right()));
        if b <= a { continue; }
        p.rect_filled(Rect::from_min_max(pos2(a, r.bottom() - 4.0), pos2(b - 1.0, r.bottom())), 0.0, color(x.kind));
        if r.height() < 44.0 { continue; }
        // The name stays in sight as long as the part does.
        let g = p.layout_no_wrap(x.kind.name().into(), bold(11.5), color(x.kind));
        if b - a > g.size().x + 10.0 {
            let q = Rect::from_min_size(pos2(a, r.bottom() - 4.0 - 14.0), vec2(g.size().x + 8.0, 14.0));
            p.rect_filled(q, 0.0, Color32::from_black_alpha(190));
            p.galley(pos2(q.left() + 4.0, q.center().y - g.size().y / 2.0), g, INK);
        }
    }
    if r.height() < 44.0 { return; }
    if let Some(n) = l.iter().skip(1).find(|x| x.beat as f64 > beat + 0.02) {
        let g = p.layout_no_wrap(format!("{} in {:.0}", n.kind.name(), (n.beat as f64 - beat).ceil()), bold(13.0), color(n.kind));
        let q = Rect::from_min_size(pos2(r.right() - g.size().x - 14.0, r.bottom() - 24.0), vec2(g.size().x + 10.0, 18.0));
        p.rect_filled(q, 2.0, Color32::from_black_alpha(215));
        p.galley(pos2(q.left() + 5.0, q.center().y - g.size().y / 2.0), g, INK);
    }
}

impl App {
    pub(super) fn find_parts(&mut self, v: &View) {
        for d in 0..DECKS {
            let p = &mut self.parts[d];
            if let Some(l) = p.rx.as_ref().and_then(|r| r.try_recv().ok()) { p.rx = None; p.list = l; }
            let now = &v.tracks[d];
            if match (now, &p.of) { (Some(a), Some(b)) => std::sync::Arc::ptr_eq(a, b), (None, None) => true, _ => false } { continue; }
            // Another track: what was there is wrong at once. A grid that moves a little is not.
            if now.as_ref().map(|t| t.id) != p.of.as_ref().map(|t| t.id) { p.list.clear(); p.rx = None; }
            // One search at a time, while somebody holds a button of the grid.
            if p.rx.is_some() { continue; }
            p.of = now.clone();
            let Some(t) = now.clone().filter(|t| !t.meta.grid.is_empty()) else { p.list.clear(); continue };
            let (tx, rx) = crossbeam_channel::bounded(1);
            p.rx = Some(rx);
            std::thread::spawn(move || { let _ = tx.send(phrases::find(&t.audio, t.rate, &t.meta.grid)); });
        }
    }

    /// What the menu of AUTO CUE and the one of the track list have in common. True: replace all.
    pub(super) fn auto_choices(&mut self, ui: &mut Ui) -> Option<bool> {
        let mut go = None;
        if ui.button("Fill free pads").on_hover_text("Your hot cues stay as they are").clicked() { go = Some(false); }
        if ui.button("Replace all hot cues").on_hover_text("Can be undone").clicked() { go = Some(true); }
        ui.separator();
        let p = &mut self.set.auto;
        let mut new = false;
        for (on, name) in [(&mut p.drop, "On the drop"), (&mut p.lead64, "64 beats before a drop"), (&mut p.lead32, "32 beats before a drop"), (&mut p.breaks, "Where a break begins"), (&mut p.first, "On the first beat")] { new |= ui.checkbox(on, name).changed(); }
        if new { self.set.save(); }
        if go.is_some() { ui.close(); }
        if go.is_some() && self.set.auto == (Places { drop: false, lead64: false, lead32: false, breaks: false, first: false }) { self.say("Choose at least one place for the hot cues.".into()); return None; }
        go
    }
    pub(super) fn auto_deck(&mut self, v: &View, d: usize, replace: bool) {
        match self.set_on_deck(v, d, replace) {
            Err(e) => self.say(e.into()),
            Ok(None) => self.say("The hot cues are there already, or no pad is free.".into()),
            Ok(Some(was)) => { self.say(format!("Hot cues set on deck {}.", d + 1)); (self.cue_undo, self.undoable) = (Some(CueUndo { decks: vec![was], ..Default::default() }), true); }
        }
    }
    fn set_on_deck(&mut self, v: &View, d: usize, replace: bool) -> Result<Option<(usize, u64, [Option<HotCue>; HOTS])>, &'static str> {
        let Some(t) = v.tracks[d].clone() else { return Ok(None) };
        if t.meta.grid.is_empty() { return Err("Automatic hot cues need a beat grid. Give the track one under GRID."); }
        if self.parts[d].rx.is_some() { return Err("Still looking for the parts of this track. Try again in a second."); }
        let new = autocue::choose(&self.parts[d].list, &t.meta.grid, &self.set.auto);
        if new.is_empty() { return Err("No drops or breaks were found in this track."); }
        let hot = autocue::merge(&new, &v.hot[d], replace);
        if hot == v.hot[d] { return Ok(None); }
        let _ = self.node.input.send(Input::HotCues(d, t.id, hot));
        Ok(Some((d, t.id, v.hot[d])))
    }
    pub(super) fn auto_rows(&mut self, v: &View, rows: Vec<Row>, replace: bool) {
        if self.auto.is_some() { return self.say("Hot cues are being set already. Wait for that or stop it.".into()); }
        let (mut jobs, mut before, mut failed, of) = (vec![], CueUndo::default(), vec![], rows.len());
        for r in rows {
            // One that is on a deck gets them there.
            if let Some(d) = (0..DECKS).find(|d| v.tracks[*d].as_ref().and_then(|t| self.row_of.get(&t.id)).map_or(false, |id| *id == r.id)) { match self.set_on_deck(v, d, replace) { Ok(b) => before.decks.extend(b), Err(_) => failed.push(format!("{}: no drops or breaks found", r.title)) } continue; }
            jobs.push((r.title.clone(), if self.files.gone(&r.path).is_some() { Err(anyhow::anyhow!("no file")) } else { self.home.prepare(&r) }));
        }
        let (tx, rx) = crossbeam_channel::unbounded();
        self.auto = Some(AutoRun { rx, of, done: of - jobs.len(), failed, before });
        let want = self.set.auto;
        std::thread::spawn(move || for (title, j) in jobs {
            // A single strange file must not end it for the others.
            let r = j.and_then(|j| std::panic::catch_unwind(|| autocue::track(j, &want, replace)).unwrap_or_else(|_| Err(anyhow::anyhow!("not readable"))));
            if tx.send(r.map_err(|e| format!("{title}: {e}"))).is_err() { return; }
        });
        self.auto_notice();
    }
    fn auto_notice(&mut self) { if let Some(a) = &self.auto { let s = format!("Setting hot cues: {} of {}.", a.done, a.of); self.say(s); } }
    pub(super) fn take_auto(&mut self) {
        let Some(a) = &mut self.auto else { return };
        let had = a.done;
        while let Ok(r) = a.rx.try_recv() { a.done += 1; match r { Ok(b) => a.before.list.extend(b), Err(e) => a.failed.push(e) } }
        if a.done == a.of { self.end_auto(); } else if a.done != had { self.auto_notice(); }
    }
    pub(super) fn end_auto(&mut self) {
        let Some(a) = self.auto.take() else { return };
        let set = a.before.decks.len() + a.before.list.len();
        let mut s = format!("Hot cues set for {}.", own::tracks(set));
        let same = a.done - set - a.failed.len();
        if same > 0 { s += &format!(" Nothing to add for {same}."); }
        match &a.failed[..] { [] => {} [one] => s += &format!(" Not for {one}."), [one, rest @ ..] => s += &format!(" Not for {} others, e.g. {one}.", rest.len() + 1) }
        self.say(s);
        if set > 0 { (self.cue_undo, self.undoable) = (Some(a.before), true); }
    }
    /// Back to what the track's own library says.
    pub(super) fn revert(&mut self, v: &View, rows: Vec<Row>) {
        let mut u = CueUndo::default();
        let n = rows.len();
        for r in rows {
            u.list.extend(cues::drop_ours(&r.path));
            u.grids.extend(crate::analysis::unfix(&r.path));
            if (0..DECKS).any(|d| v.tracks[d].as_ref().and_then(|t| self.row_of.get(&t.id)) == Some(&r.id)) { u.loaded.push(r); }
        }
        self.freshen(u.loaded.clone());
        self.say(match self.home.src() { Some(s) => format!("{} back to the cues and beat grid of {}.", own::tracks(n), s.name()), None => format!("Forgot the cues and beat grid of {}.", own::tracks(n)) });
        (self.cue_undo, self.undoable) = (Some(u), true);
    }
    /// Reads loaded tracks again beside the window, for their cues and grid as saved now.
    fn freshen(&self, rows: Vec<Row>) {
        for j in rows.iter().filter_map(|r| self.home.prepare(r).ok()) {
            let to = self.node.input.clone();
            std::thread::spawn(move || if let Ok(t) = j.run() { let _ = to.send(Input::Fresh(t.into())); });
        }
    }
    pub(super) fn undo_cues(&mut self, v: CueUndo) {
        for (d, id, hot) in v.decks { let _ = self.node.input.send(Input::HotCues(d, id, hot)); }
        cues::put_back(v.list);
        crate::analysis::put_back(v.grids);
        self.freshen(v.loaded);
        self.say("The cues are as they were.".into());
    }
}
