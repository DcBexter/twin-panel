//! The movable line between the two panels, and the folder trees that can stand beside them.
use super::{
    ctl, egui, more, pos2, text, tr, vec2, views, Align2, App, Key, Pos2, Rect, Sense, Stroke, StrokeKind, Tree,
};
use rust_bausteine::look;
use std::path::PathBuf;

/// What the line's menu offers: the first panel's share in percent.
pub const SHARES: [u8; 8] = [20, 30, 40, 50, 60, 70, 80, 100];
/// A panel smaller than this is left out.
const MIN_PANEL: f32 = 40.0;

/// The first panel's share for a pointer at `at` between `from` and `to`, in whole percent.
pub fn share(at: f32, from: f32, to: f32) -> f32 {
    if to <= from {
        return 50.0;
    }
    ((at - from) / (to - from) * 100.0).round().clamp(0.0, 100.0)
}

/// Where the two panels, the line between them and the trees go; `from` and `to` span the line's share.
struct PaneLayout {
    first: Rect,
    second: Rect,
    line: Rect,
    strip: f32,
    from: f32,
    to: f32,
    trees: [Option<Rect>; 2],
}

/// A tree beside the panels with the folder it shows.
type TreeSlot = Option<(Tree, PathBuf)>;

/// Makes the tree in `slot` show folder `d`: the cursor moves to it when the tree has it, else the tree is made anew.
fn tree_follow(slot: &mut TreeSlot, d: PathBuf, hidden: bool) {
    let at = slot.as_ref().and_then(|t| t.0.rows.iter().position(|row| row.0 == d));
    match (slot.as_mut(), at) {
        (Some(t), Some(n)) => {
            t.0.cur = n;
            t.0.reveal();
            t.1 = d;
        }
        _ => *slot = Some((Tree::new(&d, hidden), d)),
    }
}

/// The share shown beside the pointer while the line is dragged.
fn split_tip(ui: &egui::Ui, at: Pos2, p: f32) {
    let tip = format!("{p}%");
    let b = Rect::from_min_size(at + vec2(12.0, 12.0), vec2(44.0, 20.0));
    let top = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("split_tip")));
    top.rect(b, 0.0, more::pal().paper, Stroke::new(1.0, more::pal().edge), StrokeKind::Inside);
    text(&top, b.center().x, b.center().y - 1.0, Align2::CENTER_CENTER, &tip, more::pal().ink);
}

impl App {
    /// The first panel's share of the room, 0 to 1.
    pub fn split(&self) -> f32 {
        let p = self.set.free("split").parse::<f32>().ok().filter(|p| p.is_finite());
        p.map_or(0.5, |p| p.clamp(0.0, 100.0) / 100.0)
    }

    pub fn split_set(&mut self, percent: f32) {
        self.set.set_free("split", &percent.clamp(0.0, 100.0).to_string());
    }

    /// Trees beside the panels: 0 none, 1 one for the active panel, 2 one for each.
    pub fn sep(&self) -> u8 {
        self.set.free("septree").parse::<u8>().unwrap_or(0).min(2)
    }

    /// 0-2 as `sep`; 3 the next of the three, 4 the one tree on or off, 5 the two trees on or off.
    pub fn sep_cmd(&mut self, k: u8) {
        let now = self.sep();
        let to = match k {
            0..=2 => k,
            3 => (now + 1) % 3,
            4 => u8::from(now != 1),
            _ => 2 * u8::from(now != 2),
        };
        self.set.set_free("septree", &to.to_string());
        if to == 0 {
            self.x.tree_focus = None;
            self.x.trees = Default::default();
        }
        self.save_conf();
    }

    /// The keyboard goes to the tree beside panel `side`; without such a tree, to the panel.
    pub fn tree_focus(&mut self, side: usize) {
        self.active = side;
        self.x.tree_focus = match self.sep() {
            0 => None,
            1 => Some(0),
            _ => Some(side),
        };
    }

    /// Keys while a tree beside the panels has the keyboard; true = the key is used up.
    pub fn sep_key(&mut self, key: Key) -> bool {
        let Some(k) = self.x.tree_focus else { return false };
        let i = if self.sep() == 2 { k } else { self.active };
        let (hidden, wait) = (self.hidden, self.opts.tree_enter);
        let Some((tree, _)) = &mut self.x.trees[k] else {
            self.x.tree_focus = None;
            return false;
        };
        let at = |t: &Tree| t.rows.get(t.cur).map(|r| r.0.clone());
        match key {
            Key::Enter if wait => self.go = at(tree).map(|d| (i, d)),
            // back to the list of files
            Key::Enter | Key::Tab | Key::Escape => self.x.tree_focus = None,
            _ => {
                let before = at(tree);
                if !tree.key(key, hidden) {
                    return false;
                }
                // the panel follows the cursor, or waits for Enter when the settings say so
                if let Some(d) = at(tree).filter(|d| Some(d) != before.as_ref() && !wait) {
                    self.go = Some((i, d));
                }
            }
        }
        true
    }

    /// Where the panels, the line and the trees go in `area`; `sep` is the tree setting and `tw` the width of a tree.
    fn pane_layout(&self, area: Rect, gap: f32, sep: u8, f: f32, tw: f32) -> PaneLayout {
        if self.vertical {
            self.stacked_layout(area, gap, sep, f, tw)
        } else {
            self.beside_layout(area, gap, sep, f, tw)
        }
    }

    /// The panels one above the other, the trees to the left of them.
    fn stacked_layout(&self, area: Rect, gap: f32, sep: u8, f: f32, tw: f32) -> PaneLayout {
        let (l, r, top, bottom) = (area.left(), area.right(), area.top(), area.bottom());
        let left = l + if self.opts.side_bar { gap } else { 0.0 };
        let mid = top + ((bottom - top) * f).floor();
        let trees = match sep {
            0 => [None, None],
            1 => [Some(Rect::from_min_max(pos2(left, top), pos2(left + tw, bottom))), None],
            _ => [
                Some(Rect::from_min_max(pos2(left, top), pos2(left + tw, mid))),
                Some(Rect::from_min_max(pos2(left, mid), pos2(left + tw, bottom))),
            ],
        };
        PaneLayout {
            first: Rect::from_min_max(pos2(left + tw, top), pos2(r, mid)),
            second: Rect::from_min_max(pos2(left + tw, mid), pos2(r, bottom)),
            line: Rect::from_min_max(pos2(left + tw, mid - 2.0), pos2(r, mid + 2.0)),
            strip: l,
            from: top,
            to: bottom,
            trees,
        }
    }

    /// The panels side by side, the trees at their outer edges.
    fn beside_layout(&self, area: Rect, gap: f32, sep: u8, f: f32, tw: f32) -> PaneLayout {
        let (l, r, top, bottom) = (area.left(), area.right(), area.top(), area.bottom());
        let room = r - l - gap - tw * sep as f32;
        let pw = (room * f).floor();
        // at one half both get the same width, as the window without a movable line had it
        let rw = if f == 0.5 { pw } else { room - pw };
        let x0 = l + if sep > 0 { tw } else { 0.0 };
        let x1 = x0 + pw + gap + if sep == 2 { tw } else { 0.0 };
        let wide = if self.opts.side_bar { 0.0 } else { 2.0 };
        let mut trees = [None, None];
        if sep > 0 {
            trees[0] = Some(Rect::from_min_max(pos2(l, top), pos2(l + tw, bottom)));
        }
        if sep == 2 {
            trees[1] = Some(Rect::from_min_max(pos2(x0 + pw + gap, top), pos2(x1, bottom)));
        }
        PaneLayout {
            first: Rect::from_min_max(pos2(x0, top), pos2(x0 + pw, bottom)),
            second: Rect::from_min_max(pos2(x1, top), pos2(x1 + rw, bottom)),
            line: Rect::from_min_max(pos2(x0 + pw - wide, top), pos2(x0 + pw + gap + wide, bottom)),
            strip: x0 + pw,
            from: x0 + gap / 2.0,
            to: x0 + room + gap / 2.0,
            trees,
        }
    }

    /// Places the two panels in `area` with the trees beside them, and draws them all.
    /// `gap` is the room between the panels. Returns where the strip of buttons starts.
    pub fn panes(&mut self, ui: &mut egui::Ui, area: Rect, gap: f32) -> f32 {
        let (sep, f, de) = (self.sep(), self.split(), self.de);
        let own = self.set.free("treewidth").parse::<f32>().ok().filter(|w| w.is_finite());
        let usual = (area.width() * 0.16).clamp(100.0, 240.0);
        let tw = if sep == 0 { 0.0 } else { own.unwrap_or(usual).clamp(60.0, (area.width() * 0.4).max(60.0)).floor() };
        let lay = self.pane_layout(area, gap, sep, f, tw);
        for (i, rect) in [lay.first, lay.second].into_iter().enumerate() {
            if rect.width() >= MIN_PANEL && rect.height() >= MIN_PANEL {
                self.panel(ui, i, rect);
            } else {
                self.x.rects[i] = None;
                self.x.rows[i] = Default::default();
            }
        }
        let idle = self.idle(ui.ctx());
        self.trees_draw(ui, lay.trees, idle);
        self.tree_edges(ui, lay.trees, idle);
        self.split_line(ui, lay.line, (lay.from, lay.to), idle, de);
        lay.strip
    }

    /// The line between the panels: drag it, double click for two halves, right click for a share.
    fn split_line(&mut self, ui: &mut egui::Ui, line: Rect, span: (f32, f32), idle: bool, de: bool) {
        let (from, to) = span;
        let label = tr(de, "Trennlinie", "Separator");
        let sense = if idle { Sense::click_and_drag() } else { Sense::hover() };
        let resp = ctl(ui, line, "split", sense, egui::Role::Splitter, label);
        let across = self.vertical;
        if resp.hovered() || resp.dragged() {
            ui.ctx().set_cursor_icon(if across {
                egui::CursorIcon::ResizeVertical
            } else {
                egui::CursorIcon::ResizeHorizontal
            });
        }
        if let Some(at) = resp.interact_pointer_pos().filter(|_| resp.dragged()) {
            let p = share(if across { at.y } else { at.x }, from, to);
            self.split_set(p);
            split_tip(ui, at, p);
        }
        if resp.double_clicked() {
            self.split_set(50.0);
        }
        if resp.drag_stopped() || resp.double_clicked() {
            self.save_conf();
        }
        self.split_menu(&resp);
    }

    /// The right edge of a tree, which the mouse can move; a double click gives the usual width back.
    fn tree_edges(&mut self, ui: &egui::Ui, trees: [Option<Rect>; 2], idle: bool) {
        for (k, t) in trees.into_iter().enumerate().filter_map(|(k, t)| Some((k, t?))) {
            let b = Rect::from_min_max(pos2(t.right() - 3.0, t.top()), pos2(t.right() + 2.0, t.bottom()));
            let sense = if idle { Sense::click_and_drag() } else { Sense::hover() };
            let label = tr(self.de, "Breite des Baums", "Width of the tree");
            let resp = ctl(ui, b, ("treewidth", k), sense, egui::Role::Splitter, label);
            if idle && (resp.hovered() || resp.dragged()) {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            }
            if let Some(at) = resp.interact_pointer_pos().filter(|_| resp.dragged()) {
                self.set.set_free("treewidth", &(at.x - t.left()).max(60.0).floor().to_string());
            }
            if resp.double_clicked() {
                self.set.set_free("treewidth", "");
            }
            if resp.drag_stopped() || resp.double_clicked() {
                self.save_conf();
            }
        }
    }

    /// The right-click menu of the line: the shares to pick from.
    fn split_menu(&mut self, resp: &egui::Response) {
        look::context_menu(resp, |ui| {
            for p in SHARES {
                if ui.button(format!("{p}%")).clicked() {
                    self.split_set(p as f32);
                    self.save_conf();
                    ui.close();
                }
            }
        });
    }

    /// The trees beside the panels: each shows where its panel is, and a click takes the panel there.
    fn trees_draw(&mut self, ui: &egui::Ui, areas: [Option<Rect>; 2], idle: bool) {
        let p = ui.painter().clone();
        for (k, area) in areas.into_iter().enumerate() {
            if let Some(area) = area {
                self.draw_tree(ui, &p, k, area, idle);
            }
        }
        self.release_tree_focus(ui, areas);
    }

    /// The tree `k` in `area`: it follows its panel, is drawn, and a click on it takes the panel there.
    fn draw_tree(&mut self, ui: &egui::Ui, p: &egui::Painter, k: usize, area: Rect, idle: bool) {
        let (hidden, rh) = (self.hidden, self.opts.m.row);
        let i = if self.sep() == 2 { k } else { self.active };
        let pan = &self.panels[i];
        // servers and archives have no place in the tree: it stays where it was
        let here = (pan.remote.is_none() && pan.zip.is_none()).then(|| pan.dir.clone());
        let slot = &mut self.x.trees[k];
        if let Some(d) = here.filter(|d| slot.as_ref().is_none_or(|t| &t.1 != d)) {
            tree_follow(slot, d, hidden);
        }
        let Some((tree, _)) = slot else { return };
        let focus = self.x.tree_focus == Some(k);
        let edge = if focus { more::pal().ink } else { more::pal().edge };
        p.rect_stroke(area, 0.0, Stroke::new(1.0, edge), StrokeKind::Inside);
        let (click, toggle) = views::tree_ui(
            ui,
            p,
            ("sep", k),
            area.shrink(1.0),
            tree,
            views::TreeCx { active: true, wheel_on: idle, rh },
        );
        if let Some(n) = toggle {
            tree.toggle(n, hidden);
        }
        if let Some(n) = click {
            tree.cur = n;
            self.go = tree.rows.get(n).map(|row| (i, row.0.clone()));
        }
        if click.is_some() || toggle.is_some() {
            self.x.tree_focus = Some(k);
            self.active = i;
        }
    }

    /// A click anywhere outside the trees gives the keyboard back to the lists.
    fn release_tree_focus(&mut self, ui: &egui::Ui, areas: [Option<Rect>; 2]) {
        let out = |q: Pos2| !areas.iter().flatten().any(|a| a.contains(q));
        if self.x.tree_focus.is_some()
            && ui.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(out))
        {
            self.x.tree_focus = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_share_follows_the_pointer() {
        assert_eq!(share(100.0, 0.0, 400.0), 25.0);
        assert_eq!(share(-5.0, 0.0, 400.0), 0.0);
        assert_eq!(share(900.0, 0.0, 400.0), 100.0);
        assert_eq!(share(10.0, 50.0, 50.0), 50.0);
    }
}
