//! What a panel lists: the quick filter that works while its text is typed, saved searches as filters, and the colours
//! that saved searches give.
use super::{
    cmds, ctl, egui, find, more, pos2, text, tr, vec2, Align2, App, Cmd, Entry, HashMap, ListOpts, Panel, Path, Rect,
    Sense, Stroke, StrokeKind,
};

impl Panel {
    /// The list holds only files that fit the quick filter `typed`. The rows left out wait in `x.all`: nothing is read
    /// again while the person types.
    fn quick_rows(&mut self, typed: &str) {
        let mut all = self.x.all.take().unwrap_or_default();
        let keep = self.cur().map(|e| e.name.clone());
        // marks and counted sizes go back to the whole list first
        let mut now: HashMap<String, Entry> =
            std::mem::take(&mut self.entries).into_rows().into_iter().map(|e| (e.name.clone(), e)).collect();
        for e in &mut all {
            if let Some(row) = now.remove(&e.name) {
                *e = row;
            }
        }
        self.x.quick = typed.to_string();
        self.x.at = self.dir.clone();
        let rows: Vec<Entry> = {
            let show = self.x.visibility(&self.dir, self.branch);
            all.iter().filter(|e| e.name == ".." || show(e)).cloned().collect()
        };
        self.entries = rows.into();
        self.x.all = Some(all);
        self.top = 0;
        self.sort_keep(keep.as_deref());
        // the cursor's file is gone: the first one that fits
        if self.cur().is_none_or(|e| keep.as_deref() != Some(e.name.as_str())) {
            self.cursor = usize::from(self.entries.len() > 1 && self.entries[0].name == "..");
        }
        self.reveal();
    }

    /// Files that the panel's own filter leaves out go, when it is a saved search or a regular expression.
    pub fn filter_special(&self, v: &mut Vec<Entry>, list: &ListOpts, dir: Option<&Path>) {
        if !find::special(&self.x.filter) {
            return;
        }
        // the search was deleted since: everything is shown
        if let Ok(mut f) = find::Filter::with(&list.saved, &self.x.filter, false) {
            v.retain(|e| e.is_dir || f.ok(e, dir));
        }
    }
}

/// Notes on each row which colour a saved search or a regular expression gives it; wildcards are looked at while drawing.
pub fn tint(v: &mut [Entry], list: &ListOpts, dir: Option<&Path>) {
    for (n, pat) in list.types.iter().enumerate().filter(|t| find::special(t.1)) {
        let f = find::Filter::with(&list.saved, pat, false).ok();
        let Some(mut f) = f.filter(|f| !f.reads_files()) else { continue };
        for e in v.iter_mut().filter(|e| e.tint.is_none() && e.name != "..") {
            if f.ok(e, dir) {
                e.tint = Some(n);
            }
        }
    }
}

impl App {
    /// Puts the quick filter of side `i` on; an empty text shows everything again.
    pub fn quick_set(&mut self, i: usize, typed: &str) {
        if self.panels[i].x.all.is_none() {
            if !self.panels[i].x.quick.is_empty() {
                self.panels[i].x.quick.clear();
                self.reload_keep();
            }
            let p = &mut self.panels[i];
            p.x.all = Some(p.entries.to_vec());
        }
        self.panels[i].quick_rows(typed);
        self.qcache = None;
        if typed.is_empty() {
            self.panels[i].x.all = None;
        } else {
            self.x.last_quick = typed.to_string();
        }
    }

    /// Ctrl+S: what is typed now filters the list.
    pub fn quick_start(&mut self, i: usize) {
        let p = &mut self.panels[i];
        if p.tree.is_none() {
            p.find = Some(p.x.quick.clone());
            p.x.live = true;
        }
    }

    pub fn quick_end(&mut self, i: usize) {
        self.panels[i].find = None;
        self.panels[i].x.live = false;
        if !self.panels[i].x.quick.is_empty() {
            self.quick_set(i, "");
        }
    }

    /// The box over the end of the list: the quick search, or the quick filter as long as it is on. A click on it goes
    /// on with the filter, the cross ends it.
    pub fn find_box(&self, ui: &mut egui::Ui, i: usize, active: bool, list: Rect, todo: &mut Vec<Cmd>) {
        let pan = &self.panels[i];
        let typing = pan.find.as_ref().filter(|_| active);
        let filter = if typing.is_some() { pan.x.live } else { pan.x.at == pan.dir };
        let label = match typing {
            Some(f) if !pan.x.live => format!("{} {f}", tr(self.de, "Suche:", "Search:")),
            Some(f) => format!("Filter: {f}"),
            None if filter && !pan.x.quick.is_empty() => format!("Filter: {}", pan.x.quick),
            None => return,
        };
        let size = vec2(180.0f32.min(list.width() - 2.0), 20.0);
        let b = Rect::from_min_size(pos2(list.left() + 1.0, list.bottom() - 21.0), size);
        let p = ui.painter().clone();
        let edge = if typing.is_some() { more::pal().ink } else { more::pal().edge };
        p.rect(b, 0.0, more::pal().paper, Stroke::new(1.0, edge), StrokeKind::Inside);
        let ink = more::pal().ink;
        let show = |at: f32, clip: Rect, s: &str| {
            text(&p.with_clip_rect(clip), at, b.center().y - 1.0, Align2::LEFT_CENTER, s, ink);
        };
        if !filter {
            ctl(ui, b, ("find", i), Sense::hover(), egui::Role::Label, &label);
            return show(b.left() + 4.0, b.shrink(2.0), &label);
        }
        let (words, cross) = b.split_left_right_at_x(b.right() - 20.0);
        let mut push = |ui: &mut egui::Ui, r: Rect, key: &str, name: &str, x: cmds::X| {
            if ctl(ui, r, (key, i), Sense::click(), egui::Role::Button, name).clicked() {
                todo.push(Cmd::X(cmds::X::Focus(i as u8)));
                todo.push(Cmd::X(x));
            }
        };
        push(ui, words, "find", &label, cmds::X::Filter(5));
        push(ui, cross, "find_off", tr(self.de, "Filter aus", "Filter off"), cmds::X::Filter(7));
        show(words.left() + 4.0, words.shrink(2.0), &label);
        show(cross.left() + 5.0, cross, "×");
    }
}
