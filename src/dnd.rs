//! Dragging with the mouse: files onto folders, tabs, drives, path parts, buttons, the other panel and other programs,
//! marking with a rubber band or the right button, and folder tabs and toolbar buttons to another place.
use super::{
    copydlg, egui, more, pos2, text, tr, vec2, App, Ask, Cmd, Dlg, Key, Panel, Path, PathBuf, Rect, Stroke, StrokeKind,
};
use crate::cmds::X;
use crate::osdrag::Out;
use crate::raw::{At, Raw};
use egui::{Align2, Pos2};
use std::cell::RefCell;
use std::sync::atomic::Ordering::Relaxed;

/// What hangs on the mouse.
pub enum Drag {
    /// the marked files of a side; with the right button the drop asks what to do
    Files { side: usize, right: bool },
    /// files of a side beyond the edge of the window; the window system leads them once it has `started`
    Out { side: usize, started: bool },
    /// Escape ended a drag: nothing begins again before the button is up
    Off,
    /// a rubber band over a side's list: where it began, and what was marked before
    Band(usize, Pos2, Vec<bool>),
    /// the right button marks the rows it passes: the first row, and what was marked before
    Rows { side: usize, from: usize, base: Vec<bool> },
    /// a folder tab: side and place
    Tab(usize, usize),
    /// a toolbar button: bar and place
    Btn(usize, usize),
}

/// A place outside the lists that takes what is dropped on it.
#[derive(Clone, Debug, PartialEq)]
pub enum Zone {
    Dir(PathBuf),
    Drive(PathBuf),
    Tab(usize, usize),
    /// bar and place; the place behind the last button is the free room of the bar
    Btn(usize, usize),
}

thread_local! {
    /// The zones of this frame, in the order they are drawn: the last one lies on top.
    static ZONES: RefCell<Vec<(Rect, Zone)>> = const { RefCell::new(Vec::new()) };
}

/// Announces a place for this frame.
pub fn zone(r: Rect, z: Zone) {
    ZONES.with_borrow_mut(|v| v.push((r, z)));
}

/// The parts of a path line, each with the folder it stands for.
pub fn path_zones(p: &egui::Painter, bar: Rect, dir: &Path) {
    let x0 = bar.left() + 14.0;
    let mut from = x0;
    let mut chain: Vec<&Path> = dir.ancestors().collect();
    chain.reverse();
    for a in chain {
        let w = p.layout_no_wrap(a.display().to_string(), more::font(), more::pal().ink).size().x;
        zone(Rect::from_min_max(pos2(from, bar.top()), pos2(x0 + w, bar.bottom())), Zone::Dir(a.to_path_buf()));
        from = x0 + w;
    }
}

/// Where files would land.
enum Drop {
    /// the F8 button
    Delete,
    /// the folder the other panel shows
    Other,
    /// another folder, archive or server, as a panel that shows it
    Into(Box<Panel>),
    Btn(usize, usize),
}

/// The mouse as this module reads it once a frame.
struct Mouse {
    origin: Option<Pos2>,
    pos: Option<Pos2>,
    left: bool,
    right: bool,
    moving: bool,
    m: egui::Modifiers,
}

fn mouse(ctx: &egui::Context) -> Mouse {
    ctx.input(|i| {
        let (origin, pos) = (i.pointer.press_origin(), i.pointer.latest_pos());
        Mouse {
            origin,
            pos,
            left: i.pointer.primary_down(),
            right: i.pointer.secondary_down(),
            // a long press alone moves nothing
            moving: i.pointer.is_decidedly_dragging() && origin.zip(pos).is_some_and(|(a, b)| a.distance(b) > 6.0),
            m: i.modifiers,
        }
    })
}

/// What a drop does: copy, with Shift move, with Ctrl+Shift a link.
fn action(m: egui::Modifiers) -> Cmd {
    match (m.shift, m.ctrl || m.command) {
        (true, true) => Cmd::X(X::Shortcut),
        (true, false) => Cmd::Move,
        _ => Cmd::Copy,
    }
}

impl App {
    /// Before the keys: Escape ends what the mouse drags and does nothing else then.
    pub fn drag_escape(&mut self, ctx: &egui::Context) {
        let Some(drag) = &self.x.drag else { return };
        let mine = |e: &egui::Event| matches!(e, egui::Event::Key { key: Key::Escape, .. });
        if !ctx.input(|i| i.key_pressed(Key::Escape)) {
            return;
        }
        ctx.input_mut(|i| i.events.retain(|e| !mine(e)));
        match (drag, &self.x.osdrag, &self.x.out) {
            (Drag::Out { started: true, .. }, Some(s), Some(o)) => s.cancel(&o.flight),
            _ => self.x.drag = Some(Drag::Off),
        }
    }

    /// Once a frame, after the window is drawn: starts, shows and ends what the mouse drags.
    /// ponytail: the rubber band does not scroll the list; the right button and files at the edge do
    pub fn drag_frame(&mut self, ctx: &egui::Context) {
        let zones = ZONES.take();
        let m = mouse(ctx);
        let free = self.idle(ctx) && self.rename.is_none();
        self.out_frame(&m, free, &zones, ctx);
        let Some(drag) = self.x.drag.take() else {
            if m.moving && free && !super::views::bar_held() {
                self.drag_start(&m, &zones);
            }
            return;
        };
        match drag {
            Drag::Out { side, started } => return self.drag_outside(side, started, &m, &zones, ctx),
            Drag::Off => {
                self.x.drag = (m.left || m.right).then_some(Drag::Off);
                return;
            }
            Drag::Files { side, right: false } if m.left && free && self.leaves(side, m.pos, ctx) => {
                // this frame takes the label off the window before the window system takes over
                self.x.drag = Some(Drag::Out { side, started: false });
                return ctx.request_repaint();
            }
            _ => {}
        }
        let (Some(q), true) = (m.pos, free) else { return };
        match drag {
            Drag::Files { side, right } => self.drag_files(side, right, q, &m, &zones, ctx),
            Drag::Band(side, from, base) if m.left => self.drag_band(side, from, base, q, ctx),
            Drag::Rows { side, from, base } if m.right => self.drag_rows(side, from, base, q, ctx),
            Drag::Tab(..) | Drag::Btn(..) => self.drag_piece(drag, q, m.left, &zones, ctx),
            _ => {}
        }
    }

    /// Starts a drag where the mouse was pressed: a tab, a button, the files of a row, or the marking beside them.
    fn drag_start(&mut self, m: &Mouse, zones: &[(Rect, Zone)]) {
        let Some(o) = m.origin else { return };
        match zones.iter().rev().find(|z| m.left && z.0.contains(o)).map(|z| &z.1) {
            Some(Zone::Tab(i, k)) => {
                self.x.drag = Some(Drag::Tab(*i, *k));
                return;
            }
            Some(Zone::Btn(k, n)) if *n < self.bars[*k].len() => {
                self.x.drag = Some(Drag::Btn(*k, *n));
                return;
            }
            _ => {}
        }
        let Some(side) = (0..2).find(|i| self.x.rects[*i].is_some_and(|r| r.contains(o))) else { return };
        if self.panels[side].tree.is_none() && self.quick != Some(side) {
            self.x.drag = self.list_drag(side, o, m);
            if self.x.drag.is_some() {
                self.active = side;
            }
        }
    }

    /// What a drag that begins at `o` in the list of `side` carries.
    fn list_drag(&mut self, side: usize, o: Pos2, m: &Mouse) -> Option<Drag> {
        let (top, rows) = &self.x.rows[side];
        let at = rows.iter().position(|r| r.0.contains(o));
        let rmb = self.opts.rmb;
        // with the right button marking, a row is taken anywhere; else by its icon or name, and the space beside
        // it is the rubber band's
        let grab = at.is_some_and(|k| rmb || m.right || o.x <= rows[k].1);
        let row = at.map(|k| top + k);
        let pan = &mut self.panels[side];
        let base = || pan.entries.iter().map(|e| e.selected).collect::<Vec<_>>();
        if m.right && rmb {
            return row.filter(|n| *n < pan.entries.len()).map(|from| Drag::Rows { side, from, base: base() });
        }
        match row.filter(|n| grab && pan.entries.get(*n).is_some_and(|e| e.name != "..")) {
            Some(n) => {
                // a row that is not marked goes alone
                if !pan.entries[n].selected {
                    pan.entries.iter_mut().for_each(|e| e.selected = false);
                    pan.cursor = n;
                }
                Some(Drag::Files { side, right: m.right })
            }
            None if m.left && !rmb && !grab && self.set.on("operation.gummiband_markierung") => {
                Some(Drag::Band(side, o, base()))
            }
            None => None,
        }
    }

    /// Files on the mouse: while the button is down the target is shown, then they are dropped.
    fn drag_files(
        &mut self,
        side: usize,
        right: bool,
        q: Pos2,
        m: &Mouse,
        zones: &[(Rect, Zone)],
        ctx: &egui::Context,
    ) {
        let to = self.drop_at(side, q, zones);
        if if right { m.right } else { m.left } {
            self.drag_hover(side, to.as_ref(), action(m.m), q, ctx);
            for i in 0..2 {
                self.edge_scroll(i, q, ctx);
            }
            self.x.drag = Some(Drag::Files { side, right });
            return;
        }
        let Some(to) = to else { return };
        self.active = side;
        if right && !matches!(to, Drop::Delete | Drop::Btn(..)) {
            self.drop_ask(side, to, ctx.clone());
        } else {
            self.drop_files(side, to, action(m.m), ctx);
        }
    }

    /// Whether files of `side` at `at` are beyond the edge and can go on to other programs.
    // ponytail: files in archives and on servers stay inside. Other programs read what is dropped on them when they
    // like and never say when they are done, so files unpacked for them could not be cleared away safely.
    fn leaves(&self, side: usize, at: Option<Pos2>, ctx: &egui::Context) -> bool {
        let p = &self.panels[side];
        self.x.osdrag.is_some()
            && p.zip.is_none()
            && p.remote.is_none()
            && !at.is_some_and(|q| ctx.content_rect().contains(q))
    }

    /// The files a drag from `side` carries.
    fn carried(&self, side: usize) -> Vec<PathBuf> {
        let p = &self.panels[side];
        p.targets().iter().map(|t| p.dir.at(t)).collect()
    }

    /// The left button holds files that crossed the edge: other programs may take them, or this window again.
    fn drag_outside(&mut self, side: usize, started: bool, m: &Mouse, zones: &[(Rect, Zone)], ctx: &egui::Context) {
        if !m.left {
            return;
        }
        if !started {
            let paths = self.carried(side);
            let flight = self.x.osdrag.as_ref().and_then(|s| s.start(&paths, ctx));
            self.x.out = flight.map(|flight| Out { side, paths, flight, back: false });
        }
        // it stays until the button is up, so that no other drag begins under it
        self.x.drag = Some(Drag::Out { side, started: true });
        let Some(o) = &self.x.out else { return };
        match m.pos.filter(|q| ctx.content_rect().contains(*q)) {
            Some(q) => self.drag_hover(side, self.drop_at(side, q, zones).as_ref(), action(m.m), q, ctx),
            None if o.flight.over.load(Relaxed) => ctx.set_cursor_icon(egui::CursorIcon::Grabbing),
            None => ctx.set_cursor_icon(egui::CursorIcon::NoDrop),
        }
    }

    /// Files that left the window: when another program had them the panels look again, and when they were let go
    /// over this window they are dropped as if they had never left.
    fn out_frame(&mut self, m: &Mouse, free: bool, zones: &[(Rect, Zone)], ctx: &egui::Context) {
        let Some(o) = &mut self.x.out else { return };
        let (side, done) = (o.side, o.flight.done.swap(false, Relaxed));
        let back = !m.left && std::mem::take(&mut o.back);
        let mut keys = m.m;
        keys.shift |= o.flight.shift.load(Relaxed);
        if done && free {
            self.reload_keep();
        }
        let same = || self.x.out.as_ref().is_some_and(|o| o.paths == self.carried(side));
        let to = m.pos.filter(|_| back && free && same()).and_then(|q| self.drop_at(side, q, zones));
        if let Some(to) = to {
            self.active = side;
            self.drop_files(side, to, action(keys), ctx);
        }
    }

    /// What lies under the mouse for the files of `side`; None = nothing that takes them.
    fn drop_at(&self, side: usize, q: Pos2, zones: &[(Rect, Zone)]) -> Option<Drop> {
        if self.x.f8.is_some_and(|r| r.contains(q)) {
            return Some(Drop::Delete);
        }
        let into = |p: Panel| {
            let from = &self.panels[side];
            let same = p.dir == from.dir && p.zip == from.zip && p.remote == from.remote;
            (!same).then(|| Drop::Into(Box::new(p)))
        };
        let folder = |dir: PathBuf| into(Panel { list: self.panels[side].list.clone(), ..Panel::unloaded(dir) });
        match zones.iter().rev().find(|z| z.0.contains(q)).map(|z| z.1.clone()) {
            Some(Zone::Dir(d)) => return folder(d),
            Some(Zone::Drive(d)) => return folder(self.drive_dir(&d)),
            Some(Zone::Tab(i, k)) => return into(self.tab_panel(i, k).clone()),
            // a button that goes to a folder takes files for that folder
            Some(Zone::Btn(k, n)) => {
                return match self.bars[k].get(n).and_then(super::bars::Btn::folder) {
                    Some(d) => folder(d),
                    None => Some(Drop::Btn(k, n)),
                };
            }
            None => {}
        }
        let i = (0..2).find(|i| self.x.rects[*i].is_some_and(|r| r.contains(q)))?;
        self.row_folder(side, i, q).and_then(into).or_else(|| (i != side).then_some(Drop::Other))
    }

    /// The folder of the row under the mouse on side `i`; none of the carried ones.
    fn row_folder(&self, side: usize, i: usize, q: Pos2) -> Option<Panel> {
        let pan = &self.panels[i];
        if pan.tree.is_some() || self.quick == Some(i) || pan.branch {
            return None;
        }
        let (top, rows) = &self.x.rows[i];
        let n = top + rows.iter().position(|r| r.0.contains(q))?;
        let e = pan.entries.get(n).filter(|e| e.is_dir)?;
        if i == side && (e.selected || pan.targets().contains(&e.name)) {
            return None;
        }
        let mut p = Panel { list: pan.list.clone(), ..Panel::unloaded(pan.dir.clone()) };
        (p.zip, p.remote) = (pan.zip.clone(), pan.remote.clone());
        match (&mut p.zip, &mut p.remote, e.name == "..") {
            (None, None, true) => p.dir = pan.dir.parent()?.to_path_buf(),
            (None, None, false) => p.dir.push(&e.name),
            (_, _, true) => return None,
            (Some((_, inner)), ..) => *inner += &format!("{}/", e.name),
            (None, Some((_, at)), _) => *at = format!("{}/{}", at.trim_end_matches('/'), e.name),
        }
        Some(p)
    }

    /// The files are carried: the cursor shows whether they can land, and what would happen stands beside it.
    fn drag_hover(&self, side: usize, to: Option<&Drop>, c: Cmd, q: Pos2, ctx: &egui::Context) {
        let n = self.panels[side].entries.iter().filter(|e| e.selected).count().max(1);
        let (de, other) = (self.de, &self.panels[1 - side]);
        let what = match (to, c) {
            (Some(Drop::Delete), _) => tr(de, "löschen", "delete").to_string(),
            (Some(Drop::Btn(k, b)), _) => {
                self.bars[*k].get(*b).map_or(tr(de, "neuer Knopf", "new button").into(), |b| b.tip(de))
            }
            (to, c) => {
                let verb = match c {
                    Cmd::Move => tr(de, "verschieben", "move"),
                    Cmd::X(_) => tr(de, "verknüpfen", "link"),
                    _ => tr(de, "kopieren", "copy"),
                };
                match to {
                    Some(Drop::Into(p)) => format!("{verb} → {}", p.shown()),
                    Some(_) => format!("{verb} → {}", other.shown()),
                    None => verb.into(),
                }
            }
        };
        ctx.set_cursor_icon(if to.is_some() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::NoDrop });
        paint_label(ctx, q, &format!("{n} × {what}"));
    }

    /// After a drag with the right button: what shall happen to the files?
    fn drop_ask(&mut self, side: usize, to: Drop, ctx: egui::Context) {
        let de = self.de;
        let options = [("Hierher kopieren", "Copy here"), ("Hierher verschieben", "Move here"), ("Verknüpfen", "Link")];
        let options = options.map(|o| tr(de, o.0, o.1).to_string()).to_vec();
        self.choose(tr(de, "Ablegen", "Drop"), options, move |app, n| {
            let c = [Cmd::Copy, Cmd::Move, Cmd::X(X::Shortcut)][n];
            app.drop_files(side, to, c, &ctx);
        });
    }

    /// The files are dropped: copied, moved or linked into a folder, deleted on F8, given to a button.
    fn drop_files(&mut self, side: usize, to: Drop, c: Cmd, ctx: &egui::Context) {
        let ask = self.set.on("diverses.drag_drop_kopieren");
        match to {
            Drop::Delete => self.drop_run(Cmd::Delete, self.set.on("diverses.drag_drop_auf"), ctx),
            Drop::Other => self.drop_run(c, ask, ctx),
            Drop::Btn(k, n) => self.drop_on_button(side, k, n),
            // F5, F6 and links go to the other panel: for this moment it is the folder under the mouse
            Drop::Into(p) => {
                let kept = std::mem::replace(&mut self.panels[1 - side], *p);
                self.drop_run(c, ask, ctx);
                self.panels[1 - side] = kept;
            }
        }
    }

    /// A command the mouse asked for by dropping; without `ask` its question is answered at once.
    fn drop_run(&mut self, c: Cmd, ask: bool, ctx: &egui::Context) {
        self.run(c, ctx);
        if ask {
            return;
        }
        match std::mem::replace(&mut self.dlg, Dlg::None) {
            Dlg::Input { ask: a @ Ask::Copy, text, .. } => self.input_done(a, text),
            Dlg::Tool(t) => copydlg::quick(self, t),
            other => self.dlg = other,
        }
    }

    /// Files on button `n` of bar `k`: a program starts with them, a command runs on them (they are the marked
    /// ones); on the free room of the bar the first file becomes a button of its own.
    fn drop_on_button(&mut self, side: usize, k: usize, n: usize) {
        let pan = &self.panels[side];
        if pan.zip.is_some() || pan.remote.is_some() {
            return;
        }
        let paths = self.carried(side);
        let Some(b) = self.bars[k].get(n).filter(|b| !b.gap()).cloned() else {
            if let Some(p) = paths.first() {
                self.bars[k].insert(n, super::bars::Btn::for_path(p));
                self.bar_save(k);
            }
            return;
        };
        if b.takes_names() {
            return self.bar_run(k, &b);
        }
        let names: Result<Vec<String>, String> =
            paths.iter().map(|p| self.shell_text(&p.text()).map(|t| format!("\"{t}\""))).collect();
        match names {
            Ok(v) => self.bar_start(&b, &format!("{} {}", b.par.trim(), v.join(" "))),
            Err(e) => self.error(e),
        }
    }

    /// The rubber band from `from` to `q` marks the rows it touches; the rows marked before it stay marked.
    fn drag_band(&mut self, side: usize, from: Pos2, base: Vec<bool>, q: Pos2, ctx: &egui::Context) {
        let band = Rect::from_two_pos(from, q);
        let (top, rows) = &self.x.rows[side];
        for (k, r) in rows.iter().enumerate() {
            if let Some(e) = self.panels[side].entries.get_mut(top + k).filter(|e| e.name != "..") {
                e.selected = base.get(top + k).copied().unwrap_or(false) || band.intersects(r.0);
            }
        }
        let p = layer(ctx);
        let clip = self.x.rects[side].unwrap_or(band);
        p.with_clip_rect(clip).rect_stroke(band, 0.0, Stroke::new(1.0, more::pal().ink), StrokeKind::Inside);
        self.x.drag = Some(Drag::Band(side, from, base));
    }

    /// The right button passes over rows: all from the first one to the mouse turn into what the first one was not.
    fn drag_rows(&mut self, side: usize, from: usize, base: Vec<bool>, q: Pos2, ctx: &egui::Context) {
        self.edge_scroll(side, q, ctx);
        let (top, rows) = &self.x.rows[side];
        let pan = &mut self.panels[side];
        if let Some(n) = rows.iter().position(|r| r.0.contains(q)).map(|k| top + k).filter(|n| *n < pan.entries.len()) {
            pan.cursor = n;
            let on = !base.get(from).copied().unwrap_or(false);
            let span = from.min(n)..=from.max(n);
            for (k, e) in pan.entries.iter_mut().enumerate().filter(|(_, e)| e.name != "..") {
                e.selected = if span.contains(&k) { on } else { base.get(k).copied().unwrap_or(false) };
            }
        }
        self.x.drag = Some(Drag::Rows { side, from, base });
    }

    /// The list of side `i` moves on while the mouse holds something at its upper or lower edge.
    fn edge_scroll(&mut self, i: usize, q: Pos2, ctx: &egui::Context) {
        let Some(r) = self.x.rects[i].filter(|r| r.contains(q)) else { return };
        let d = isize::from(q.y > r.bottom() - 12.0) - isize::from(q.y < r.top() + 12.0);
        if d == 0 {
            return;
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(60));
        let (now, dt) = ctx.input(|i| (i.time, f64::from(i.unstable_dt)));
        let tick = |t: f64| (t * 15.0) as i64;
        if tick(now) != tick(now - dt) {
            let pan = &mut self.panels[i];
            let last = pan.entries.len().saturating_sub(self.x.rows[i].1.len());
            pan.top = pan.top.saturating_add_signed(d).min(last);
        }
    }

    /// A tab or a button on the mouse: a line shows its new place, and letting go puts it there.
    fn drag_piece(&mut self, drag: Drag, q: Pos2, down: bool, zones: &[(Rect, Zone)], ctx: &egui::Context) {
        let over = zones.iter().rev().find(|z| z.0.contains(q));
        let side = (0..2).find(|i| self.x.rects[*i].is_some_and(|r| r.contains(q)));
        let to = match (&drag, over.map(|z| &z.1), side) {
            (Drag::Tab(..), Some(Zone::Tab(j, at)), _) => Some((*j, *at)),
            // anywhere on the other panel: behind its last tab
            (Drag::Tab(i, _), _, Some(j)) if *i != j => Some((j, self.tabs[j].len().max(1))),
            (Drag::Btn(..), Some(Zone::Btn(j, at)), _) => Some((*j, *at)),
            _ => None,
        };
        if down {
            ctx.set_cursor_icon(if to.is_some() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::NoDrop });
            if let Some((r, _)) = over.filter(|_| to.is_some()) {
                layer(ctx).rect_stroke(*r, 0.0, Stroke::new(2.0, more::pal().hot_edge), StrokeKind::Inside);
            }
            self.x.drag = Some(drag);
            return;
        }
        match (drag, to) {
            (Drag::Tab(i, k), Some(to)) if (i, k) != to => self.tab_move((i, k), to),
            (Drag::Btn(i, k), Some((j, at))) if (i, k) != (j, at) => {
                let b = self.bars[i].remove(k);
                let at = at.min(self.bars[j].len());
                self.bars[j].insert(at, b);
                self.bar_save(i);
                if j != i {
                    self.bar_save(j);
                }
            }
            _ => {}
        }
    }

    /// Moves tab `k` of side `i` to place `at` of side `j`. The last tab of a side stays and is copied.
    pub fn tab_move(&mut self, (i, k): (usize, usize), (j, at): (usize, usize)) {
        // for the move every tab lies in its slot; the open one comes out again at the end
        self.tabs_park();
        if k >= self.tabs[i].len() {
            return self.tabs_open_slot();
        }
        let open = self.tab[i];
        let t = if i != j && self.tabs[i].len() == 1 {
            self.tabs[i][k].clone()
        } else {
            let t = self.tabs[i].remove(k);
            self.tab[i] = (open - usize::from(k < open)).min(self.tabs[i].len().saturating_sub(1));
            t
        };
        let at = at.min(self.tabs[j].len());
        self.tabs[j].insert(at, t);
        if i == j && k != open {
            // the open tab stays the open one
            self.tab[i] += usize::from(at <= self.tab[i]);
        } else {
            self.tab[j] = at;
        }
        self.x.last_tab = self.tab;
        self.active = j;
        self.tabs_open_slot();
        self.reload();
        self.save_conf();
    }

    /// Puts the open tabs of both sides into their slots.
    fn tabs_park(&mut self) {
        for s in 0..2 {
            if self.tabs[s].is_empty() {
                self.tabs[s].push(Panel::default());
                self.tab[s] = 0;
            }
            std::mem::swap(&mut self.panels[s], &mut self.tabs[s][self.tab[s]]);
        }
    }

    /// Takes the open tabs out of their slots again; a single tab needs no list.
    fn tabs_open_slot(&mut self) {
        for s in 0..2 {
            std::mem::swap(&mut self.panels[s], &mut self.tabs[s][self.tab[s]]);
            if self.tabs[s].len() == 1 {
                self.tabs[s].clear();
            }
        }
    }
}

fn layer(ctx: &egui::Context) -> egui::Painter {
    ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("drag")))
}

/// The label that follows the cursor while files are carried.
fn paint_label(ctx: &egui::Context, at: Pos2, label: &str) {
    let p = layer(ctx);
    let w = p.layout_no_wrap(label.to_string(), more::font(), more::pal().ink).size().x;
    let b = Rect::from_min_size(at + vec2(14.0, 16.0), vec2(w + 10.0, 18.0));
    p.rect(b, 2.0, more::pal().paper, Stroke::new(1.0, more::pal().edge), StrokeKind::Inside);
    text(&p, b.left() + 5.0, b.center().y - 1.0, Align2::LEFT_CENTER, label, more::pal().ink);
}
