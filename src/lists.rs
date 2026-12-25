//! The windows with a list to pick from: folders visited, tabs, command lines. Typing narrows the list, Del takes an
//! entry off it.
use super::{egui, form, history, more, tr, App, Key, PathBuf};
use crate::more::Tip as _;
use std::collections::HashSet;

enum Of {
    /// folders seen on a side; the names on the rows can be shortened
    Folders(usize, Vec<PathBuf>),
    Tabs(usize),
    Lines,
}

pub struct ListWin {
    of: Of,
    pub rows: Vec<String>,
    find: String,
    /// the chosen row, counted in `rows`
    cur: usize,
    /// the list scrolls to the chosen row
    reveal: bool,
}

/// What the person asked for in one frame.
#[derive(Clone, Copy, PartialEq)]
enum Act {
    Take,
    NewTab,
    Drop,
    Close,
}

/// Every word of `find` is in the row, whatever the case.
fn fits(row: &str, find: &str) -> bool {
    let row = row.to_lowercase();
    find.to_lowercase().split_whitespace().all(|w| row.contains(w))
}

impl App {
    pub fn list_folders(&mut self, a: usize, thin: bool) {
        let p = &self.panels[a];
        let list = history::hist_rows(&p.hist, p.hist_pos, &self.x.often, &self.set, thin);
        // an often used folder that was visited too stands in the list once
        let mut seen = HashSet::new();
        let (rows, dirs) = list.rows.into_iter().filter(|r| seen.insert(r.1.clone())).unzip();
        self.list_win(Of::Folders(a, dirs), rows, list.focus);
    }

    pub fn list_tabs(&mut self, a: usize) {
        let rows = (0..self.tabs[a].len().max(1)).map(|k| self.tab_name(a, k)).collect();
        self.list_win(Of::Tabs(a), rows, self.tab[a]);
    }

    /// The same list with the folders of the tabs instead of their titles.
    pub fn list_tab_dirs(&mut self, a: usize) {
        let rows = (0..self.tabs[a].len().max(1)).map(|k| self.tab_panel(a, k).shown()).collect();
        self.list_win(Of::Tabs(a), rows, self.tab[a]);
    }

    pub fn list_lines(&mut self) {
        self.list_win(Of::Lines, self.cmd_hist.clone(), 0);
    }

    fn list_win(&mut self, of: Of, rows: Vec<String>, cur: usize) {
        if !rows.is_empty() {
            self.tool(ListWin { of, rows, find: String::new(), cur, reveal: true });
        }
    }

    /// Closes tab `k` of side `a`, the open one or another.
    fn tab_drop(&mut self, a: usize, k: usize) {
        if k == self.tab[a] {
            return self.close_tab(a);
        }
        self.tabs[a].remove(k);
        self.tab[a] -= usize::from(k < self.tab[a]);
        if self.tabs[a].len() < 2 {
            self.tabs[a].clear();
            self.tab[a] = 0;
        }
        self.save_conf();
    }

    /// Forgets a folder: it leaves the list of its side and the often used ones.
    fn forget_folder(&mut self, a: usize, dir: &PathBuf) {
        let p = &mut self.panels[a];
        let here = p.hist.get(p.hist_pos).cloned();
        p.hist.retain(|h| h != dir);
        p.hist_pos = here.and_then(|d| p.hist.iter().rposition(|h| *h == d)).unwrap_or(p.hist.len().saturating_sub(1));
        self.x.often.retain(|o| o.0 != *dir);
        self.save_conf();
    }
}

impl ListWin {
    fn keys(&mut self, ctx: &egui::Context, hits: &[usize], enter: bool) -> Option<Act> {
        let at = hits.iter().position(|n| *n == self.cur).unwrap_or(0);
        let last = hits.len().saturating_sub(1);
        let (to, act) = ctx.input_mut(|i| {
            let mut key = |m, k| i.consume_key(m, k);
            let none = egui::Modifiers::NONE;
            let to = [
                (Key::ArrowDown, (at + 1).min(last)),
                (Key::ArrowUp, at.saturating_sub(1)),
                (Key::PageDown, (at + 12).min(last)),
                (Key::PageUp, at.saturating_sub(12)),
            ];
            let to = to.into_iter().find(|t| key(none, t.0)).map(|t| t.1);
            let act = match () {
                _ if enter && i.modifiers.ctrl => Some(Act::NewTab),
                _ if enter => Some(Act::Take),
                // in the search field Del works on its text
                _ if self.find.is_empty() && i.consume_key(none, Key::Delete) => Some(Act::Drop),
                _ => None,
            };
            (to, act)
        });
        self.reveal |= to.is_some();
        if let Some(n) = to.and_then(|t| hits.get(t)) {
            self.cur = *n;
        }
        act
    }

    fn list(&mut self, ui: &mut egui::Ui, hits: &[usize]) -> Option<Act> {
        let mut act = None;
        more::sheet(ui, |ui| {
            egui::ScrollArea::vertical()
                .min_scrolled_height(300.0)
                .max_height(300.0)
                .auto_shrink(false)
                .show(ui, |ui| self.hit_rows(ui, hits, &mut act))
        });
        act
    }

    /// One row per hit; a double click takes it.
    fn hit_rows(&mut self, ui: &mut egui::Ui, hits: &[usize], act: &mut Option<Act>) {
        for n in hits {
            // of a long path both ends tell more than the start alone
            let (text, room) = (&self.rows[*n], ui.available_width() - 2.0 * ui.spacing().button_padding.x);
            let font = egui::TextStyle::Button.resolve(ui.style());
            let full = ui.painter().layout_no_wrap(text.clone(), font, egui::Color32::PLACEHOLDER).size().x;
            let fit = (text.chars().count() as f32 * room / full.max(1.0)) as usize;
            let short = if full > room { history::shorten(text, fit.saturating_sub(2)) } else { text.clone() };
            let row = egui::Button::selectable(*n == self.cur, short).truncate();
            let mut r = ui.add(row.min_size(egui::vec2(ui.available_width(), 0.0)));
            if full > room {
                r = r.tip(text);
            }
            if r.clicked() {
                self.cur = *n;
            }
            if r.double_clicked() {
                *act = Some(Act::Take);
            }
            if *n == self.cur && std::mem::take(&mut self.reveal) {
                r.scroll_to_me(None);
            }
        }
    }

    fn buttons(&self, ui: &mut egui::Ui, de: bool, any: bool) -> Option<Act> {
        let mut act = None;
        more::buttons(ui, |ui| {
            let folders = matches!(self.of, Of::Folders(..));
            let mut push = |ui: &mut egui::Ui, on: bool, text: &str, a: Act| {
                if more::push_if(ui, on, text) {
                    act = Some(a);
                }
            };
            push(ui, any, "OK", Act::Take);
            if folders {
                push(ui, any, tr(de, "In neuem Tab", "In a new tab"), Act::NewTab);
            }
            let drop = if matches!(self.of, Of::Tabs(_)) {
                (self.rows.len() > 1, tr(de, "Tab schließen", "Close tab"))
            } else {
                (true, tr(de, "Entfernen", "Remove"))
            };
            push(ui, any && drop.0, drop.1, Act::Drop);
            push(ui, true, tr(de, "Abbrechen", "Cancel"), Act::Close);
        });
        act
    }

    fn take(&self, app: &mut App, new_tab: bool) {
        let n = self.cur;
        match &self.of {
            Of::Folders(a, dirs) if new_tab => {
                let p = app.tab_for(*a, app.panels[*a].dir.clone());
                app.tab_add(*a, p, true);
                app.go_spot(*a, &dirs[n]);
            }
            Of::Folders(a, dirs) => app.go_spot(*a, &dirs[n]),
            Of::Tabs(a) if n < app.tabs[*a].len() && n != app.tab[*a] => app.tab_switch(*a, n),
            Of::Tabs(_) => {}
            Of::Lines => app.cmdline = self.rows[n].clone(),
        }
    }

    /// Takes the chosen row off the list; false = nothing is left to show.
    fn remove(&mut self, app: &mut App) -> bool {
        let n = self.cur;
        match &mut self.of {
            Of::Folders(a, dirs) => {
                let dir = dirs[n].clone();
                app.forget_folder(*a, &dir);
                self.rows.remove(n);
                dirs.remove(n);
            }
            Of::Tabs(a) => {
                let locked = app.tab_panel(*a, n).x.lock != 0;
                if self.rows.len() < 2 || locked {
                    return true; // a locked tab is not closed from here
                }
                app.tab_drop(*a, n);
                self.rows.remove(n);
            }
            Of::Lines => {
                let line = self.rows.remove(n);
                app.cmd_hist.retain(|h| *h != line);
                app.save_conf();
            }
        }
        self.cur = n.min(self.rows.len().saturating_sub(1));
        self.reveal = true;
        !self.rows.is_empty()
    }
}

impl form::Tool for ListWin {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        let de = app.de;
        let title = match self.of {
            Of::Folders(..) => tr(de, "Besuchte Verzeichnisse", "Visited folders"),
            Of::Tabs(_) => "Tabs",
            Of::Lines => tr(de, "Befehlszeilen", "Command lines"),
        };
        let mut act = None;
        let closed = form::window(ctx, "listwin", title, 460.0, |ui| {
            let id = egui::Id::unique("listwin.find");
            let field = egui::TextEdit::singleline(&mut self.find).id(id).desired_width(f32::INFINITY);
            let r = ui.add(field.hint_text(tr(de, "Suchen", "Search")));
            if ui.memory(|m| m.focused().is_none()) {
                r.request_focus();
            }
            let hits: Vec<usize> = (0..self.rows.len()).filter(|n| fits(&self.rows[*n], &self.find)).collect();
            if !hits.contains(&self.cur) {
                self.cur = hits.first().copied().unwrap_or(self.cur);
            }
            let key = self.keys(ui.ctx(), &hits, enter);
            let click = self.list(ui, &hits);
            let button = self.buttons(ui, de, !hits.is_empty());
            act = button.or(click).or(key).filter(|a| *a == Act::Close || !hits.is_empty());
        });
        match act {
            _ if closed => false,
            Some(Act::Close) => false,
            Some(Act::Drop) => self.remove(app),
            Some(a) => {
                self.take(app, a == Act::NewTab);
                false
            }
            None => true,
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_word_has_to_be_there() {
        assert!(super::fits("C:\\Daten\\Büro", "bü dat") && super::fits("x", ""));
        assert!(!super::fits("C:\\Daten", "dat x"));
    }
}
