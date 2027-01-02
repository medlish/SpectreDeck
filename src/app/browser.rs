//! The browser: the tree of playlists on the left, the tracks on the right.
use super::*;
use crate::own::{Node, Place, What};

impl App {
    pub(super) fn open_library(&mut self) {
        let p = self.args.db.clone().unwrap_or_else(|| if self.set.library.trim().is_empty() { library::default_db() } else { PathBuf::from(self.set.library.trim()) });
        self.tree.clear(); self.rows.clear(); self.shown.clear(); self.lib_error.clear();
        let src = match library::open(&p, &self.set.library_key).and_then(|l| Ok((l.playlists()?, l))) {
            Ok((t, l)) => { self.tree = t; Some(l) }
            Err(e) => { self.lib_error = format!("{e:#}"); None }
        };
        if let Err(e) = self.home.connect(src) { self.say(format!("{e:#}")); }
        if let Some(t) = self.home.own.trouble.take() { self.say(t); }
        self.known_files();
        self.show_list(None);
    }
    /// What the other DJ loads is not sent if you have it yourself.
    fn known_files(&self) { *self.node.own.lock() = self.home.all().iter().map(|r| net::Own::new(&r.title, &r.artist, r.bpm, &r.path)).collect(); }

    /// Opens the browser where it was last time.
    pub(super) fn resume(&mut self) {
        fn has(l: &[Playlist], id: &str) -> bool { l.iter().any(|p| p.id == id && !p.folder && !p.smart || has(&p.children, id)) }
        let b = self.set.browser.clone();
        self.open_folders = b.folders.into_iter().collect();
        let there = |l: &String| self.home.own.find(l).map_or_else(|| has(&self.tree, l), |n| !matches!(n.what, What::Folder(_)));
        if b.list.as_ref().map_or(false, there) { self.show_list(b.list); } else if b.list.is_some() { return; }
        self.sort = (b.sort, !b.down);
        self.filter();
        if let Some(i) = self.shown.iter().position(|i| self.rows[*i].id == b.track) { (self.sel, self.anchor) = (i, i); }
        self.tree_sel = self.branches().iter().position(|x| x.is_list() && x.id == self.open_list).unwrap_or(0);
        self.tree_scroll = true;
    }

    pub(super) fn show_list(&mut self, id: Option<String>) {
        self.open_list = id; self.sel = 0; self.scroll_to = true; self.sort = (Column::List, true);
        self.fetch();
        self.anchor = 0;
    }
    fn fetch(&mut self) {
        match self.home.tracks(self.open_list.as_deref()) { Ok(r) => self.rows = r, Err(e) => self.say(format!("{e:#}")) }
        self.files.check(self.rows.iter().map(|r| r.path.clone()).collect());
        self.picked.clear();
        self.filter();
    }
    /// The same list again after a change, with the cursor where it was.
    pub(super) fn refresh(&mut self) {
        if self.open_list.as_ref().map_or(false, |l| l.starts_with("own:") && self.home.own.find(l).is_none()) { return self.show_list(None); }
        let at = self.shown.get(self.sel).map(|i| self.rows[*i].path.clone());
        self.fetch();
        if let Some(i) = at.and_then(|p| self.shown.iter().position(|i| self.rows[*i].path == p)) { self.sel = i; }
        self.anchor = self.sel;
        self.tree_sel = self.tree_sel.min(self.branches().len() - 1);
    }
    /// After tracks came to the collection, or left it.
    pub(super) fn recollect(&mut self) { if let Err(e) = self.home.collect() { self.say(format!("{e:#}")); } self.known_files(); self.refresh(); }

    pub(super) fn filter(&mut self) {
        let q = self.search.to_lowercase();
        let r = &self.rows;
        self.shown = (0..r.len()).filter(|i| q.split_whitespace().all(|w| r[*i].title.to_lowercase().contains(w) || r[*i].artist.to_lowercase().contains(w))).collect();
        let (c, up) = self.sort;
        match c {
            Column::List => {}
            Column::Title => self.shown.sort_by_cached_key(|i| r[*i].title.to_lowercase()),
            Column::Artist => self.shown.sort_by_cached_key(|i| r[*i].artist.to_lowercase()),
            Column::Bpm => self.shown.sort_by_cached_key(|i| (tempo(&r[*i]) * 1000.0) as i64),
            Column::Time => self.shown.sort_by_key(|i| r[*i].length),
            Column::Key => self.shown.sort_by_cached_key(|i| { let k = &r[*i].key; (Tone::read(k, 0).map_or((99, false), |x| (x.n, x.minor)), k.clone()) }),
        }
        if !up { self.shown.reverse(); }
        self.sel = self.sel.min(self.shown.len().saturating_sub(1));
    }


    pub(super) fn branches(&self) -> Vec<Branch> {
        fn theirs(v: &mut Vec<Branch>, l: &[Playlist], depth: usize, open: &HashSet<String>) {
            for p in l {
                let o = open.contains(&p.id);
                v.push(Branch { depth, id: Some(p.id.clone()), name: p.name.clone(), kind: if p.folder { Kind::Folder } else if p.smart { Kind::Closed } else { Kind::List }, open: o, ..Default::default() });
                if p.folder && o { theirs(v, &p.children, depth + 1, open); }
            }
        }
        fn ours(v: &mut Vec<Branch>, l: &[Node], depth: usize, parent: Option<&String>, open: &HashSet<String>) {
            for (i, n) in l.iter().enumerate() {
                let o = open.contains(&n.id);
                v.push(Branch { depth, id: Some(n.id.clone()), name: n.name.clone(), kind: match n.what { What::Folder(_) => Kind::Folder, What::List(_) => Kind::List, What::Smart(_) => Kind::Smart }, open: o, own: true, parent: parent.cloned(), next: l.get(i + 1).map(|n| n.id.clone()) });
                if let (What::Folder(c), true) = (&n.what, o) { ours(v, c, depth + 1, Some(&n.id), open); }
            }
        }
        let head = |name: String, own: bool| Branch { name, own, ..Default::default() };
        let mut v = vec![Branch { name: "Collection".into(), kind: Kind::List, ..Default::default() }, head("SPECTREDECK".into(), true)];
        ours(&mut v, self.home.own.lists(), 0, None, &self.open_folders);
        match self.home.src() {
            Some(s) => { v.push(head(s.name().to_uppercase(), false)); theirs(&mut v, &self.tree, 0, &self.open_folders); }
            None => { v.push(head("REKORDBOX, VIRTUALDJ".into(), false)); v.push(Branch { name: "Connect a library…".into(), kind: Kind::Connect, ..Default::default() }); }
        }
        v
    }

    pub(super) fn browse(&mut self, n: i32) {
        let step = |i: usize, len: usize| (i as i64 + n as i64).clamp(0, len.saturating_sub(1) as i64) as usize;
        if self.in_tree {
            // Headings are only for reading.
            let tree = self.branches();
            let i = step(self.tree_sel, tree.len());
            let ok = |i: &usize| tree[*i].kind != Kind::Head;
            let to = if n >= 0 { (i..tree.len()).find(ok).or_else(|| (0..i).rev().find(ok)) } else { (0..=i).rev().find(ok) };
            self.tree_sel = to.unwrap_or(0); self.tree_scroll = true;
        } else { self.sel = step(self.sel, self.shown.len()); self.anchor = self.sel; self.picked.clear(); self.scroll_to = true; }
    }

    pub(super) fn enter(&mut self) {
        if !self.in_tree { return; }
        let v = self.branches();
        let Some(b) = v.get(self.tree_sel) else { return };
        match (&b.id, b.kind) {
            (Some(id), Kind::Folder) => if !self.open_folders.remove(id) { self.open_folders.insert(id.clone()); },
            (_, Kind::Closed) => self.say("Smart playlists of rekordbox can't be opened. You can make one of your own: + beside SPECTREDECK.".into()),
            (_, Kind::Connect) => { self.show_settings = true; self.tab = 4; }
            (id, Kind::List | Kind::Smart) => { self.show_list(id.clone()); self.in_tree = false; }
            _ => {}
        }
    }

    pub(super) fn back(&mut self) {
        self.in_tree = !self.in_tree;
        if self.in_tree { self.tree_scroll = true; } else { self.scroll_to = true; }
    }

    pub(super) fn library(&mut self, ui: &mut Ui, v: &View) {
        let full = ui.available_rect_before_wrap();
        ui.painter().rect_filled(full, 0.0, PANEL);
        self.lib_at = full;
        if self.home.is_empty() {
            ui.scope_builder(UiBuilder::new().max_rect(full.shrink(18.0)), |ui| {
                ui.label(RichText::new("Set up your music library").font(bold(19.0)));
                ui.label(RichText::new(&self.lib_error).color(MUTED));
                ui.add_space(4.0);
                ui.label("A one-time step. SpectreDeck reads your tracks, cues and playlists from rekordbox or VirtualDJ — only reading, never changing them. rekordbox is found automatically; for VirtualDJ, paste the path to its database.xml (one per drive, e.g. E:\\VirtualDJ\\database.xml). Or start without either: drop music files or whole folders here, and they become your SpectreDeck library.");
                ui.horizontal(|ui| {
                    ui.add(TextEdit::singleline(&mut self.set.library).hint_text(library::default_db().display().to_string()).desired_width(430.0));
                    if library::needs_key() { ui.add(TextEdit::singleline(&mut self.set.library_key).password(true).hint_text("library key").desired_width(200.0)); }
                    if ui.button("Open library").clicked() { self.args.db = None; self.set.save(); self.open_library(); }
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| self.import_buttons(ui));
            });
            return;
        }
        let tw = self.set.tree_width.round();
        let tree = Rect::from_min_size(full.min, vec2(tw, full.height()));
        ui.painter().rect_filled(tree, 0.0, Color32::from_rgb(0x15, 0x15, 0x15));
        let branches = self.branches();
        self.tree_sel = self.tree_sel.min(branches.len() - 1);
        let mut click = None;
        self.tree_at.clear(); self.rows_at.clear();
        ui.scope_builder(UiBuilder::new().max_rect(tree.shrink2(vec2(0.0, 4.0))), |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let rh = 23.0;
            let mut sa = ScrollArea::vertical().id_salt("tree").auto_shrink(false);
            if std::mem::take(&mut self.tree_scroll) { sa = sa.vertical_scroll_offset(reveal(self.tree_sel, branches.len(), rh, self.scrolled[0])); }
            let out = sa.show_rows(ui, rh, branches.len(), |ui, range| for i in range {
                let b = &branches[i];
                let (r, resp) = ui.allocate_exact_size(vec2(tw, rh), Sense::click_and_drag());
                self.tree_at.push((r, i));
                let y = r.center().y;
                if b.kind == Kind::Head {
                    ui.painter().line_segment([r.left_top() + vec2(10.0, 3.0), r.right_top() + vec2(-10.0, 3.0)], stroke(1.0, HOVER));
                    label(ui, pos2(r.left() + 10.0, y + 2.0), Align2::LEFT_CENTER, &b.name, bold(11.5), MUTED);
                    if b.own {
                        let p = key(ui, Rect::from_center_size(pos2(r.right() - 20.0, y + 2.0), vec2(20.0, 16.0)), "+", 14.0, None, true).on_hover_text("New playlist, smart list or folder");
                        Popup::menu(&p).show(|ui| self.new_menu(ui, Place::default()));
                        resp.context_menu(|ui| self.new_menu(ui, Place::default()));
                    }
                    continue;
                }
                let cur = i == self.tree_sel && self.in_tree;
                let open = b.is_list() && b.id == self.open_list;
                if cur { ui.painter().rect_filled(r, 0.0, SELECT); } else if open { ui.painter().rect_filled(r, 0.0, HOVER); } else if resp.hovered() { ui.painter().rect_filled(r, 0.0, RAISED); }
                let x = r.left() + 10.0 + b.depth as f32 * 14.0;
                let p = ui.painter();
                match b.kind {
                    Kind::Folder => {
                        let t = if b.open { vec![pos2(x, y - 2.5), pos2(x + 8.0, y - 2.5), pos2(x + 4.0, y + 3.0)] } else { vec![pos2(x + 1.5, y - 4.0), pos2(x + 7.0, y), pos2(x + 1.5, y + 4.0)] };
                        p.add(Shape::convex_polygon(t, MUTED, Stroke::NONE));
                        p.rect_filled(Rect::from_min_size(pos2(x + 13.0, y - 5.5), vec2(6.0, 3.0)), 1.0, MUTED);
                        p.rect_filled(Rect::from_min_size(pos2(x + 13.0, y - 4.0), vec2(13.0, 9.5)), 1.0, MUTED);
                    }
                    // A funnel: what fits falls through.
                    Kind::Smart => {
                        p.add(Shape::convex_polygon(vec![pos2(x + 13.0, y - 5.0), pos2(x + 26.0, y - 5.0), pos2(x + 21.0, y + 1.0), pos2(x + 18.0, y + 1.0)], SYNC, Stroke::NONE));
                        p.rect_filled(Rect::from_min_max(pos2(x + 18.0, y), pos2(x + 21.0, y + 6.0)), 0.0, SYNC);
                    }
                    _ => for k in 0..3 { p.line_segment([pos2(x + 13.0, y - 4.0 + k as f32 * 4.0), pos2(x + if k == 2 { 20.0 } else { 26.0 }, y - 4.0 + k as f32 * 4.0)], stroke(1.5, MUTED)); },
                }
                if self.renaming(b) { self.rename_field(ui, Rect::from_min_max(pos2(x + 30.0, r.top() + 1.0), r.max - vec2(8.0, 1.0))); continue; }
                cell(ui, x + 33.0, y, r.right() - x - 40.0, &b.name, text(14.5), match b.kind { Kind::Closed => Color32::from_gray(0x5A), Kind::Connect => MUTED, _ => INK });
                if resp.clicked() { click = Some(i); }
                if resp.secondary_clicked() { (self.tree_sel, self.in_tree) = (i, true); }
                if resp.double_clicked() && b.own { if b.kind == Kind::Smart { self.edit(b); } else { self.start_rename(b); } }
                if b.id.is_some() && b.kind != Kind::Closed && resp.drag_started_by(PointerButton::Primary) { self.drag = Some(Drag::Branch(b.clone())); }
                resp.context_menu(|ui| self.branch_menu(ui, b));
            });
            self.scrolled[0] = (out.state.offset.y, out.inner_rect.height());
        });
        let edge = ui.interact(Rect::from_min_max(pos2(tree.right() - 4.0, full.top()), pos2(tree.right() + 4.0, full.bottom())), ui.id().with("tree width"), Sense::click_and_drag()).on_hover_cursor(CursorIcon::ResizeHorizontal);
        let wide = edge.hovered() || edge.dragged();
        if let (true, Some(p)) = (edge.dragged(), edge.interact_pointer_pos()) { self.set.tree_width = (p.x - full.left()).clamp(TREE.0, TREE.1); }
        if edge.double_clicked() { self.set.tree_width = 240.0; }
        if edge.drag_stopped() || edge.double_clicked() { self.set.save(); }
        edge.on_hover_text("Drag to change the width of the playlists, double-click to reset");
        if wide { ui.painter().line_segment([tree.right_top(), tree.right_bottom()], stroke(2.0, INK)); }
        if let Some(i) = click { self.tree_sel = i; self.in_tree = true; self.enter(); }

        let area = Rect::from_min_max(pos2(tree.right() + 1.0, full.top()), full.max);
        ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
            let top = Rect::from_min_size(area.min, vec2(area.width(), 32.0));
            ui.scope_builder(UiBuilder::new().max_rect(top.shrink2(vec2(8.0, 4.0))), |ui| ui.horizontal(|ui| {
                let name = branches.iter().find(|b| b.is_list() && b.id == self.open_list).map_or("Playlist", |b| &b.name);
                ui.label(RichText::new(name).font(bold(15.5)));
                ui.label(RichText::new(format!("{} {}", self.shown.len(), if self.shown.len() == 1 { "track" } else { "tracks" })).color(MUTED));
                let gone = self.rows.iter().filter(|r| self.files.gone(&r.path) == Some(Gone::Missing)).count();
                if gone > 0 { ui.label(RichText::new(if gone == 1 { "1 file missing".into() } else { format!("{gone} files missing") }).color(CUE)).on_hover_text("These tracks are marked with ! in the list.\nIs a USB stick or drive not connected? They come back by themselves once the files are there.\nMoved files: use rekordbox's Relocate, then open the playlist again."); }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let mut e = TextEdit::singleline(&mut self.search).id(Id::new("search")).hint_text("Search title or artist (Ctrl F)").desired_width(230.0).show(ui);
                    if std::mem::take(&mut self.find) {
                        e.response.request_focus();
                        // Typing replaces what was there.
                        e.state.cursor.set_char_range(Some(text::CCursorRange::two(text::CCursor::new(0), text::CCursor::new(self.search.chars().count()))));
                        e.state.store(ui.ctx(), e.response.id);
                    }
                    // Enter and the arrow lead into the list.
                    if e.response.has_focus() && ui.input(|i| i.key_pressed(Key::ArrowDown)) { e.response.surrender_focus(); }
                    if e.response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) || e.response.changed() { self.in_tree = false; }
                    if e.response.changed() {
                        self.sel = 0; self.filter();
                        if self.search.trim().eq_ignore_ascii_case("acid") { for d in self.shown_decks { self.surprise(ui.ctx(), d, Egg::Acid); } }
                    }
                    let l = &v.seen.look;
                    let theirs = (!l.title.is_empty()).then(|| if l.artist.is_empty() { l.title.clone() } else { format!("{}, {}", l.title, l.artist) });
                    for d in [self.shown_decks[1], self.shown_decks[0]] { if ui.add_enabled(!self.shown.is_empty(), Button::new(format!("Load {}", d + 1))).on_hover_text(format!("Load the selected track to deck {0}. Keys: SHIFT + {0}", d + 1)).clicked() { self.load(d); } }
                    if let Some(n) = self.node.preview.now() {
                        ui.add_space(10.0);
                        if ui.add(Button::new(RichText::new("Stop").color(Color32::BLACK)).fill(INK)).on_hover_text("Stop the preview").clicked() { self.node.preview.stop(); }
                        let g = short(ui, &format!("Preview: {}", n.title), text(14.5), INK, (ui.available_width() - 60.0).clamp(40.0, 300.0));
                        let (r, _) = ui.allocate_exact_size(vec2(g.size().x + 4.0, 20.0), Sense::hover());
                        ui.painter().galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, INK);
                    } else if let Some(t) = theirs {
                        ui.add_space(10.0);
                        let g = short(ui, &t, text(14.5), INK, (ui.available_width() - 110.0).min(360.0));
                        if g.size().x > 40.0 {
                            let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 86.0, 20.0), Sense::hover());
                            ui.painter().rect_filled(Rect::from_min_size(r.min + vec2(0.0, 2.0), vec2(4.0, 16.0)), 2.0, them());
                            label(ui, r.left_center() + vec2(10.0, 0.0), Align2::LEFT_CENTER, "Looking at", text(14.5), MUTED);
                            ui.painter().galley(pos2(r.left() + 78.0, r.center().y - g.size().y / 2.0), g, INK);
                            resp.on_hover_text("What the other DJ has selected in their browser");
                        }
                    }
                });
            }));
            let w = area.width();
            // Left edges: deck mark, preview, artwork, title, artist, BPM, key, time, and the number after the mark.
            let rh = 32.0;
            // What the crowd hears decides which keys fit: the master, or any loaded deck.
            let lead = pick(v.mix[LEADER].v, 8.0).min(DECKS - 1);
            let master_key = std::iter::once(lead).chain((0..DECKS).filter(|d| v.decks[*d].playing)).find_map(|d| v.tracks[d].as_ref().and_then(|t| Tone::read(&t.meta.key, v.decks[d].key as i32)));
            let x = self.set.cols.edges(w, rh - 2.0);
            let pw = x[2] - x[1] - 4.0;
            let head = Rect::from_min_size(pos2(area.left(), top.bottom()), vec2(w, 20.0));
            ui.painter().rect_filled(head, 0.0, Color32::from_rgb(0x26, 0x26, 0x26));
            for (i, name, c) in [(0, "#", Some(Column::List)), (1, "Preview", None), (3, "Track title", Some(Column::Title)), (4, "Artist", Some(Column::Artist)), (5, "BPM", Some(Column::Bpm)), (6, "Key", Some(Column::Key)), (7, "Time", Some(Column::Time))] {
                let r = Rect::from_min_max(pos2(area.left() + x[i] + if i == 0 { 22.0 } else { 0.0 }, head.top()), pos2(area.left() + x.get(i + 1).copied().unwrap_or(w), head.bottom()));
                let hov = c.map_or(false, |c| {
                    let resp = ui.interact(r, ui.id().with(name), Sense::click());
                    if resp.clicked() { self.sort = if self.sort.0 != c { (c, true) } else if self.sort.1 { (c, false) } else { (Column::List, true) }; self.filter(); }
                    resp.hovered()
                });
                let t = label(ui, r.left_center(), Align2::LEFT_CENTER, name, text(13.0), if hov { INK } else { MUTED });
                if c == Some(self.sort.0) { triangle(ui.painter(), pos2(t.right() + 9.0, head.center().y + if self.sort.1 { -3.0 } else { 3.0 }), 6.0, self.sort.1, INK); }
            }
            // Drag the lines between the headings to change the widths.
            for i in [2, 4, 5, 6, 7] {
                let line = pos2(area.left() + x[i] - 5.0, head.center().y);
                let resp = ui.interact(Rect::from_center_size(line, vec2(9.0, 20.0)), ui.id().with(("width", i)), Sense::click_and_drag()).on_hover_cursor(CursorIcon::ResizeHorizontal);
                let on = resp.hovered() || resp.dragged();
                ui.painter().line_segment([line - vec2(0.0, 7.0), line + vec2(0.0, 7.0)], stroke(if on { 2.0 } else { 1.0 }, if on { INK } else { Color32::from_gray(0x55) }));
                if resp.dragged() { self.set.cols.drag(i, resp.drag_delta().x, w, rh - 2.0); }
                if resp.double_clicked() { self.set.cols.reset(i); }
                if resp.drag_stopped() || resp.double_clicked() { self.set.save(); }
                resp.on_hover_text("Drag to change the width, double-click to reset");
            }
            let body = Rect::from_min_max(head.left_bottom(), area.max);
            let (mut load, mut listen) = (None, None);
            let playing = self.node.preview.now().map(|n| (n.id, self.node.preview.pos()));
            ui.scope_builder(UiBuilder::new().max_rect(body), |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let mut sa = ScrollArea::vertical().id_salt("rows").auto_shrink(false);
                if std::mem::take(&mut self.scroll_to) { sa = sa.vertical_scroll_offset(reveal(self.sel, self.shown.len(), rh, self.scrolled[1])); }
                let out = sa.show_rows(ui, rh, self.shown.len(), |ui, range| for i in range {
                    let row = self.rows[self.shown[i]].clone();
                    let (r, resp) = ui.allocate_exact_size(vec2(w, rh), Sense::click_and_drag());
                    self.rows_at.push((r, i));
                    let picked = self.picked.contains(&self.shown[i]);
                    if i != self.sel && !picked && master_key.zip(Tone::read(&row.key, 0)).map_or(false, |(a, b)| a.far(b) <= self.set.key_steps) { ui.painter().rect_filled(r, 0.0, Color32::from_rgb(0x14, 0x2C, 0x1A)); }
                    if i == self.sel || picked { ui.painter().rect_filled(r, 0.0, if self.in_tree { HOVER } else { SELECT }); } else if resp.hovered() { ui.painter().rect_filled(r, 0.0, RAISED); }
                    ui.painter().line_segment([r.left_bottom(), r.right_bottom()], stroke(1.0, Color32::from_rgb(0x26, 0x26, 0x26)));
                    let cy = r.center().y;
                    let at = |i: usize| r.left() + x[i];
                    self.thumb(&row);
                    let gone = self.files.gone(&row.path);
                    let (wave, art) = self.thumbs.ready(&row.id).map_or((vec![], None), |t| (t.wave.clone(), t.art.clone()));
                    let pr = Rect::from_min_size(pos2(at(1), r.top() + 2.0), vec2(pw, rh - 4.0));
                    ui.painter().rect_filled(pr, 0.0, WELL);
                    // Dimmed, so the cues stand out.
                    let low = Rect::from_min_max(pos2(pr.left(), pr.top() + 14.0), pr.max);
                    half_wave(&ui.painter_at(low), low, &wave, 0.0);
                    ui.painter().rect_filled(low, 0.0, Color32::from_black_alpha(105));
                    // Cue points on the preview; on a deck, as they are there now.
                    let deck = (0..DECKS).find(|d| v.tracks[*d].as_ref().and_then(|t| self.row_of.get(&t.id)) == Some(&row.id));
                    let live = deck.and_then(|d| Some((d, v.tracks[d].as_ref()?))).map(|(d, t)| {
                        let mut m: Vec<library::Mark> = v.hot[d].iter().enumerate().filter_map(|(i, h)| h.map(|h| library::Mark { slot: Some(i), start: h.start, rgb: h.rgb, name: t.meta.cue_name(i, &h).into() })).collect();
                        m.extend(v.memory[d].iter().map(|x| library::Mark { slot: None, start: x.start, rgb: [255, 59, 48], name: x.name.clone() }));
                        m.sort_by(|a, b| a.start.total_cmp(&b.start));
                        m
                    });
                    if let Some(m) = Some(live.unwrap_or_else(|| self.home.marks(&row))).filter(|m| !m.is_empty() && row.length > 0) {
                        let p = ui.painter_at(pr);
                        let at = |c: &library::Mark| pr.left() + (c.start / row.length as f64).clamp(0.0, 1.0) as f32 * (pr.width() - 2.0) + 1.0;
                        for c in m.iter().filter(|c| c.slot.is_none()) { triangle(&p, pos2(at(c), low.top() + 6.0), 6.0, false, MEMORY); }
                        let hot: Vec<&library::Mark> = m.iter().filter(|c| c.slot.is_some()).collect();
                        for (n, c) in hot.iter().enumerate() {
                            let col = Color32::from_rgb(c.rgb[0], c.rgb[1], c.rgb[2]);
                            p.rect_filled(Rect::from_min_max(pos2(at(c) - 1.0, pr.top()), pos2(at(c) + 1.0, pr.bottom())), 0.0, col);
                            // The name takes the room up to the next cue.
                            let left = at(c).min(pr.right() - 13.0) - 1.0;
                            let end = hot.get(n + 1).map_or(pr.right(), |c| at(c) - 2.0).max(left + 6.0).min(pr.right());
                            let q = p.with_clip_rect(Rect::from_min_max(pos2(left, pr.top()), pos2(end, pr.bottom())).intersect(p.clip_rect()));
                            let name = format!("{} {}", (b'A' + c.slot.unwrap_or(0) as u8) as char, c.name);
                            let g = cue_label(ui, name.trim_end(), ink_on(col), end - left - 5.0);
                            q.rect_filled(Rect::from_min_size(pos2(left, pr.top()), vec2(g.size().x + 6.0, 14.0)), 0.0, col);
                            q.galley(pos2(left + 3.0, pr.top() + 7.0 - g.size().y / 2.0), g, ink_on(col));
                        }
                        if ui.rect_contains_pointer(pr) {
                            let list = m.iter().map(|c| format!("{}  {:02}:{:02}  {}", c.slot.map_or("Memory".into(), |i| ((b'A' + i as u8) as char).to_string()), (c.start.max(0.0) / 60.0) as u32, (c.start.max(0.0) % 60.0) as u32, c.name)).collect::<Vec<_>>().join("\n");
                            resp.clone().on_hover_text_at_pointer(list);
                        }
                    }
                    // Preview: click where you want to listen; the button plays from the start or stops.
                    if gone.is_none() {
                        let pre = ui.interact(pr, ui.id().with(("listen", &row.id)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                        let here = playing.as_ref().filter(|p| p.0 == row.id).map(|p| p.1);
                        let len = row.length.max(1) as f64;
                        let x_of = |t: f64| pr.left() + (t / len).clamp(0.0, 1.0) as f32 * pr.width();
                        if let Some(t) = here {
                            let x = x_of(t);
                            ui.painter().rect_filled(Rect::from_min_max(pr.min, pos2(x, pr.bottom())), 0.0, Color32::from_white_alpha(38));
                            ui.painter().rect_filled(Rect::from_center_size(pos2(x, pr.center().y), vec2(3.0, pr.height())), 0.0, INK);
                        }
                        let b = Rect::from_min_size(pos2(pr.left(), pr.top()), vec2(20.0, pr.height()));
                        let mouse = pre.hover_pos();
                        if here.is_some() || mouse.is_some() {
                            let on_b = mouse.map_or(false, |m| b.contains(m));
                            if let Some(m) = mouse.filter(|_| !on_b) { ui.painter().rect_filled(Rect::from_center_size(pos2(m.x, pr.center().y), vec2(1.0, pr.height())), 0.0, INK); }
                            ui.painter().rect_filled(b, 0.0, if on_b { INK } else { Color32::from_rgb(0x30, 0x30, 0x30) });
                            let c = if on_b { Color32::BLACK } else { INK };
                            if here.is_some() { ui.painter().rect_filled(Rect::from_center_size(b.center(), vec2(9.0, 9.0)), 0.0, c); }
                            else { let m = b.center(); ui.painter().add(Shape::convex_polygon(vec![m + vec2(-4.0, -6.0), m + vec2(6.0, 0.0), m + vec2(-4.0, 6.0)], c, Stroke::NONE)); }
                            if pre.clicked() { listen = Some((i, row.clone(), if on_b { here.is_none().then_some(0.0) } else { mouse.map(|m| ((m.x - pr.left()) / pr.width()) as f64 * len) })); }
                        }
                    }
                    self.art(ui, Rect::from_min_size(pos2(at(2), r.top() + 1.0), Vec2::splat(rh - 2.0)), art.as_ref());
                    if let Some(g) = gone {
                        // Dimmed, with the same sign as in rekordbox.
                        ui.painter().rect_filled(Rect::from_min_max(pos2(at(1), r.top()), pos2(at(3) - 4.0, r.bottom() - 1.0)), 0.0, Color32::from_black_alpha(150));
                        let c = pos2(at(2) + (rh - 2.0) / 2.0, cy);
                        ui.painter().circle_filled(c, 9.0, if g == Gone::Missing { CUE } else { MUTED });
                        label(ui, c, Align2::CENTER_CENTER, "!", bold(15.0), Color32::BLACK);
                        if ui.rect_contains_pointer(r) && !ui.rect_contains_pointer(pr) {
                            resp.clone().on_hover_text_at_pointer(match g { Gone::Missing => format!("File missing\n{}", if row.path.is_empty() { "No file is known for this track." } else { &row.path }), Gone::Streaming => "From a streaming service. SpectreDeck can only play files on this computer.".into() });
                        }
                    }
                    let (ink, muted) = if gone.is_some() { (Color32::from_gray(0x80), Color32::from_gray(0x66)) } else { (INK, MUTED) };
                    label(ui, pos2(at(1) - 8.0, cy), Align2::RIGHT_CENTER, self.shown[i] + 1, text(14.0), MUTED);
                    if let Some(d) = deck {
                        let b = Rect::from_center_size(pos2(at(0) + 8.0, cy), vec2(15.0, 17.0));
                        ui.painter().rect_filled(b, 1.0, if v.decks[d].playing { PLAY } else { MUTED });
                        label(ui, b.center(), Align2::CENTER_CENTER, d + 1, bold(13.0), Color32::BLACK);
                    }
                    // Only where another program could show something else.
                    let sign = self.home.src().filter(|_| !row.is_file()).and_then(|s| Some((parts::edited(&row.path)?, s.name())));
                    let room = match sign { Some((what, lib)) if x[4] - x[3] > 130.0 => parts::edited_sign(ui, pos2(at(4) - 10.0, cy), what, lib) - at(3) - 8.0, _ => x[4] - x[3] - 12.0 };
                    cell(ui, at(3), cy, room, &row.title, text(15.0), ink);
                    cell(ui, at(4), cy, x[5] - x[4] - 12.0, &row.artist, text(15.0), muted);
                    let bpm = tempo(&row);
                    if bpm > 0.0 { label(ui, pos2(at(5), cy), Align2::LEFT_CENTER, format!("{bpm:.2}"), text(15.0), ink); }
                    let name = keys::text(&row.key, self.set.keys, 0);
                    match master_key.zip(Tone::read(&row.key, 0)).map(|(a, b)| a.far(b)).filter(|n| *n <= self.set.key_steps) {
                        Some(n) => {
                            // The closer, the stronger: solid for the same key.
                            let c = Color32::from_rgb(0x4C, 0xE0, 0x6A);
                            let g = ui.painter().layout_no_wrap(name, bold(15.0), if n == 0 { Color32::BLACK } else { INK });
                            let b = Rect::from_min_size(pos2(at(6) - 6.0, cy - 10.0), vec2(g.size().x + 12.0, 20.0));
                            ui.painter().rect_filled(b, 4.0, c.gamma_multiply(match n { 0 => 1.0, 1 => 0.55, 2 => 0.32, _ => 0.2 }));
                            ui.painter().galley(pos2(at(6), cy - g.size().y / 2.0), g, INK);
                        }
                        None => { label(ui, pos2(at(6), cy), Align2::LEFT_CENTER, name, text(15.0), if master_key.is_some() && self.set.key_steps >= 0 { Color32::from_gray(0x92) } else { Color32::from_rgb(0x7F, 0xD6, 0x8A) }); }
                    }
                    label(ui, pos2(at(7), cy), Align2::LEFT_CENTER, format!("{:02}:{:02}", row.length / 60, row.length % 60), text(15.0), MUTED);
                    if resp.clicked() { self.pick(i, ui.input(|i| i.modifiers)); }
                    if resp.secondary_clicked() && !picked { self.pick(i, Modifiers::NONE); }
                    if resp.drag_started_by(PointerButton::Primary) { if !picked { self.pick(i, Modifiers::NONE); } (self.sel, self.in_tree) = (i, false); self.drag = Some(Drag::Tracks(self.chosen())); }
                    resp.context_menu(|ui| self.row_menu(ui, v, &row));
                    if resp.double_clicked() { load = Some(i); }
                });
                self.scrolled[1] = (out.state.offset.y, out.inner_rect.height());
                if self.shown.is_empty() { label(ui, body.center_top() + vec2(0.0, 24.0), Align2::CENTER_CENTER, if !self.search.is_empty() { "No track matches that search." } else if self.own_list().is_some() { "This playlist is empty. Drag tracks onto its name in the tree, or right-click a track." } else if self.open_list.as_ref().map_or(false, |l| l.starts_with("own:")) { "No track fits the rules. Double-click the list in the tree to change them." } else { "This playlist is empty." }, text(14.5), MUTED); }
            });
            if let Some((i, row, from)) = listen {
                (self.sel, self.in_tree) = (i, false);
                match from { Some(t) => self.preview(&row, t), None => self.node.preview.stop() }
            }
            if let Some(i) = load { self.sel = i; let d = self.free_deck(v); self.load(d); }
        });
    }
}
