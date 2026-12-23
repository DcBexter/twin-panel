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

/// The buttons of a waiting job: the answers to the question, or retry, skip and cancel after a failure.
pub fn job_ask_ui(ui: &mut egui::Ui, de: bool, job: &mut crate::fsops::Job) {
    let Some(path) = job.ask.clone() else {
        return;
    };
    if job.why == 7 {
        ui.label(format!("{}\n{}", job.err_text, path.display()));
        ui.horizontal_wrapped(|ui| {
            let choices = [
                (tr(de, "Wiederholen", "Retry"), 0),
                (tr(de, "Überspringen", "Skip"), 1),
                (tr(de, "Alle Fehler überspringen", "Skip all errors"), 2),
                (tr(de, "Abbrechen", "Cancel"), 3),
            ];
            for (label, choice) in choices {
                if ui.button(label).clicked() {
                    job.answer_error(choice);
                }
            }
        });
        return;
    }
    let (ask, yes) = job_question(de, job.why);
    ui.label(format!("{ask}\n{}", path.display()));
    ui.horizontal_wrapped(|ui| {
        let choices = [
            (yes, true, false),
            (tr(de, "Alle", "All"), true, true),
            (tr(de, "Überspringen", "Skip"), false, false),
            (tr(de, "Alle überspringen", "Skip all"), false, true),
        ];
        for (label, overwrite, all) in choices {
            if ui.button(label).clicked() {
                job.answer(overwrite, all);
            }
        }
        if job.why == 0 {
            // rules for the files that come after this one; the rule applies to this file too
            let rules = [
                (tr(de, "Nur ältere", "Older only"), 3),
                (tr(de, "Nur größere", "Larger only"), 6),
                (tr(de, "Nur kleinere", "Smaller only"), 7),
                (tr(de, "Kopie umbenennen", "Rename copy"), 4),
            ];
            for (label, over) in rules {
                if ui.button(label).clicked() {
                    job.answer_rule(over);
                }
            }
        }
    });
}

/// The action a question runs on Yes.
type Yes = Option<Box<dyn FnOnce(&mut App)>>;
/// The action a choice runs with the option picked.
type Then = Option<Box<dyn FnOnce(&mut App, usize)>>;

impl App {
    pub fn dialogs_more(&mut self, ctx: &egui::Context, dlg: &mut Dlg, keep: &mut bool, enter: bool) {
        match dlg {
            Dlg::Confirm { title, text, yes } => self.confirm_dlg(ctx, title, text, yes, keep, enter),
            Dlg::Choice { title, options, then } => self.choice_dlg(ctx, title, options, then, keep),
            Dlg::Hot(at) => self.hot_dlg(ctx, at, keep),
            Dlg::Options(win) => self.options_dlg(ctx, win, keep),
            Dlg::Bar(ed) => self.bar_dialog(ctx, ed, keep),
            Dlg::Favs(ed) => self.fav_dlg(ctx, ed, keep),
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
