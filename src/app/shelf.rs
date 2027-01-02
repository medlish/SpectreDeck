//! Changing your own library with the mouse: selecting, menus, dragging, renaming,
//! the rules of smart lists, and music files from outside.
use super::*;
use crate::own::{self, Bring, Node, Number, Place, Rule, Smart, What, Word};

/// A line of the tree.
#[derive(Clone, Debug, Default)]
pub struct Branch {
    pub depth: usize, pub id: Option<String>, pub name: String, pub kind: Kind, pub open: bool,
    /// Part of your own library.
    pub own: bool, pub parent: Option<String>,
    /// What comes after it in the same folder.
    pub next: Option<String>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind { #[default] Head, Folder, List, Smart, /** A smart list of rekordbox, which we can't open. */ Closed, Connect }
impl Branch { pub fn is_list(&self) -> bool { matches!(self.kind, Kind::List | Kind::Smart) } }

/// What the mouse is dragging: tracks, as places in `rows`, or a line of the tree.
#[derive(Clone, Debug)]
pub enum Drag { Tracks(Vec<usize>), Branch(Branch) }
/// Where it goes: into a playlist, into the tree, or to a place in the open list.
#[derive(Clone, Debug)]
enum Target { List(String), Tree(Place), Order(String, usize) }
pub struct Rename { id: String, text: String, new: bool }
const NEW_SMART: &str = "New smart list";
/// The smart list being edited: as last shown, and as it is now.
pub struct Rules { id: String, shown: Smart, now: Smart, /** As typed, or made from the rules as long as nobody typed one. */ name: String, auto: bool, /** Just made: gone again if you cancel. */ fresh: bool }
pub struct Import { rx: crossbeam_channel::Receiver<Step>, list: Option<String> }
enum Step { Found(usize), Done(Vec<Row>) }

impl App {
    // --- selecting
    /// A click on line `i`: Ctrl adds or takes away, Shift takes everything up to here.
    pub(super) fn pick(&mut self, i: usize, m: Modifiers) {
        self.in_tree = false;
        let row = self.shown[i];
        if m.shift {
            let last = self.shown.len() - 1;
            let (a, b) = (self.anchor.min(i), self.anchor.max(i).min(last));
            if !m.command { self.picked.clear(); }
            self.picked.extend(self.shown[a..=b].iter().copied());
        } else if m.command {
            if self.picked.is_empty() { if let Some(o) = self.shown.get(self.sel) { self.picked.insert(*o); } }
            if !self.picked.remove(&row) { self.picked.insert(row); }
            self.anchor = i;
        } else { self.picked = [row].into(); self.anchor = i; }
        self.sel = i;
    }
    /// The selected tracks as places in `rows`, in the order they are shown.
    pub(super) fn chosen(&self) -> Vec<usize> {
        let v: Vec<usize> = self.shown.iter().copied().filter(|i| self.picked.contains(i)).collect();
        if v.is_empty() { self.shown.get(self.sel).copied().into_iter().collect() } else { v }
    }
    /// The playlist on screen, if it is one of yours.
    pub(super) fn own_list(&self) -> Option<String> { self.open_list.clone().filter(|l| matches!(self.home.own.find(l), Some(Node { what: What::List(_), .. }))) }
    pub(super) fn list_keys(&mut self, ctx: &Context) {
        let (all, undo, del, f2) = ctx.input_mut(|i| (i.consume_key(Modifiers::COMMAND, Key::A), i.consume_key(Modifiers::COMMAND, Key::Z), i.key_pressed(Key::Delete), i.key_pressed(Key::F2)));
        if all && !self.in_tree { self.picked = self.shown.iter().copied().collect(); }
        if undo { self.undo(); }
        if !del && !f2 { return; }
        let mut b = self.branches().get(self.tree_sel).filter(|b| self.in_tree && b.own && b.id.is_some()).cloned();
        // Tracks have no names to type, so F2 means the list they are in.
        if f2 && !self.in_tree { b = self.branches().into_iter().find(|b| b.own && b.id.is_some() && b.id == self.open_list); if let Some(id) = b.as_ref().and_then(|b| b.id.clone()) { self.reveal_branch(&id); } }
        match b { Some(b) if f2 => self.start_rename(&b), Some(b) => self.delete(&b), None if del && !self.in_tree => self.take_out(), _ => {} }
    }

    // --- changing the library
    pub(super) fn undo(&mut self) {
        if let Some(c) = self.cue_undo.take() { return self.undo_cues(c); }
        match self.home.own.undo() { Some(w) => { self.recollect(); self.say(format!("{w}: taken back.")); } None => self.say("There is nothing to take back.".into()) }
    }
    fn say_undo(&mut self, s: String) { self.say(s); self.undoable = true; self.cue_undo = None; }
    fn name_of(&self, id: &str) -> String { self.home.own.find(id).map_or(String::new(), |n| n.name.clone()) }
    fn rows_of(&self, l: &[usize]) -> Vec<Row> { l.iter().filter_map(|i| self.rows.get(*i).cloned()).collect() }
    fn add_to(&mut self, id: &str, l: &[usize]) {
        let rows = self.rows_of(l);
        let n = self.home.own.put_in(id, &rows, None);
        let (name, was) = (self.name_of(id), rows.len() - n);
        if n == 0 { self.say(format!("Already in “{name}”.")); }
        else { self.say_undo(format!("{} added to “{name}”.{}", own::tracks(n), match was { 0 => String::new(), 1 => " 1 was there already.".into(), w => format!(" {w} were there already.") })); }
        if self.open_list.as_deref() == Some(id) { self.refresh(); }
    }
    fn take_out(&mut self) {
        let Some(id) = self.own_list() else { return };
        let l: HashSet<usize> = self.chosen().into_iter().collect();
        if l.is_empty() { return; }
        self.home.own.take_out(&id, &l);
        let (name, at) = (self.name_of(&id), self.sel);
        self.refresh();
        self.sel = at.min(self.shown.len().saturating_sub(1)); self.anchor = self.sel;
        self.say_undo(format!("{} removed from “{name}”.", own::tracks(l.len())));
    }
    /// Shows a line of the tree, so that it can be seen what happened.
    fn reveal_branch(&mut self, id: &str) {
        if let Some(i) = self.branches().iter().position(|b| b.id.as_deref() == Some(id)) { self.tree_sel = i; self.tree_scroll = true; }
    }
    /// A new list or folder, with these tracks in it. Its name can be typed at once.
    fn new_list(&mut self, at: Place, what: What, tracks: &[usize]) {
        let (name, smart) = (match what { What::Folder(_) => "New folder", What::List(_) => "New playlist", What::Smart(_) => NEW_SMART }, matches!(what, What::Smart(_)));
        if let Some(f) = &at.folder { self.open_folders.insert(f.clone()); }
        let id = self.home.own.add(name, what, &at);
        if !tracks.is_empty() { let rows = self.rows_of(tracks); self.home.own.put_in(&id, &rows, None); }
        self.reveal_branch(&id);
        self.in_tree = true;
        if !smart { self.rename = Some(Rename { id: id.clone(), text: name.into(), new: true }); }
        if smart {
            self.show_list(Some(id.clone()));
            self.rules = Some(Rules { id, name: String::new(), auto: true, fresh: true, shown: Smart::default(), now: Smart { any: false, rules: vec![Rule::Text { of: Word::Folder, not: false, text: String::new() }] } });
        }
    }
    pub(super) fn start_rename(&mut self, b: &Branch) { if let Some(id) = &b.id { self.rename = Some(Rename { id: id.clone(), text: b.name.clone(), new: true }); } }
    pub(super) fn renaming(&self, b: &Branch) -> bool { self.rename.as_ref().map_or(false, |n| Some(&n.id) == b.id.as_ref()) }
    pub(super) fn rename_field(&mut self, ui: &mut Ui, r: Rect) {
        let Some(n) = &mut self.rename else { return };
        let resp = ui.put(r, TextEdit::singleline(&mut n.text).id(Id::new("rename")).font(text(14.5)).margin(Margin::symmetric(3, 1)));
        if std::mem::take(&mut n.new) {
            resp.request_focus();
            // All of it selected, so that typing replaces it.
            let mut s = egui::text_edit::TextEditState::load(ui.ctx(), resp.id).unwrap_or_default();
            s.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(n.text.chars().count()))));
            s.store(ui.ctx(), resp.id);
        } else if !resp.has_focus() {
            let n = self.rename.take().unwrap();
            if !ui.input(|i| i.key_pressed(Key::Escape)) { self.home.own.rename(&n.id, &n.text); }
        }
    }
    fn delete(&mut self, b: &Branch) {
        let Some(name) = b.id.as_ref().and_then(|id| self.home.own.delete(id)) else { return };
        self.refresh();
        self.say_undo(format!("“{name}” deleted. The tracks themselves stay."));
    }
    pub(super) fn edit(&mut self, b: &Branch) {
        let Some(id) = b.id.clone() else { return };
        let Some(Node { what: What::Smart(s), .. }) = self.home.own.find(&id) else { return };
        let auto = b.name == s.name(self.set.keys) || b.name == NEW_SMART;
        self.rules = Some(Rules { id: id.clone(), name: b.name.clone(), auto, fresh: false, shown: s.clone(), now: s.clone() });
        self.show_list(Some(id));
    }
    /// A playlist or folder of the other library, copied into yours.
    fn bring(&mut self, b: &Branch, at: Place) {
        fn find<'a>(l: &'a [Playlist], id: &str) -> Option<&'a Playlist> { l.iter().find_map(|p| if p.id == id { Some(p) } else { find(&p.children, id) }) }
        fn node(p: &Playlist, h: &Home) -> Option<Bring> {
            if p.folder { Some(Bring::Folder(p.name.clone(), p.children.iter().filter_map(|c| node(c, h)).collect())) }
            else if p.smart { None } else { Some(Bring::List(p.name.clone(), h.tracks(Some(&p.id)).unwrap_or_default())) }
        }
        let Some(n) = b.id.as_ref().and_then(|id| find(&self.tree, id)).and_then(|p| node(p, &self.home)) else { return };
        if let Some(f) = &at.folder { self.open_folders.insert(f.clone()); }
        let id = self.home.own.bring(n, &at);
        self.reveal_branch(&id);
        self.say_undo(format!("“{}” copied to your SpectreDeck library. Changes in one don't change the other.", b.name));
    }

    // --- dragging
    /// Something dragged with the mouse: shows where it would go, and puts it there.
    pub(super) fn drop_track(&mut self, ctx: &Context, v: &View) {
        let Some(drag) = self.drag.clone() else { return };
        let (at, down, esc) = ctx.input(|i| (i.pointer.latest_pos(), i.pointer.primary_down(), i.key_pressed(Key::Escape)));
        let Some(p) = at.filter(|_| !esc) else { self.drag = None; return };
        let g = ctx.layer_painter(LayerId::new(Order::Tooltip, Id::new("drag")));
        let title = |i: usize| self.rows.get(i).map_or(String::new(), |r| short_text(&r.title, 42));
        let first = title(self.shown.get(self.sel).copied().unwrap_or(0));
        let mut c = INK;
        let mut words = match &drag { Drag::Tracks(l) if l.len() > 1 => own::tracks(l.len()), Drag::Tracks(_) => first.clone(), Drag::Branch(b) => short_text(&b.name, 42) };
        let deck = self.drops.iter().copied().find(|(r, _)| r.contains(p)).filter(|_| matches!(drag, Drag::Tracks(_)));
        let to = if deck.is_some() { None } else { self.target(&drag, p) };
        if let Some((_, d)) = deck {
            let busy = v.decks[d].playing;
            c = if busy { Color32::from_rgb(0xFF, 0x4B, 0x40) } else { PLAY };
            for (r, _) in self.drops.iter().filter(|x| x.1 == d) { g.rect(r.shrink(1.5), 0.0, c.gamma_multiply(0.14), stroke(3.0, c), StrokeKind::Inside); }
            words = if busy { format!("Deck {} is playing", d + 1) } else { format!("Load on deck {}: {first}", d + 1) };
        } else if let Some((_, mark, say)) = &to {
            c = SYNC;
            if mark.height() < 4.0 { g.rect_filled(*mark, 0.0, SYNC); } else { g.rect(mark.shrink(1.0), 2.0, SYNC.gamma_multiply(0.18), stroke(2.0, SYNC), StrokeKind::Inside); }
            if !say.is_empty() { words = format!("{say}: {words}"); }
        }
        if !down {
            self.drag = None;
            match (deck, to) { (Some((_, d)), _) => self.load(d), (_, Some((t, ..))) => self.put(drag, t), _ => {} }
            return;
        }
        let t = g.layout_no_wrap(words, bold(15.0), Color32::BLACK);
        let b = Rect::from_min_size(p + vec2(14.0, 10.0), t.size() + vec2(16.0, 8.0));
        g.rect_filled(b, 4.0, c);
        g.galley(b.min + vec2(8.0, 4.0), t, Color32::BLACK);
        ctx.set_cursor_icon(CursorIcon::Grabbing);
    }
    /// Where in the library this would go: the place, what to mark, and in words.
    fn target(&self, drag: &Drag, p: Pos2) -> Option<(Target, Rect, &'static str)> {
        if !self.lib_at.contains(p) { return None; }
        if let Some((r, i)) = self.tree_at.iter().find(|(r, _)| r.contains(p)) {
            let tree = self.branches();
            let b = tree.get(*i).filter(|b| b.own)?;
            let line = |y: f32| Rect::from_min_size(pos2(r.left() + 10.0 + b.depth as f32 * 14.0, y - 1.0), vec2(r.width() - 20.0 - b.depth as f32 * 14.0, 2.0));
            let k = (p.y - r.top()) / r.height();
            let into = |f: &Option<String>, before: Option<String>| Target::Tree(Place { folder: f.clone(), before });
            return match (drag, b.kind) {
                (Drag::Tracks(_), Kind::List) => Some((Target::List(b.id.clone()?), *r, "Add to this playlist")),
                (Drag::Tracks(_), Kind::Folder) => Some((into(&b.id, None), *r, "New playlist here")),
                (Drag::Tracks(_), Kind::Head) => Some((into(&None, None), *r, "New playlist")),
                (Drag::Tracks(_), _) => None,
                (Drag::Branch(_), Kind::Head) => Some((into(&None, self.home.own.lists().first().map(|n| n.id.clone())), line(r.bottom()), "")),
                (Drag::Branch(d), _) if d.id == b.id => None,
                (Drag::Branch(_), Kind::Folder) if (0.25..0.75).contains(&k) || b.open && k >= 0.75 => Some((into(&b.id, None), *r, "Into this folder")),
                (Drag::Branch(_), _) if k < 0.5 => Some((into(&b.parent, b.id.clone()), line(r.top()), "")),
                (Drag::Branch(_), _) => Some((into(&b.parent, b.next.clone()), line(r.bottom()), "")),
            };
        }
        // Within a playlist of yours, while it is in its own order: to another place.
        let l = self.own_list()?;
        if !matches!(drag, Drag::Tracks(_)) || self.sort != (Column::List, true) || !self.search.trim().is_empty() { return None; }
        let (r, i) = self.rows_at.iter().find(|(r, _)| r.contains(p)).or_else(|| self.rows_at.last().filter(|(r, _)| p.y > r.bottom() && p.x > r.left()))?;
        let after = p.y > r.center().y;
        Some((Target::Order(l, i + after as usize), Rect::from_min_size(pos2(r.left(), if after { r.bottom() } else { r.top() } - 1.0), vec2(r.width(), 2.0)), ""))
    }
    fn put(&mut self, drag: Drag, to: Target) {
        match (drag, to) {
            (Drag::Tracks(l), Target::List(id)) => self.add_to(&id, &l),
            (Drag::Tracks(l), Target::Tree(at)) => self.new_list(at, What::List(vec![]), &l),
            (Drag::Tracks(l), Target::Order(id, before)) => {
                let now = self.home.own.reorder(&id, &l.into_iter().collect(), before);
                self.refresh();
                (self.sel, self.anchor) = (now.start, now.start);
                self.picked = now.collect();
            }
            (Drag::Branch(b), Target::Tree(at)) if b.own => if let Some(id) = &b.id {
                if self.home.own.move_to(id, &at) { if let Some(f) = at.folder { self.open_folders.insert(f); } self.reveal_branch(id); }
            },
            (Drag::Branch(b), Target::Tree(at)) => self.bring(&b, at),
            _ => {}
        }
    }

    // --- menus
    pub(super) fn new_menu(&mut self, ui: &mut Ui, at: Place) {
        if ui.button("New playlist").clicked() { self.new_list(at.clone(), What::List(vec![]), &[]); }
        if ui.button("New smart list").on_hover_text("Fills itself with the tracks that fit your rules").clicked() { self.new_list(at.clone(), What::Smart(Smart::default()), &[]); }
        if ui.button("New folder").clicked() { self.new_list(at, What::Folder(vec![]), &[]); }
        ui.separator();
        self.import_buttons(ui);
    }
    pub(super) fn branch_menu(&mut self, ui: &mut Ui, b: &Branch) {
        let Some(id) = b.id.clone() else { if b.kind == Kind::List { self.import_buttons(ui); } return };
        if !b.own {
            if b.kind == Kind::Closed { ui.label(RichText::new("Smart lists can't be copied").color(MUTED)); }
            else if ui.button("Copy to SpectreDeck").on_hover_text("As one of your own, which you can change").clicked() { self.bring(b, Place::default()); }
            return;
        }
        match b.kind {
            Kind::Folder => { self.new_menu(ui, Place { folder: Some(id.clone()), before: None }); ui.separator(); }
            Kind::Smart => {
                if ui.button("Edit rules and name…").clicked() { self.edit(b); }
                if ui.button("Make a playlist of it").on_hover_text("With the tracks that fit now, to change by hand").clicked() {
                    let rows = self.home.tracks(Some(&id)).unwrap_or_default();
                    let new = self.home.own.bring(Bring::List(b.name.clone(), rows), &Place { folder: b.parent.clone(), before: b.next.clone() });
                    self.reveal_branch(&new);
                }
            }
            _ => {}
        }
        if ui.button("Rename").on_hover_text(if b.kind == Kind::Smart { "F2, or a double-click to change the rules as well" } else { "F2, or a double-click" }).clicked() { self.start_rename(b); }
        if ui.button("Duplicate").clicked() { self.home.own.copy(&id); }
        if ui.button("Delete").clicked() { self.delete(b); }
    }
    pub(super) fn row_menu(&mut self, ui: &mut Ui, v: &View, row: &Row) {
        let l = self.chosen();
        if l.len() > 1 { ui.label(RichText::new(own::tracks(l.len())).color(MUTED)); }
        else {
            let decks: Vec<usize> = if self.set.four_decks { (0..DECKS).collect() } else { self.shown_decks.to_vec() };
            for d in decks { if ui.add_enabled(!v.decks[d].playing, Button::new(format!("Load on deck {}", d + 1)).shortcut_text(format!("SHIFT {}", d + 1))).clicked() { self.load(d); } }
        }
        ui.separator();
        ui.menu_button("Add to playlist", |ui| {
            if ui.button("New playlist…").clicked() { self.new_list(Place::default(), What::List(vec![]), &l); }
            let all = self.home.own.playlists();
            if !all.is_empty() { ui.separator(); }
            ScrollArea::vertical().max_height(380.0).show(ui, |ui| for (id, name) in all { if ui.button(name).clicked() { self.add_to(&id, &l); } });
        });
        if self.own_list().is_some() && ui.button("Remove from this playlist").on_hover_text("Delete").clicked() { self.take_out(); }
        let mut go = None;
        containers::menu::SubMenuButton::new("Auto hot cues").config(containers::menu::MenuConfig::new().close_behavior(PopupCloseBehavior::CloseOnClickOutside)).ui(ui, |ui| go = self.auto_choices(ui));
        if let Some(replace) = go { let rows = self.rows_of(&l); self.auto_rows(v, rows, replace); ui.close(); }
        ui.separator();
        let changed: Vec<Row> = self.rows_of(&l).into_iter().filter(|r| edited(&r.path).is_some()).collect();
        if !changed.is_empty() {
            let other = self.home.src().map(|s| s.name()).filter(|_| changed.iter().any(|r| !r.is_file()));
            let (name, tip) = match other {
                Some(n) => (format!("Back to the cues and grid of {n}"), format!("Forgets what you changed in SpectreDeck, for {}. Can be undone.", own::tracks(changed.len()))),
                None => ("Forget cues and beat grid".into(), format!("What you set by hand, for {}. Can be undone.", own::tracks(changed.len()))),
            };
            if ui.button(name).on_hover_text(tip).clicked() { self.revert(v, changed); }
        }
        if ui.button("Show in folder").clicked() { if !show_file(std::path::Path::new(&row.path)) { self.say(format!("The folder of this track was not found: {}", row.path)); } }
        let mine: Vec<String> = self.rows_of(&l).into_iter().filter(|r| r.is_file() && self.home.own.song(&r.path).map_or(false, |s| s.mine)).map(|r| r.path).collect();
        if !mine.is_empty() && ui.button("Remove from the collection").on_hover_text("The files stay where they are").clicked() {
            self.home.own.forget(&mine);
            self.recollect();
            self.say_undo(format!("{} removed from the collection. The files stay.", own::tracks(mine.len())));
        }
    }

    // --- smart lists
    pub(super) fn edit_rules(&mut self, ctx: &Context) {
        let Some(Rules { id, shown, now: mut s, mut name, mut auto, fresh }) = self.rules.take() else { return };
        if self.home.own.find(&id).is_none() { return; }
        let (mut open, mut done, mut cancel) = (true, false, false);
        Window::new(RichText::new("Smart list").font(bold(16.0))).id(Id::new("rules")).open(&mut open).collapsible(false).resizable(false).default_pos(pos2(ctx.content_rect().center().x - 300.0, 110.0)).show(ctx, |ui| {
            ui.set_width(600.0);
            ui.horizontal(|ui| {
                ui.label("Name");
                let made = s.name(self.set.keys);
                if auto { name = made.clone(); }
                let e = ui.add(TextEdit::singleline(&mut name).hint_text(if made.is_empty() { NEW_SMART } else { &made }).desired_width(440.0));
                // Emptied, it follows the rules again.
                if e.changed() { auto = name.trim().is_empty(); }
                e.on_hover_text("Made from the rules, unless you type one");
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| { ui.label("Tracks that fit"); ui.selectable_value(&mut s.any, false, "all rules"); ui.selectable_value(&mut s.any, true, "any rule"); });
            ui.add_space(6.0);
            let mut gone = None;
            for (i, r) in s.rules.iter_mut().enumerate() {
                ui.push_id(i, |ui| ui.horizontal(|ui| { if ui.button("×").on_hover_text("Remove this rule").clicked() { gone = Some(i); } rule_line(ui, r, self.set.keys); }));
            }
            if let Some(i) = gone { s.rules.remove(i); }
            ui.add_space(4.0);
            if ui.button("Add a rule").clicked() { s.rules.push(Rule::Text { of: Word::Genre, not: false, text: String::new() }); }
            ui.add_space(8.0);
            ui.separator();
            ui.horizontal(|ui| {
                done = ui.button("Done").clicked();
                cancel = ui.button("Cancel").clicked();
                ui.label(RichText::new(format!("{} right now. The list keeps itself up to date.", own::tracks(self.rows.len()))).color(MUTED));
            });
        });
        let here = self.open_list.as_ref() == Some(&id);
        if done || cancel || !open {
            if cancel && fresh { self.home.own.delete(&id); } else if !cancel { self.home.own.set_smart(&id, s, &name); }
            if here { self.refresh(); }
            return;
        }
        // The list behind the window shows what the rules find.
        if s != shown && here {
            self.rows = self.home.fitting(&s);
            self.picked.clear(); (self.sel, self.anchor) = (0, 0);
            self.filter();
            self.files.check(self.rows.iter().map(|r| r.path.clone()).collect());
        }
        self.rules = Some(Rules { id, shown: s.clone(), now: s, name, auto, fresh });
    }

    // --- files from outside
    fn read_files(&mut self, list: Option<String>, paths: impl FnOnce() -> Vec<PathBuf> + Send + 'static) {
        let (tx, rx) = crossbeam_channel::unbounded();
        self.import = Some(Import { rx, list });
        std::thread::spawn(move || {
            let mut rows = vec![];
            for (i, p) in own::music_in(&paths()).iter().enumerate() {
                rows.push(own::from_file(p));
                if i % 50 == 49 && tx.send(Step::Found(i + 1)).is_err() { return; }
            }
            let _ = tx.send(Step::Done(rows));
        });
    }
    pub(super) fn import_buttons(&mut self, ui: &mut Ui) {
        #[cfg(windows)]
        {
            let list = self.own_list();
            if ui.button("Add music files…").clicked() { self.read_files(list.clone(), || rfd::FileDialog::new().add_filter("Music", crate::tags::KINDS).pick_files().unwrap_or_default()); }
            if ui.button("Add a folder…").on_hover_text("With everything in it").clicked() { self.read_files(list, || rfd::FileDialog::new().pick_folders().unwrap_or_default()); }
        }
        #[cfg(not(windows))]
        ui.label(RichText::new("Drop music files or folders here to add them").color(MUTED));
    }
    /// Files dropped onto the window: one goes on the deck it was dropped on; more
    /// than one, a folder, or anything dropped on the browser goes into the library.
    pub(super) fn dropped(&mut self, ctx: &Context, v: &View) {
        let files: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
        let Some(first) = files.first().cloned() else { return };
        let at = mouse(ctx);
        if files.len() == 1 && first.is_file() && !at.map_or(false, |p| self.lib_at.contains(p)) {
            let deck = at.and_then(|p| self.drops.iter().find(|(r, _)| r.contains(p)).map(|x| x.1));
            let d = deck.unwrap_or(self.shown_decks[(at.map_or(0.0, |p| p.x) > ctx.content_rect().center().x) as usize]);
            if v.decks[d].playing { self.say(format!("Deck {} is playing. Stop it before loading another track.", d + 1)); } else { let _ = self.node.cmd.send(Cmd::Load(d, Job::for_file(&first))); }
            return;
        }
        // On the name of a playlist, or into the one on screen.
        let on = at.and_then(|p| self.tree_at.iter().find(|(r, _)| r.contains(p))).map(|x| x.1);
        let list = match on { Some(i) => self.branches().get(i).filter(|b| b.own && b.kind == Kind::List).and_then(|b| b.id.clone()), None => self.own_list() };
        self.read_files(list, move || files);
    }
    pub(super) fn take_import(&mut self) {
        let Some(im) = &self.import else { return };
        match im.rx.try_iter().last() {
            None => {}
            Some(Step::Found(n)) => self.say(format!("Reading music files: {n} so far.")),
            Some(Step::Done(rows)) => {
                let list = self.import.take().and_then(|i| i.list);
                // Nothing chosen in the window that asked for files.
                if rows.is_empty() { return; }
                let new: Vec<Row> = rows.iter().filter(|r| self.home.row(&r.path).is_none()).cloned().collect();
                let n = self.home.own.add_songs(&new);
                let into = list.map(|l| (self.home.own.put_in(&l, &rows, None), self.name_of(&l)));
                self.recollect();
                match into {
                    Some((m, name)) if m > 0 => self.say_undo(format!("{} added to “{name}”.", own::tracks(m))),
                    None if n > 0 => self.say_undo(format!("{} added to the collection.", own::tracks(n))),
                    _ => self.say("These tracks are there already.".into()),
                }
            }
        }
    }
}

/// Where the mouse is. While something is dragged in from outside, Windows does
/// not tell the window, so it has to be asked.
fn mouse(ctx: &Context) -> Option<Pos2> {
    #[cfg(windows)]
    {
        let mut p = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
        let ok = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut p) } != 0;
        if let (true, Some(w)) = (ok, ctx.input(|i| i.viewport().inner_rect)) {
            let k = ctx.pixels_per_point();
            return Some(pos2(p.x as f32 / k, p.y as f32 / k) - w.min.to_vec2());
        }
    }
    ctx.pointer_latest_pos()
}

/// One rule of a smart list, to be changed with the mouse.
fn rule_line(ui: &mut Ui, r: &mut Rule, style: Style) {
    const WHAT: [&str; 12] = ["Folder", "Genre", "Title", "Artist", "Anywhere", "BPM", "Key", "Length", "Year", "Rating", "Added", "Hot cues"];
    const WORDS: [Word; 5] = [Word::Folder, Word::Genre, Word::Title, Word::Artist, Word::Anywhere];
    let now = match r {
        Rule::Text { of, .. } => WORDS.iter().position(|w| w == of).unwrap_or(0),
        Rule::Between { of, .. } => match of { Number::Bpm => 5, Number::Minutes => 7, Number::Year => 8, Number::Rating => 9 },
        Rule::Key { .. } => 6, Rule::Recent { .. } => 10, Rule::HotCues { .. } => 11,
    };
    let mut want = now;
    ComboBox::from_id_salt("what").selected_text(WHAT[now]).width(110.0).height(400.0).show_ui(ui, |ui| for (i, n) in WHAT.iter().enumerate() { ui.selectable_value(&mut want, i, *n); });
    if want != now {
        *r = match want {
            0..=4 => match r { Rule::Text { not, text, .. } => Rule::Text { of: WORDS[want], not: *not, text: text.clone() }, _ => Rule::Text { of: WORDS[want], not: false, text: String::new() } },
            5 => Rule::Between { of: Number::Bpm, from: 120.0, to: 130.0 },
            6 => Rule::Key { key: "8A".into(), steps: 1 },
            7 => Rule::Between { of: Number::Minutes, from: 0.0, to: 10.0 },
            8 => Rule::Between { of: Number::Year, from: 2020.0, to: chrono::Datelike::year(&chrono::Local::now()) as f64 },
            9 => Rule::Between { of: Number::Rating, from: 4.0, to: 5.0 },
            10 => Rule::Recent { days: 30 },
            _ => Rule::HotCues { any: true },
        };
    }
    match r {
        Rule::Text { not, text, .. } => {
            ui.selectable_value(not, false, "contains"); ui.selectable_value(not, true, "does not contain");
            ui.add(TextEdit::singleline(text).desired_width(220.0));
        }
        Rule::Between { of, from, to } => {
            let (lo, hi, decimals, speed) = match of { Number::Bpm => (20.0, 400.0, 2, 0.1), Number::Minutes => (0.0, 600.0, 1, 0.1), Number::Year => (1900.0, 2200.0, 0, 0.1), Number::Rating => (0.0, 5.0, 0, 0.03) };
            for (word, x) in [("from", from), ("to", to)] { ui.label(word); ui.add(DragValue::new(x).range(lo..=hi).speed(speed).max_decimals(decimals)); }
            ui.label(match of { Number::Minutes => "minutes", Number::Rating => "stars", _ => "" });
        }
        Rule::Key { key, steps } => {
            let how = if style == Style::Library { Style::Camelot } else { style };
            ComboBox::from_id_salt("key").selected_text(keys::text(key, how, 0)).width(70.0).height(420.0).show_ui(ui, |ui| for n in 1..=12 { for minor in [true, false] { let k = Tone { n, minor }.camelot(); let t = keys::text(&k, how, 0); ui.selectable_value(key, k, t); } });
            for (n, s) in [("only this key", 0), ("1 step", 1), ("2 steps", 2)] { ui.selectable_value(steps, s, n).on_hover_text("How far a key may be away on the wheel of keys to still fit"); }
        }
        Rule::Recent { days } => { ui.label("in the last"); ui.add(DragValue::new(days).range(1..=3650).speed(0.2)); ui.label("days"); }
        Rule::HotCues { any } => { ui.selectable_value(any, true, "has some"); ui.selectable_value(any, false, "has none"); }
    }
}
