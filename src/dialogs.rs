//! The windows of the menu entries that extra.rs handles, the wait window and the background transfers.
use super::{conf, egui, tr, vec2, views, App, Dlg, Key, Ordering, PathBuf, Sense, Tree, ROW};

/// What a waiting job asks about its file or folder, and the button that says yes.
pub fn job_question(de: bool, why: u8) -> (&'static str, &'static str) {
    let over = tr(de, "Überschreiben", "Overwrite");
    let del = tr(de, "Löschen", "Delete");
    match why {
        1 => (
            tr(
                de,
                "Die Datei ist schreibgeschützt. Trotzdem überschreiben?",
                "The file is read-only. Overwrite it anyway?",
            ),
            over,
        ),
        2 => (
            tr(
                de,
                "Die Datei ist versteckt oder eine Systemdatei. Trotzdem überschreiben?",
                "The file is hidden or a system file. Overwrite it anyway?",
            ),
            over,
        ),
        3 => (
            tr(de, "Das Verzeichnis ist nicht leer. Wirklich löschen?", "The folder is not empty. Really delete it?"),
            del,
        ),
        4 => (
            tr(de, "Die Datei ist schreibgeschützt. Trotzdem löschen?", "The file is read-only. Delete it anyway?"),
            del,
        ),
        5 => (
            tr(
                de,
                "Die Datei ist versteckt oder eine Systemdatei. Trotzdem löschen?",
                "The file is hidden or a system file. Delete it anyway?",
            ),
            del,
        ),
        6 => (
            tr(
                de,
                "Auf dem Ziellaufwerk ist nicht genug Platz frei. Trotzdem kopieren?",
                "The target drive has not enough free space. Copy anyway?",
            ),
            tr(de, "Kopieren", "Copy"),
        ),
        _ => (tr(de, "Die Datei existiert bereits. Überschreiben?", "The file already exists. Overwrite?"), over),
    }
}

/// The action a question runs on Yes.
type Yes = Option<Box<dyn FnOnce(&mut App)>>;
/// The action a choice runs with the option picked.
type Then = Option<Box<dyn FnOnce(&mut App, usize)>>;

const START_MAX: usize = 50;
const HOT_MAX: usize = 200;

impl App {
    pub fn dialogs_more(&mut self, ctx: &egui::Context, dlg: &mut Dlg, keep: &mut bool, enter: bool) {
        match dlg {
            Dlg::Confirm { title, text, yes } => self.confirm_dlg(ctx, title, text, yes, keep, enter),
            Dlg::Choice { title, options, then } => self.choice_dlg(ctx, title, options, then, keep),
            Dlg::Hot => self.hot_dlg(ctx, keep),
            Dlg::Options(win) => self.options_dlg(ctx, win, keep),
            Dlg::Bar(ed) => self.bar_dialog(ctx, ed, keep),
            Dlg::Start { list, pick, f } => self.start_dlg(ctx, list, pick, f, keep),
            other => self.dialogs_arch(ctx, other, keep, enter),
        }
    }

    /// A question with Yes and No; Yes (or Enter) runs what waits for it.
    fn confirm_dlg(
        &mut self,
        ctx: &egui::Context,
        title: &str,
        text: &str,
        yes: &mut Yes,
        keep: &mut bool,
        enter: bool,
    ) {
        let de = self.de;
        let mut go = enter;
        let r = egui::Modal::new(egui::Id::unique("confirm")).show(ctx, |ui| {
            ui.set_max_width(520.0);
            ui.strong(title);
            egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| ui.label(text));
            ui.horizontal(|ui| {
                go |= ui.button(tr(de, "   Ja   ", "   Yes   ")).clicked();
                *keep &= !ui.button(tr(de, "  Nein  ", "   No   ")).clicked();
            });
        });
        *keep &= !r.should_close();
        if go && *keep {
            *keep = false;
            if let Some(f) = yes.take() {
                f(self);
            }
        }
    }

    /// One button per option; the one picked goes to `then`.
    fn choice_dlg(&mut self, ctx: &egui::Context, title: &str, options: &[String], then: &mut Then, keep: &mut bool) {
        let cancel_text = tr(self.de, "Abbrechen", "Cancel");
        let mut pick = None;
        let r = egui::Modal::new(egui::Id::unique("choice")).show(ctx, |ui| {
            ui.set_width(320.0);
            ui.strong(title);
            egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                for (n, o) in options.iter().enumerate() {
                    if ui.button(o.as_str()).clicked() {
                        pick = Some(n);
                    }
                }
            });
            ui.separator();
            *keep &= !ui.button(cancel_text).clicked();
        });
        *keep &= !r.should_close();
        if let Some(n) = pick {
            *keep = false;
            if let Some(f) = then.take() {
                f(self, n);
            }
        }
    }

    /// The directory favourites: remove one, add the current folder, or go to one.
    fn hot_dlg(&mut self, ctx: &egui::Context, keep: &mut bool) {
        let de = self.de;
        let close_text = tr(de, "Schließen", "Close");
        let a = self.active;
        let here = self.panels[a].dir.clone();
        let plain = self.panels[a].zip.is_none() && self.panels[a].remote.is_none();
        let can_add = plain && !self.hot.contains(&here) && self.hot.len() < HOT_MAX;
        let (mut go, mut del, mut add) = (None, None, false);
        let hot = &self.hot;
        let r = egui::Modal::new(egui::Id::unique("hot")).show(ctx, |ui| {
            ui.set_width(540.0);
            ui.strong(tr(de, "Verzeichnis-Favoriten", "Directory hotlist"));
            if hot.is_empty() {
                ui.label(tr(de, "Noch keine Favoriten.", "No favourites yet."));
            }
            hot_rows(ui, de, hot, &mut del, &mut go);
            ui.separator();
            ui.horizontal(|ui| {
                let b = egui::Button::new(tr(de, "Aktuelles Verzeichnis hinzufügen", "Add current directory"));
                add = ui.add_enabled(can_add, b).clicked();
                *keep &= !ui.button(close_text).clicked();
            });
        });
        *keep &= !r.should_close();
        if let Some(n) = del {
            self.hot.remove(n);
            self.save_conf();
        }
        if add {
            self.hot.push(here);
            self.save_conf();
        }
        if let Some(d) = go {
            *keep = false;
            self.goto(a, d, None, None);
        }
    }

    /// The settings window: Cancel closes it, OK and Apply store its copy, a button of a page runs its action.
    fn options_dlg(&mut self, ctx: &egui::Context, win: &mut conf::Win, keep: &mut bool) {
        match win.show(ctx, self.de) {
            Some(conf::Act::Cancel) => *keep = false,
            Some(conf::Act::Ok) => {
                *keep = false;
                self.conf_apply(&win.set);
            }
            Some(conf::Act::Apply) => {
                self.conf_apply(&win.set);
                win.applied();
            }
            Some(conf::Act::Push(key)) => *keep = !self.conf_push(win, key),
            None => {}
        }
    }

    /// The start menu's entries: pick one, then change its title and command, add or remove it.
    fn start_dlg(
        &mut self,
        ctx: &egui::Context,
        list: &mut Vec<(String, String)>,
        pick: &mut Option<usize>,
        f: &mut [String; 2],
        keep: &mut bool,
    ) {
        let de = self.de;
        let cancel_text = tr(de, "Abbrechen", "Cancel");
        let mut ok = false;
        let r = egui::Modal::new(egui::Id::unique("start")).show(ctx, |ui| {
            ui.set_width(540.0);
            ui.strong(tr(de, "Starter-Menü ändern", "Change Start menu"));
            if list.is_empty() {
                ui.label(tr(de, "Noch keine Einträge.", "No entries yet."));
            }
            start_rows(ui, list, pick, f);
            ui.separator();
            start_fields(ui, de, f);
            ui.label(tr(
                de,
                "%P = Verzeichnis, %N = Datei unter dem Cursor",
                "%P = folder, %N = file under the cursor",
            ));
            ui.horizontal(|ui| start_edit_buttons(ui, de, list, pick, f));
            ui.separator();
            ui.horizontal(|ui| {
                ok = ui.button("   OK   ").clicked();
                *keep &= !ui.button(cancel_text).clicked();
            });
        });
        *keep &= !r.should_close();
        if ok {
            *keep = false;
            self.starts = std::mem::take(list);
            self.save_conf();
        }
    }

    /// The folder tree as a window. None = still open, Some(None) = closed, Some(folder) = picked.
    pub fn tree_pick(&self, ctx: &egui::Context, tree: &mut Tree, enter: bool) -> Option<Option<PathBuf>> {
        let de = self.de;
        let hidden = self.hidden;
        let (mut go, mut open) = (enter, true);
        let r = egui::Modal::new(egui::Id::unique("cdtree")).show(ctx, |ui| {
            ui.strong(tr(de, "Verzeichnisbaum", "Directory tree"));
            let (rect, _) = ui.allocate_exact_size(vec2(440.0, 22.0 * ROW), Sense::hover());
            let p = ui.painter().clone();
            let (click, toggle) = views::tree_ui(
                ui,
                &p,
                ("tree", 9usize),
                rect,
                tree,
                views::TreeCx { active: true, wheel_on: true, rh: ROW },
            );
            if let Some(n) = click.or(toggle) {
                tree.cur = n;
            }
            if let Some(n) = toggle {
                tree.toggle(n, hidden);
            }
            let keys = [
                Key::ArrowUp,
                Key::ArrowDown,
                Key::ArrowLeft,
                Key::ArrowRight,
                Key::PageUp,
                Key::PageDown,
                Key::Home,
                Key::End,
            ];
            for k in keys {
                if ui.input(|i| i.key_pressed(k)) {
                    tree.key(k, hidden);
                }
            }
            let here = tree.rows.get(tree.cur).map(|r| r.0.display().to_string());
            ui.add(egui::Label::new(here.unwrap_or_default()).truncate());
            ui.horizontal(|ui| {
                go |= ui.button("   OK   ").clicked();
                open &= !ui.button(tr(de, "Abbrechen", "Cancel")).clicked();
            });
        });
        open &= !r.should_close();
        match (open, go) {
            (false, _) => Some(None),
            (true, true) => Some(tree.rows.get(tree.cur).map(|r| r.0.clone())),
            (true, false) => None,
        }
    }

    /// The wait window of a tool that runs in its own thread. True = one is running.
    pub fn busy_ui(&mut self, ctx: &egui::Context) -> bool {
        let Some(b) = &self.busy else {
            return false;
        };
        let de = self.de;
        let mut background = false;
        egui::Modal::new(egui::Id::unique("busy")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.strong(b.title.as_str());
            ui.horizontal(|ui| {
                ui.spinner();
                let note = b.note.lock().map(|n| n.clone()).unwrap_or_default();
                ui.add(egui::Label::new(note).truncate());
            });
            ui.horizontal(|ui| {
                if b.can_background {
                    background = ui.button(tr(de, "Hintergrund", "Background")).clicked();
                }
                if ui.button(tr(de, "Abbrechen", "Cancel")).clicked() {
                    b.stop.store(true, Ordering::Relaxed);
                }
            });
        });
        if background {
            self.x.checks_bg.push(self.busy.take().unwrap());
            self.bg_open = true;
        }
        true
    }

    /// The window of the copies that run in the background.
    pub fn transfers_ui(&mut self, ctx: &egui::Context) {
        // the window and its controls live in copydlg.rs
        crate::copydlg::transfers(self, ctx);
    }
}

/// The favourites, each with its Remove button; a click on a folder goes to it.
fn hot_rows(ui: &mut egui::Ui, de: bool, hot: &[PathBuf], del: &mut Option<usize>, go: &mut Option<PathBuf>) {
    egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
        for (n, h) in hot.iter().enumerate() {
            ui.horizontal(|ui| {
                if ui.button(tr(de, "Entfernen", "Remove")).clicked() {
                    *del = Some(n);
                }
                if ui.selectable_label(false, h.display().to_string()).clicked() {
                    *go = Some(h.clone());
                }
            });
        }
    });
}

/// The entries of the start menu; a click picks one and loads it into the fields.
fn start_rows(ui: &mut egui::Ui, list: &[(String, String)], pick: &mut Option<usize>, f: &mut [String; 2]) {
    egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
        for (n, (t, c)) in list.iter().enumerate() {
            if ui.selectable_label(*pick == Some(n), format!("{t}   ({c})")).clicked() {
                *pick = Some(n);
                *f = [t.clone(), c.clone()];
            }
        }
    });
}

/// The title and command fields of the start menu entry.
fn start_fields(ui: &mut egui::Ui, de: bool, f: &mut [String; 2]) {
    egui::Grid::new("start_grid").num_columns(2).show(ui, |ui| {
        ui.label(tr(de, "Titel:", "Title:"));
        ui.add(egui::TextEdit::singleline(&mut f[0]).desired_width(420.0));
        ui.end_row();
        ui.label(tr(de, "Befehl:", "Command:"));
        ui.add(egui::TextEdit::singleline(&mut f[1]).desired_width(420.0));
        ui.end_row();
    });
}

/// Add, change and remove for the start menu; the fields make the entry.
fn start_edit_buttons(
    ui: &mut egui::Ui,
    de: bool,
    list: &mut Vec<(String, String)>,
    pick: &mut Option<usize>,
    f: &[String; 2],
) {
    let entry = (f[0].trim().replace('\t', " "), f[1].trim().to_string());
    let full = !entry.0.is_empty() && !entry.1.is_empty();
    let chosen = pick.filter(|n| *n < list.len());
    let add = egui::Button::new(tr(de, "Hinzufügen", "Add"));
    if ui.add_enabled(full && list.len() < START_MAX, add).clicked() {
        list.push(entry.clone());
        *pick = Some(list.len() - 1);
    }
    let change = egui::Button::new(tr(de, "Ändern", "Change"));
    if ui.add_enabled(full && chosen.is_some(), change).clicked() {
        if let Some(n) = chosen {
            list[n] = entry;
        }
    }
    let del = egui::Button::new(tr(de, "Entfernen", "Remove"));
    if ui.add_enabled(chosen.is_some(), del).clicked() {
        if let Some(n) = chosen {
            list.remove(n);
            *pick = None;
        }
    }
}
