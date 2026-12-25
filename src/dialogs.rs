//! The windows of the menu entries that menucmds.rs handles, the wait window and the background transfers.
use super::more;
use super::{conf, egui, tr, vec2, views, App, Dlg, Ordering, PathBuf, Sense, Tree, ROW};
use crate::raw::Raw;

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
        8 => (
            tr(
                de,
                "Die Datei ist verschlüsselt, das Ziel kann sie aber nur unverschlüsselt speichern. Trotzdem kopieren?",
                "The file is encrypted, but the target can only store it unencrypted. Copy anyway?",
            ),
            tr(de, "Unverschlüsselt kopieren", "Copy unencrypted"),
        ),
        _ => (tr(de, "Die Datei existiert bereits. Überschreiben?", "The file already exists. Overwrite?"), over),
    }
}

/// The action a question runs on Yes.
type Yes = Option<Box<dyn FnOnce(&mut App)>>;
/// The action a choice runs with the option picked.
type Then = Option<Box<dyn FnOnce(&mut App, usize)>>;

/// What was typed right behind a Tab, for the next frame.
#[derive(Default)]
pub struct Typed {
    late: Vec<egui::Event>,
    /// So many events came before those. A frame that is drawn takes them and sets this back to 0; one that is not
    /// (`App::logic` alone) leaves them, and they stand first in the next input once more.
    pub before: usize,
}

impl Typed {
    /// Tab moves the focus once a frame, and only for the frames after it: what was typed behind it in the same one
    /// waits. Without that a quick "Tab, Enter" pressed the button before "No". True = something waits.
    pub fn after_tab(&mut self, events: &mut Vec<egui::Event>) -> bool {
        let at = self.before.min(events.len());
        events.splice(at..at, self.late.drain(..));
        let tab = |e: &egui::Event| matches!(e, egui::Event::Key { key: egui::Key::Tab, pressed: true, .. });
        if let Some(n) = events.iter().position(tab) {
            self.late = events.split_off(n + 1);
        }
        self.before = events.len();
        !self.late.is_empty()
    }
}

/// Enter was pressed and means the OK button of the window in front. A button that has the focus takes it for
/// itself ("No", "Cancel"), and so does every other control but a text field.
pub fn enter(ctx: &egui::Context) -> bool {
    if !ctx.input(|i| i.key_pressed(egui::Key::Enter)) {
        return false;
    }
    let Some(id) = ctx.memory(|m| m.focused()) else { return true };
    if ctx.text_edit_focused() {
        return true;
    }
    // the button in the window behind that opened this one still has the focus: it must not be pressed once more
    let layer = ctx.read_response(id).map(|r| r.layer_id);
    let behind = layer.is_some_and(|l| ctx.memory(|m| !m.allows_interaction(l)));
    if behind {
        ctx.memory_mut(|m| m.surrender_focus(id));
    }
    behind
}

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
        let r = more::modal(ctx, "confirm").show(ctx, |ui| {
            ui.set_max_width(520.0);
            more::title(ui, title);
            egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| ui.label(text));
            more::buttons(ui, |ui| {
                go |= more::push(ui, tr(de, "Ja", "Yes"));
                *keep &= !more::push(ui, tr(de, "Nein", "No"));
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
        let r = more::modal(ctx, "choice").show(ctx, |ui| {
            ui.set_width(320.0);
            more::title(ui, title);
            egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                for (n, o) in options.iter().enumerate() {
                    let wide = egui::vec2(ui.available_width(), 26.0);
                    if ui.add(egui::Button::new(o.as_str()).min_size(wide)).clicked() {
                        pick = Some(n);
                    }
                }
            });
            more::buttons(ui, |ui| *keep &= !more::push(ui, cancel_text));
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
        let r = more::modal(ctx, "cdtree").show(ctx, |ui| {
            more::title(ui, tr(de, "Verzeichnisbaum", "Folder tree"));
            let (rect, _) = ui.allocate_exact_size(vec2(440.0, 22.0 * ROW), Sense::hover());
            views::tree_box(ui, rect, tree, hidden, false);
            let here = tree.rows.get(tree.cur).map(|r| r.0.text());
            ui.add(egui::Label::new(here.unwrap_or_default()).truncate());
            more::buttons(ui, |ui| {
                go |= more::push(ui, "OK");
                open &= !more::push(ui, tr(de, "Abbrechen", "Cancel"));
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
        if self.ftp_question(ctx) || (self.busy.is_some() && self.ftp_brief()) {
            return true;
        }
        let Some(b) = &self.busy else {
            return false;
        };
        let de = self.de;
        let mut background = false;
        let r = more::modal(ctx, "busy").show(ctx, |ui| {
            ui.set_width(440.0);
            more::head(ui, b.title.as_str());
            ui.horizontal(|ui| {
                ui.spinner();
                let note = b.note.lock().map(|n| n.clone()).unwrap_or_default();
                ui.add(egui::Label::new(note).truncate());
            });
            more::buttons(ui, |ui| {
                if b.can_background {
                    background = ui.button(tr(de, "Hintergrund", "Background")).clicked();
                }
                if more::push(ui, tr(de, "Abbrechen", "Cancel")) {
                    b.stop.store(true, Ordering::Relaxed);
                }
            });
        });
        // Escape is the cancel button, as in every dialog; a stray click beside the window ends no work. An Escape that
        // closed what was open before does not count here: egui takes it only for a window that already stood in front.
        if r.should_close() && !r.backdrop_response.clicked() {
            b.stop.store(true, Ordering::Relaxed);
        }
        if background {
            self.go_behind(true, 0);
        }
        true
    }

    /// The window of the copies that run in the background.
    pub fn transfers_ui(&mut self, ctx: &egui::Context) {
        // the window and its controls live in copydlg.rs
        crate::copydlg::transfers(self, ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::e2e::{Rig, NONE, SHIFT};
    use egui::{Key, Role};

    /// Presses Tab until the button `label` has the focus.
    fn tab_to(r: &mut Rig, label: &str) {
        // the toolbar behind the window may have one of this name, too
        let ids: Vec<_> = r.all(Role::Button, label).into_iter().map(|b| b.0).collect();
        for _ in 0..20 {
            r.key(Key::Tab, NONE);
            if r.ctx.memory(|m| m.focused()).is_some_and(|f| ids.contains(&f.accesskit_id())) {
                return;
            }
        }
        panic!("Tab does not reach {label:?}");
    }

    #[test]
    fn enter_presses_the_button_that_has_the_focus() {
        for no in ["Nein", "Abbrechen"] {
            let mut r = Rig::new("enter-no", &[("a.txt", "a")]);
            r.on("a.txt");
            r.key(Key::Delete, SHIFT);
            tab_to(&mut r, no);
            r.key(Key::Enter, NONE);
            r.wait();
            assert!(r.calm() && r.has("a.txt"), "{no} deletes nothing");
        }
        // "Ja" with the focus, and Enter with no focus at all, delete as ever
        for yes in [Some("Ja"), None] {
            let mut r = Rig::new("enter-yes", &[("a.txt", "a")]);
            r.on("a.txt");
            r.key(Key::Delete, SHIFT);
            if let Some(yes) = yes {
                tab_to(&mut r, yes);
            }
            r.key(Key::Enter, NONE);
            r.wait();
            assert!(r.calm() && !r.has("a.txt"), "{yes:?}");
        }
    }

    /// A busy computer hands over several keys at once.
    #[test]
    fn keys_of_one_frame_keep_their_order() {
        for (tabs, gone) in [(0, true), (2, true), (3, false), (4, false)] {
            let mut r = Rig::new("enter-quick", &[("a.txt", "a")]);
            r.on("a.txt");
            r.key(Key::Delete, SHIFT);
            let press =
                |key| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: NONE };
            let mut keys = vec![press(Key::Tab); tabs];
            keys.push(press(Key::Enter));
            let mut typed = Typed::default();
            loop {
                let mut more = typed.after_tab(&mut keys);
                // a window that is not drawn leaves its input for the next frame
                more |= typed.after_tab(&mut keys);
                typed.before = 0;
                r.run(std::mem::take(&mut keys), NONE);
                if !more {
                    break;
                }
            }
            r.wait();
            assert!(r.calm() && r.has("a.txt") != gone, "{tabs}");
        }
    }

    /// A message that came up while nothing was drawn stays: the Enter was typed before anybody saw it.
    #[test]
    fn enter_closes_no_message_that_was_never_drawn() {
        let mut r = Rig::new("enter-unseen", &[]);
        r.app.spawn("t", |_, _| crate::Out::Msg("t".into(), "done".into(), false));
        r.hidden(|app| !matches!(app.dlg, Dlg::None));
        r.hidden_frame(&Default::default());
        r.key(Key::Enter, NONE);
        assert_eq!(r.info().1, "done");
        r.key(Key::Enter, NONE);
        assert!(r.calm());
    }

    /// The window was closed while a question was open and a copy ran: Enter does not reach the question behind.
    #[test]
    fn enter_waits_for_the_question_whether_to_quit() {
        let mut r = Rig::new("enter-quit", &[("a.txt", "a"), ("in/b.txt", "b"), ("to/", "")]);
        r.app.bg_pause = true;
        r.app.bg.push(crate::fsops::Job::copy("t", vec![(r.p("in"), r.p("to/in"))], false));
        r.on("a.txt");
        r.key(Key::Delete, SHIFT);
        let mut input = egui::RawInput::default();
        input.viewports.entry(egui::ViewportId::ROOT).or_default().events.push(egui::ViewportEvent::Close);
        r.hidden_frame(&input);
        r.settle();
        r.key(Key::Enter, NONE);
        assert!(r.app.x.quit && r.app.job.is_none() && r.has("a.txt"));
        r.click(Role::Button, "Weiterarbeiten", 0);
        r.key(Key::Enter, NONE);
        r.app.bg.clear();
        r.wait();
        assert!(r.calm() && !r.has("a.txt"));
    }

    #[test]
    fn enter_answers_a_question_as_its_focus_says() {
        for (focus, want) in [(None, true), (Some("Ja"), true), (Some("Nein"), false)] {
            let mut r = Rig::new("enter-ask", &[]);
            let yes: Yes = Some(Box::new(|app: &mut App| app.info("", "done")));
            r.app.dlg = Dlg::Confirm { title: "?".into(), text: "?".into(), yes };
            r.settle();
            if let Some(b) = focus {
                tab_to(&mut r, b);
            }
            r.key(Key::Enter, NONE);
            assert_eq!(matches!(r.app.dlg, Dlg::Info { .. }), want, "{focus:?}");
        }
    }

    #[test]
    fn enter_in_a_text_field_is_ok_and_on_cancel_it_is_not() {
        for (cancel, want) in [(false, true), (true, false)] {
            let mut r = Rig::new("enter-field", &[]);
            r.key(Key::F7, NONE);
            r.fill(0, "new");
            assert!(r.ctx.text_edit_focused());
            if cancel {
                tab_to(&mut r, "Abbrechen");
            }
            r.key(Key::Enter, NONE);
            r.wait();
            assert!(r.calm());
            assert_eq!(r.has("new"), want);
        }
    }

    /// Enter on the button that opens the folder tree opens it, the next Enter takes the folder.
    #[test]
    fn enter_belongs_to_the_window_in_front() {
        let mut r = Rig::new("enter-front", &[("a.txt", "a"), ("to/", "")]);
        r.on("a.txt");
        r.key(Key::F5, NONE);
        let tree = |r: &Rig| r.sees(Role::Label, "Verzeichnisbaum");
        assert!(!tree(&r));
        tab_to(&mut r, "Verzeichnisbaum");
        r.key(Key::Enter, NONE);
        assert!(tree(&r) && r.app.job.is_none(), "the button, not OK");
        r.key(Key::Enter, NONE);
        assert!(!tree(&r) && !r.calm(), "the tree is closed, the copy window is there");
    }
}
