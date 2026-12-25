//! The system's own menu for files, the kinds of new files, the quick view in a window of its own,
//! and the code page of an archive's names.
use super::{cmds, copydlg, egui, fsops, sys, tr, App, PathBuf};
use crate::raw::{At, Raw};
use std::{fs, io};

/// How long the right button is held on a row before the menu opens, when that button marks (seconds).
/// Longer than a click may last, so letting go afterwards marks nothing.
pub const MENU_HOLD: f64 = 1.0;

impl App {
    /// The system's own windows can show: not in the tests and not while a picture is taken (they wait for a click).
    pub fn live(&self) -> bool {
        cfg!(windows) && !cfg!(test) && self.shot.is_none()
    }

    /// Shows the system's menu for these files; false = there is none here, the program's own menu takes its place.
    pub fn system_menu(&mut self, paths: &[PathBuf]) -> bool {
        if !self.live() {
            return false;
        }
        match sys::shell_menu(paths, None, false) {
            Ok(done) => {
                if done {
                    self.reload_keep();
                }
                true
            }
            Err(_) => false,
        }
    }

    /// The menu for the files of the active panel: 0 the program's own, 1 the system's, 2 the system's for the folder.
    pub fn context(&mut self, k: u8) {
        let (a, de) = (self.active, self.de);
        let p = &self.panels[a];
        // the rows are still to come: the menu would be that of the whole folder, not of the file that is meant
        if p.entries.is_empty() && self.x.watch.hint(a, de).is_some() {
            return;
        }
        let local = p.remote.is_none() && p.zip.is_none();
        // the marked files when the cursor is on one of them, else the file under the cursor alone
        let names = match p.cur() {
            Some(e) if !e.selected => Some(e.name.clone()).filter(|n| n != "..").into_iter().collect(),
            _ => p.targets(),
        };
        let paths: Vec<PathBuf> =
            if k == 2 || names.is_empty() { vec![p.dir.clone()] } else { names.iter().map(|n| p.dir.at(n)).collect() };
        if k > 0 && local && self.system_menu(&paths) {
            return;
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        if k < 2 && local {
            return crate::apps::context(self, paths);
        }
        if k < 2 {
            let server = self.panels[a].remote.is_some();
            let items = if server { cmds::CONTEXT_FTP } else { cmds::CONTEXT };
            self.choose_cmd(tr(de, "Datei", "File"), items);
        }
    }

    /// The kinds of new files the system knows, to choose one from.
    pub fn new_menu(&mut self) {
        let de = self.de;
        let title = tr(de, "Neu", "New");
        let p = &self.panels[self.active];
        if p.remote.is_some() || p.zip.is_some() {
            return;
        }
        let kinds = sys::new_kinds();
        if kinds.is_empty() {
            return self.info(
                title,
                tr(de, "Das System nennt keine Arten neuer Dateien.", "The system names no kinds of new files."),
            );
        }
        let labels = kinds.iter().map(|k| format!("{} ({})", k.0, k.1)).collect();
        self.choose(title, labels, move |app, n| app.new_of(&kinds[n].0, &kinds[n].1, &kinds[n].2));
    }

    /// Makes a new file of a kind in the active panel's folder; its name can be typed over at once.
    pub fn new_of(&mut self, kind: &str, ext: &str, data: &[u8]) {
        let a = self.active;
        let stem = kind.replace(['\\', '/', ':', '*', '?', '"', '<', '>', '|'], " ");
        let mut path = self.panels[a].dir.join(format!("{}{ext}", stem.trim()));
        if fs::symlink_metadata(&path).is_ok() {
            path = fsops::free_name(&path);
        }
        // never over a file that is there
        let made = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .and_then(|mut f| io::Write::write_all(&mut f, data));
        if let Err(e) = made {
            return self.error(e);
        }
        let name = path.file_name().unwrap_or_default().text();
        self.reload();
        self.panels[a].resort(Some(name.as_str()));
        self.rename = Some((name, true));
    }

    /// The window to choose the code page the names of the panel's archive are read in.
    pub fn arc_enc(&mut self) {
        let (a, de) = (self.active, self.de);
        let title = tr(de, "Kodierung der Namen im Archiv", "Encoding of the names in the archive");
        let Some((zip, _)) = self.panels[a].zip.clone() else {
            return self.info(
                title,
                tr(
                    de,
                    "Der Befehl gilt für das Archiv, das das Fenster zeigt.",
                    "The command is for the archive the panel shows.",
                ),
            );
        };
        let labels = copydlg::ENC.iter().map(|e| e.0.to_string()).collect();
        self.choose(title, labels, move |app, n| {
            *fsops::ZIP_CP.lock().unwrap() = copydlg::ENC[n].1.map(|cp| (zip.clone(), cp));
            // folders may be named differently now: back to the top of the archive
            let dir = app.panels[a].dir.clone();
            app.goto(a, dir, Some((zip, String::new())), None);
        });
    }
}

/// The list of keys: headings, and below each the keys in one column and what they do in the next.
pub fn keys_table(ui: &mut egui::Ui, text: &str) {
    egui::Grid::new("keys").num_columns(2).spacing([16.0, 4.0]).min_row_height(16.0).max_col_width(330.0).show(
        ui,
        |ui| {
            for line in text.lines() {
                let line = line.replace("  /  ", " / ");
                for part in line.split("      ") {
                    match part.split_once("  ") {
                        Some((key, does)) => {
                            ui.add(egui::Label::new(key).extend());
                            ui.add(egui::Label::new(does).wrap());
                        }
                        None if part == line => {
                            ui.label(egui::RichText::new(part).size(15.0));
                        }
                        None => {
                            ui.label("");
                            ui.label(part);
                        }
                    }
                    ui.end_row();
                }
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::e2e::*;
    use crate::*;
    use egui::{PointerButton, Role};

    #[test]
    fn right_button_marks_or_opens_the_menu() {
        let mut r = Rig::plain("menus-click", &[("a.txt", "1"), ("b.txt", "2")]);
        // as delivered the right button marks
        let at = r.row("b.txt", 0);
        r.mouse(at, PointerButton::Secondary, 1);
        assert_eq!(r.marked(0), ["b.txt"]);
        assert!(r.calm());
        // with the left button marking, the right one opens the menu of the file it is on, and marks nothing
        r.set("operation.markieren_mit_der", "1");
        let at = r.row("a.txt", 0);
        r.mouse(at, PointerButton::Secondary, 1);
        assert!(matches!(&r.app.dlg, Dlg::Choice { title, .. } if title == "Datei"));
        assert_eq!((r.cur(0), r.marked(0)), ("a.txt", vec!["b.txt"]));
        r.key(Key::Escape, NONE);
        // the keys do the same, and the menu of the drive falls back to the list of drives
        r.key(Key::F10, SHIFT);
        assert!(matches!(&r.app.dlg, Dlg::Choice { title, .. } if title == "Datei"));
        r.key(Key::Escape, NONE);
        typed(&mut r, "cm_DriveContextMenu");
        assert!(r.popup());
    }

    #[test]
    fn keys_of_the_trees_the_quick_view_and_the_command_line() {
        let mut r = Rig::plain("menus-keys", &[("a.txt", "eins"), ("sub/", "")]);
        // the tree beside the lists: one, two, none; Shift+Tab goes there and back
        r.key(Key::F8, CTRL | SHIFT);
        assert_eq!(r.app.sep(), 1);
        r.key(Key::Tab, SHIFT);
        assert_eq!((r.app.x.tree_focus, r.app.active), (Some(0), 0));
        r.key(Key::Tab, SHIFT);
        assert_eq!((r.app.x.tree_focus, r.app.active), (None, 0));
        r.key(Key::F8, CTRL | SHIFT);
        r.key(Key::F8, CTRL | SHIFT);
        assert_eq!(r.app.sep(), 0);
        // without such a tree Shift+Tab changes the panel as Tab does
        r.key(Key::Tab, SHIFT);
        assert_eq!(r.app.active, 1);
        r.key(Key::Tab, NONE);
        r.key(Key::Q, CTRL | SHIFT);
        assert!(r.app.x.sepq);
        r.key(Key::Q, CTRL | SHIFT);
        assert!(!r.app.x.sepq);

        // the command line, clicked into
        typed(&mut r, "cd sub");
        typed(&mut r, "cd..");
        let line = r.find(Role::TextInput, "", 0).unwrap().1.center();
        r.mouse(line, PointerButton::Primary, 1);
        r.text("eins zwei  drei");
        r.key(Key::Home, NONE);
        r.key(Key::T, CTRL);
        assert_eq!(r.app.cmdline, "zwei  drei");
        r.key(Key::End, NONE);
        r.key(Key::T, CTRL);
        r.key(Key::W, CTRL);
        assert_eq!(r.app.cmdline, "zwei  ");
        r.key(Key::Y, CTRL);
        assert_eq!(r.app.cmdline, "");
        r.key(Key::E, CTRL);
        assert_eq!(r.app.cmdline, "cd..");
        r.key(Key::Home, NONE);
        r.key(Key::K, CTRL);
        assert_eq!(r.app.cmdline, "");
        assert_eq!(cut_word_right("a b", 9), "a b");

        // the help names every key in both languages, and no brand
        for t in [KEYS_DE, KEYS_EN] {
            assert!(t.lines().count() > 80 && !t.contains("(ZIP)") && !t.to_lowercase().contains("commander"));
        }
        r.key(Key::Escape, NONE);
        r.key(Key::F1, NONE);
        assert!(r.info().1.contains("Strg+Umschalt+F8"));
    }

    #[test]
    fn archive_names_in_a_chosen_code_page() {
        let mut r = Rig::plain("menus-enc", &[("a.txt", "1")]);
        let zp = r.p("u.zip");
        let mut w = zip::ZipWriter::new(fs::File::create(&zp).unwrap());
        w.start_file("fXr.txt", zip::write::SimpleFileOptions::default()).unwrap();
        io::Write::write_all(&mut w, b"inhalt").unwrap();
        w.finish().unwrap();
        // the X becomes the u with dots of the Western code page, in both places the name stands
        let mut b = fs::read(&zp).unwrap();
        let at: Vec<usize> = (0..b.len() - 7).filter(|i| &b[*i..*i + 7] == b"fXr.txt").collect();
        assert_eq!(at.len(), 2);
        at.iter().for_each(|i| b[i + 1] = 0xFC);
        fs::write(&zp, b).unwrap();

        // outside an archive the command only says what it is for
        typed(&mut r, "cm_ChangeArchiveEncoding");
        assert!(matches!(r.app.dlg, Dlg::Info { .. }));
        r.key(Key::Escape, NONE);
        let dir = r.dir(0);
        r.app.goto(0, dir, Some((zp.clone(), String::new())), None);
        r.settle();
        assert!(!r.names(0).contains(&"für.txt"), "{:?}", r.names(0));
        typed(&mut r, "cm_ChangeArchiveEncoding");
        r.click(Role::Button, "1252 Westeuropa", 0);
        assert_eq!(r.names(0), ["..", "für.txt"]);
        assert_eq!(fsops::read_head(&zp, Some("für.txt"), 100).unwrap(), b"inhalt");
        // and back to the names as the archive has them
        typed(&mut r, "cm_ChangeArchiveEncoding");
        r.click(Role::Button, "Auto-Erkennung", 0);
        assert!(!r.names(0).contains(&"für.txt"));
        assert!(fsops::ZIP_CP.lock().unwrap().is_none());
    }

    #[test]
    fn commands_with_words_behind_them() {
        let files =
            [("a.txt", "1"), ("b.txt", "2"), ("list.txt", "\"b.txt\"\r\nnope.txt\r\n"), ("none.txt", "nope.txt\r\n")];
        let mut r = Rig::plain("menus-args", &files);
        // a list that names nothing: an error, or silence with the 0
        typed(&mut r, "LOADLIST0 none.txt");
        typed(&mut r, "LOADLIST0 missing.txt");
        assert!(r.calm());
        typed(&mut r, "LOADLIST none.txt");
        assert!(matches!(r.app.dlg, Dlg::Info { .. }));
        r.key(Key::Escape, NONE);
        typed(&mut r, "LOADLIST0 \"list.txt\"");
        assert_eq!(r.names(0), ["..", "b.txt"]);
        r.go(0, "");

        // saved settings of the rename tool: "==" renames at once and closes the window
        renamer::store(&mut r.app.set, "neu", &renamer::Rule { name: "x[N]".into(), ..Default::default() });
        r.on("a.txt");
        typed(&mut r, "MULTIRENAME ==neu");
        r.wait();
        assert!(r.calm() && r.has("xa.txt") && !r.has("a.txt"), "{:?}", r.names(0));
        // "=" renames and leaves the window open; settings that are missing rename nothing
        r.on("b.txt");
        typed(&mut r, "MULTIRENAME =neu");
        r.wait();
        assert!(matches!(r.app.dlg, Dlg::Tool(_)) && r.has("xb.txt"));
        r.key(Key::Escape, NONE);
        r.on("xb.txt");
        typed(&mut r, "MULTIRENAME =fehlt");
        assert!(matches!(r.app.dlg, Dlg::Info { .. }) && r.has("xb.txt"));
        r.key(Key::Escape, NONE);

        // attributes at once, and the window filled in
        let locked = |r: &Rig| fs::metadata(r.p("xb.txt")).unwrap().permissions().readonly();
        typed(&mut r, "OPENATTRIBUTES =+r");
        r.wait();
        assert!(r.calm() && locked(&r));
        typed(&mut r, "OPENATTRIBUTES =-r");
        r.wait();
        assert!(!locked(&r));
        typed(&mut r, "OPENATTRIBUTES +r");
        assert!(matches!(r.app.dlg, Dlg::Tool(_)) && !locked(&r));
        r.key(Key::Escape, NONE);

        // the language: German by its file, the built-in one without a file
        typed(&mut r, "OPENLANGUAGEFILE");
        assert!(!r.app.de);
        typed(&mut r, "OPENLANGUAGEFILE deutsch.lng");
        assert!(r.app.de);
    }

    #[test]
    fn new_file_of_a_kind_and_the_window_of_the_quick_view() {
        let mut r = Rig::new("menus-new", &[("a.txt", "eins")]);
        r.app.new_of("Text: Dokument", ".txt", b"x");
        r.settle();
        assert_eq!(fs::read(r.p("Text  Dokument.txt")).unwrap(), b"x");
        assert_eq!(r.cur(0), "Text  Dokument.txt");
        assert!(r.app.rename.is_some());
        r.key(Key::Escape, egui::Modifiers::NONE);
        // a second one never lands on the first
        r.app.new_of("Text: Dokument", ".txt", b"y");
        r.settle();
        assert_eq!(fs::read(r.p("Text  Dokument (2).txt")).unwrap(), b"y");
        assert_eq!(fs::read(r.p("Text  Dokument.txt")).unwrap(), b"x");
        r.key(Key::Escape, egui::Modifiers::NONE);

        // the quick view in its own window follows the cursor and replaces the one in the panel
        r.app.command("cm_SeparateQuickView");
        r.settle();
        assert!(r.app.x.sepq && r.app.quick.is_none());
        r.app.panels[0].resort(Some("a.txt"));
        r.settle();
        assert!(r.app.qcache.as_ref().is_some_and(|q| q.v.lines() == ["eins"]));
        r.app.command("cm_SeparateQuickView");
        r.settle();
        assert!(!r.app.x.sepq);
    }
}
