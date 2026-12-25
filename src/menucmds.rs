//! The commands of the menus that main.rs does not handle itself: `run_more` gives each to the window or the part of the
//! program that does it. What has no menu entry is in cmds.rs.
use super::{
    assoc, attrdlg, cmds, cmpdlg, egui, fsops, mech, picks, renamer, syncdlg, tools, tr, App, Ask, Cmd, Dlg, Panel,
    Path, PathBuf,
};
use crate::raw::{At, Raw};
use std::collections::HashSet;
use std::io::Write;

/// What the file commands of the active side need, read once when the command starts.
struct Scope {
    a: usize,
    de: bool,
    dir: PathBuf,
    names: Vec<String>,
    cur: Option<String>,
    branch_text: &'static str,
}

/// Prints the file under the cursor (choice 0) or the list of the panel (any other choice).
fn print_chosen(app: &mut App, n: usize, file: Option<PathBuf>, list: &str) {
    let made = if n == 0 {
        let Some(f) = file else {
            app.cur_file();
            return;
        };
        Ok(f)
    } else {
        crate::ftptemp::hand_out("list.txt", list.as_bytes())
    };
    if let Err(e) = made.and_then(|f| fsops::print(&f)) {
        app.error(e);
    }
}

impl App {
    /// The plain file under the cursor; none = a message says so.
    pub fn cur_file(&mut self) -> Option<PathBuf> {
        let p = &self.panels[self.active];
        let f = p.cur().filter(|e| !e.is_dir && p.zip.is_none() && p.remote.is_none()).map(|e| p.dir.at(&e.name));
        if f.is_none() {
            let (title, text) = (
                tr(self.de, "Datei", "File"),
                tr(self.de, "Bitte den Cursor auf eine Datei stellen.", "Please put the cursor on a file."),
            );
            self.info(title, text);
        }
        f
    }

    /// The other panel's folder as a target; none (with a message) while it shows an archive or a server.
    pub fn other_dir(&mut self) -> Option<PathBuf> {
        let p = &self.panels[1 - self.active];
        if p.zip.is_some() || p.remote.is_some() {
            let text = tr(
                self.de,
                "Das andere Fenster muss dafür einen normalen Ordner zeigen.",
                "The other panel must show a plain folder for this.",
            );
            self.info(tr(self.de, "Ziel", "Target"), text);
            return None;
        }
        Some(p.dir.clone())
    }

    pub fn input_more(&mut self, ask: Ask, text: &str) {
        let (a, de) = (self.active, self.de);
        let dir = self.panels[a].dir.clone();
        match ask {
            Ask::SelToFile => self.selection_file_written(a, &dir, text),
            Ask::SelFromFile => self.selection_file_read(a, &dir, text, de),
            #[cfg(any(windows, target_os = "macos"))]
            Ask::Net(connect) => self.net_address(connect, text, de),
            Ask::FtpMkDir => self.ftp_mkdir(a, text),
            Ask::FtpChmod => self.ftp_chmod(a, text),
            Ask::FtpMove => self.ftp_move(a, text),
            Ask::FtpRaw => self.ftp_raw(text),
            Ask::ArcNew(folder) => self.arc_new(folder, text),
            other => self.input_cmds(other, text),
        }
    }

    /// The names of the marked files go into a new file of the folder `dir`; an existing file stays.
    fn selection_file_written(&mut self, a: usize, dir: &Path, text: &str) {
        if text.is_empty() {
            return;
        }
        let marked: Vec<&str> = self.panels[a].entries.iter().filter(|e| e.selected).map(|e| e.name.as_str()).collect();
        // an existing file is never replaced
        let made = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dir.at(text))
            .and_then(|mut f| f.write_all((marked.join("\n") + "\n").as_bytes()));
        match made {
            Ok(()) => self.reload_keep(),
            Err(e) => self.error(format!("{text}\n{e}")),
        }
    }

    /// Marks the files of panel `a` whose names the file `text` in the folder `dir` lists.
    fn selection_file_read(&mut self, a: usize, dir: &Path, text: &str, de: bool) {
        let listed = match fsops::read_head(&dir.at(text), None, 4 << 20) {
            Ok(b) => cmds::list_text(&b),
            Err(e) => return self.error(format!("{text}\n{e}")),
        };
        let want: HashSet<&str> = listed.lines().map(str::trim).collect();
        let mut hit = false;
        for e in &mut self.panels[a].entries {
            if e.name != ".." && want.contains(e.name.as_str()) {
                e.selected = true;
                hit = true;
            }
        }
        if !hit {
            let (title, text) = (tr(de, "Markieren", "Mark"), tr(de, "Keine Dateien gefunden!", "No files found!"));
            self.info(title, text);
        }
    }

    #[cfg(any(windows, target_os = "macos"))]
    fn net_address(&mut self, connect: bool, text: &str, de: bool) {
        // the text becomes an argument of a system command: never an option
        if text.is_empty() || text.starts_with('-') {
            return self.error(tr(de, "Ungültige Adresse", "Invalid address"));
        }
        if let Err(e) = fsops::net_drive(connect, text) {
            self.error(e);
        }
    }

    pub fn run_more(&mut self, c: Cmd, ctx: &egui::Context) {
        let (a, o, de) = (self.active, 1 - self.active, self.de);
        let dir = self.panels[a].dir.clone();
        let names = self.panels[a].targets();
        let cur = self.panels[a].cur().filter(|e| e.name != "..").map(|e| e.name.clone());
        let branch_text = tr(
            de,
            "Das geht in der Ansicht \"Alle Dateien ohne Unterverzeichnisse\" nicht.",
            "This does not work in the branch view.",
        );
        let s = Scope { a, de, dir, names, cur, branch_text };
        match c {
            Cmd::Attr => self.attr_dialog(s),
            Cmd::TestZip => self.test_zip(s),
            Cmd::Diff => cmpdlg::start(self),
            Cmd::Assoc => assoc::open_system(self),
            Cmd::InternalAssoc => assoc::open_list(self),
            Cmd::OpenWith => self.open_with_cmd(),
            Cmd::Note => attrdlg::open_comment(self),
            Cmd::Print => self.print_choice(s),
            Cmd::Split => attrdlg::open_work(self, attrdlg::Work::Split),
            Cmd::Combine => attrdlg::open_work(self, attrdlg::Work::Combine),
            Cmd::Decode => attrdlg::open_work(self, attrdlg::Work::Decode),
            Cmd::Encode => attrdlg::open_work(self, attrdlg::Work::Encode),
            Cmd::MultiRename => self.multi_rename(s),
            Cmd::SumMake => self.sum_make(s),
            Cmd::SumCheck => {
                let Some(f) = self.cur_file() else { return };
                attrdlg::open_check(self, f);
            }
            Cmd::SelSave => {
                let p = &mut self.panels[a];
                p.saved = p.entries.iter().filter(|e| e.selected).map(|e| e.name.clone()).collect();
            }
            Cmd::SelRestore => {
                let p = &mut self.panels[a];
                let saved: HashSet<&String> = p.saved.iter().collect();
                for e in &mut p.entries {
                    e.selected = saved.contains(&e.name);
                }
            }
            Cmd::SelToFile => self.selection_to_file(s),
            Cmd::SelFromFile => self.selection_from_file(s),
            Cmd::CopyDetails => self.copy_details(&s, ctx),
            Cmd::CmpDirs => self.compare_dirs(de, false),
            Cmd::CmpHide => self.compare_dirs(de, true),
            Cmd::CdTree => self.tool(picks::TreeWin::new(&s.dir, self.hidden)),
            Cmd::VolLabel => {
                if !self.in_zip() {
                    attrdlg::open_label(self);
                }
            }
            Cmd::SysInfo => self.tool(picks::SysWin::new()),
            Cmd::Sync => {
                let arg = self.x.arg.take().unwrap_or_default();
                syncdlg::open(self, &arg);
            }
            Cmd::Hotlist => self.dlg = Dlg::Hot(None),
            Cmd::Branch => self.toggle_branch(a),
            Cmd::Transfers => self.bg_open = true,
            #[cfg(all(unix, not(target_os = "macos")))]
            Cmd::NetMap => super::net::open(self),
            #[cfg(all(unix, not(target_os = "macos")))]
            Cmd::NetUnmap => self.net_leave(),
            #[cfg(any(windows, target_os = "macos"))]
            Cmd::NetMap => self.net_drive(de, true),
            #[cfg(any(windows, target_os = "macos"))]
            Cmd::NetUnmap => self.net_drive(de, false),
            Cmd::Share => self.share_folder(s, true),
            Cmd::Unshare => self.share_folder(s, false),
            Cmd::FtpList => self.ftp_list_window(None),
            Cmd::FtpNew => self.ftp_quick_window(),
            Cmd::FtpOff => self.ftp_off_cmd(),
            Cmd::Mode(m) => self.set_mode(a, m),
            Cmd::Tree => self.toggle_tree(a),
            Cmd::Quick => self.toggle_quick(o),
            Cmd::Vertical => {
                self.vertical ^= true;
                self.save_conf();
            }
            Cmd::NewTab => {
                let copy = self.panels[a].clone();
                self.tab_add(a, copy, true);
            }
            Cmd::CloseTabs => self.close_other_tabs_cmd(a, de),
            Cmd::CloseTab => self.close_tab(a),
            Cmd::Tab(d) => self.step_tab(a, d),
            Cmd::Options => self.conf_open("layout"),
            Cmd::EditBar => self.bar_edit(0),
            Cmd::SavePos => self.save_position(ctx, de),
            Cmd::EditStart => self.fav_edit(false),
            Cmd::Start(k) => {
                if let Some(f) = self.starts.get(k).cloned() {
                    self.fav_run(&f, false);
                }
            }
            _ => self.run_cmds(c, ctx),
        }
    }

    fn attr_dialog(&mut self, s: Scope) {
        let arg = self.x.arg.take().unwrap_or_default();
        if self.in_zip() {
            return;
        }
        attrdlg::open_attr(self, s.names.iter().map(|n| s.dir.at(n)).collect(), &arg);
    }

    fn test_zip(&mut self, s: Scope) {
        let conf = self.pack_conf();
        let mut zips: Vec<PathBuf> = match &self.panels[s.a].zip {
            Some((z, _)) => vec![z.clone()],
            None => s.names.iter().map(|n| s.dir.at(n)).filter(|p| p.is_file() && conf.kind_at(p).is_some()).collect(),
        };
        if zips.is_empty() {
            return self.info(
                "ZIP",
                tr(s.de, "Bitte den Cursor auf ein Archiv stellen.", "Please put the cursor on an archive."),
            );
        }
        zips.reverse();
        self.test_arcs(zips, String::new());
    }

    fn open_with_cmd(&mut self) {
        let Some(f) = self.cur_file() else { return };
        let dir = f.parent().map(|p| p.to_path_buf()).unwrap_or_default();
        let name = f.file_name().unwrap_or_default().text();
        if !assoc::open_with(self, &dir, &name) {
            assoc::system_open_with(self, &f);
        }
    }

    fn multi_rename(&mut self, s: Scope) {
        let arg = self.x.arg.take().unwrap_or_default();
        if self.in_zip() || self.panels[s.a].remote.is_some() {
            return;
        }
        let items = renamer::items(&self.panels[s.a], &s.names);
        renamer::open(self, items, &arg);
    }

    /// Print: the file under the cursor or the list of the panel, chosen in a small window.
    fn print_choice(&mut self, s: Scope) {
        if self.in_zip() {
            return;
        }
        let file = s.cur.as_ref().map(|n| s.dir.at(n)).filter(|f| f.is_file());
        let mut list = self.panels[s.a].shown() + "\n\n";
        for e in self.panels[s.a].entries.iter().filter(|e| e.name != "..") {
            let size = if e.is_dir { "<DIR>".to_string() } else { mech::thousands(e.size, &self.opts.fmt) };
            list += &format!("{}\t{size}\t{}\n", e.name, e.date);
        }
        self.dlg = Dlg::Choice {
            title: tr(s.de, "Drucken", "Print").into(),
            options: vec![
                tr(s.de, "Datei unter dem Cursor", "File under the cursor").into(),
                tr(s.de, "Dateiliste", "File list").into(),
            ],
            then: Some(Box::new(move |app: &mut App, n: usize| print_chosen(app, n, file, &list))),
        };
    }

    fn sum_make(&mut self, s: Scope) {
        if self.in_zip() {
            return;
        }
        let title = tr(s.de, "Prüfsummen erzeugen", "Create checksums");
        if self.panels[s.a].branch {
            return self.info(title, s.branch_text);
        }
        attrdlg::open_sum(self, s.names, s.dir);
    }

    fn selection_to_file(&mut self, s: Scope) {
        if self.in_zip() {
            return;
        }
        let title = tr(s.de, "Markierung in Datei speichern", "Save selection to file");
        if !self.panels[s.a].entries.iter().any(|e| e.selected) {
            return self.info(title, tr(s.de, "Keine Dateien markiert!", "No files marked!"));
        }
        let label = tr(s.de, "Dateiname (in diesem Verzeichnis):", "File name (in this folder):");
        self.input(Ask::SelToFile, title, label.into(), tr(s.de, "auswahl.txt", "selection.txt").into());
    }

    fn selection_from_file(&mut self, s: Scope) {
        if self.in_zip() {
            return;
        }
        let name = s.cur.filter(|n| s.dir.at(n).is_file()).unwrap_or(tr(s.de, "auswahl.txt", "selection.txt").into());
        let label = tr(s.de, "Datei mit einem Namen pro Zeile:", "File with one name per line:");
        self.input(
            Ask::SelFromFile,
            tr(s.de, "Markierung aus Datei laden", "Load selection from file"),
            label.into(),
            name,
        );
    }

    fn copy_details(&self, s: &Scope, ctx: &egui::Context) {
        let lines: Vec<String> = self.panels[s.a]
            .entries
            .iter()
            .filter(|e| s.names.contains(&e.name))
            .map(|e| {
                let size = if e.is_dir && !e.sized { "<DIR>".to_string() } else { e.size.to_string() };
                format!("{}\t{size}\t{}\t{}", e.name, e.date, e.attr)
            })
            .collect();
        ctx.copy_text(lines.join("\n"));
    }

    /// Compares the two panels' files; the differing ones get marked, and `hide` also takes the equal ones out.
    fn compare_dirs(&mut self, de: bool, hide: bool) {
        if self.panels.iter().any(|p| p.tree.is_some()) {
            return;
        }
        let files = |p: &Panel| -> Vec<(String, u64, i64)> {
            let f = p.entries.iter().filter(|e| !e.is_dir);
            f.map(|e| (e.name.clone(), e.size, e.mtime)).collect()
        };
        let (ml, mr, same) = tools::dir_diff(&files(&self.panels[0]), &files(&self.panels[1]));
        if ml.is_empty() && mr.is_empty() {
            let text = tr(de, "Die beiden Verzeichnisse sehen identisch aus!", "The two directories look identical!");
            return self.info(tr(de, "Verzeichnisse vergleichen", "Compare directories"), text);
        }
        for (i, marks) in [ml, mr].into_iter().enumerate() {
            let marks: HashSet<String> = marks.into_iter().collect();
            let gone: HashSet<&str> = same.iter().map(|s| if i == 0 { s.0.as_str() } else { s.1.as_str() }).collect();
            self.mark_panel(i, &marks, &gone, hide);
        }
    }

    /// Marks the differing files of panel `i`; with `hide`, the equal ones leave its list.
    fn mark_panel(&mut self, i: usize, marks: &HashSet<String>, gone: &HashSet<&str>, hide: bool) {
        let p = &mut self.panels[i];
        if hide {
            // the equal files leave the lists until the next reread
            p.entries.retain(|e| e.is_dir || !gone.contains(e.name.as_str()));
            p.cursor = p.cursor.min(p.entries.len().saturating_sub(1));
            p.top = 0;
            p.reveal();
        }
        for e in &mut p.entries {
            e.selected = !e.is_dir && marks.contains(&e.name);
        }
    }

    fn toggle_branch(&mut self, a: usize) {
        let on = !self.panels[a].branch;
        if on && (self.panels[a].tree.is_some() || self.panels[a].zip.is_none() && self.in_zip()) {
            return;
        }
        self.panels[a].branch = on;
        self.panels[a].x.branch_of.clear();
        self.panels[a].x.feed.clear();
        self.panels[a].top = 0;
        self.rename = None;
        self.reload();
    }

    #[cfg(any(windows, target_os = "macos"))]
    fn net_drive(&mut self, de: bool, connect: bool) {
        if cfg!(windows) {
            // Windows brings its own window for this
            if let Err(e) = fsops::net_drive(connect, "") {
                self.error(e);
            }
            return;
        }
        let (title, label) = if connect {
            (
                tr(de, "Netzlaufwerk verbinden", "Connect network drive"),
                tr(
                    de,
                    "Adresse der Freigabe (zum Beispiel smb://server/freigabe):",
                    "Address of the share (for example smb://server/share):",
                ),
            )
        } else {
            (
                tr(de, "Netzlaufwerk trennen", "Disconnect network drive"),
                tr(de, "Adresse oder Ordner der verbundenen Freigabe:", "Address or folder of the connected share:"),
            )
        };
        self.input(Ask::Net(connect), title, label.into(), String::new());
    }

    fn share_folder(&mut self, s: Scope, on: bool) {
        if self.in_zip() {
            return;
        }
        let de = s.de;
        let path = s.cur.map(|n| s.dir.at(n)).filter(|f| f.is_dir()).unwrap_or(s.dir);
        let own_page = cfg!(any(windows, target_os = "macos"));
        let question = match (own_page, on) {
            (true, _) => tr(
                de,
                "Das System zeigt dafür seine eigene Freigabe-Seite. Öffnen?",
                "The system shows its own sharing page for this. Open it?",
            ),
            (false, true) => tr(de, "Diesen Ordner im Netzwerk freigeben?", "Share this folder on the network?"),
            (false, false) => tr(de, "Die Freigabe dieses Ordners beenden?", "Stop sharing this folder?"),
        };
        self.dlg = Dlg::Confirm {
            title: tr(de, "Netzwerkfreigabe", "Network share").into(),
            text: format!("{}\n\n{question}", path.display()),
            yes: Some(Box::new(move |app: &mut App| {
                if let Err(e) = fsops::share(on, &path, de) {
                    app.error(e);
                }
            })),
        };
    }

    fn set_mode(&mut self, a: usize, m: u8) {
        let p = &mut self.panels[a];
        // the cursor's row becomes the first one: it is on screen in every style
        (p.mode, p.tree, p.grid, p.top) = (m, None, (0, 0, 0), p.cursor);
        if p.sort.0 >= 10 {
            p.sort = (0, false);
        }
        self.rename = None;
        self.reload();
        self.save_conf();
    }

    fn toggle_quick(&mut self, o: usize) {
        self.x.sepq = false;
        self.quick = if self.quick.is_some() { None } else { Some(o) };
        self.qcache = None;
    }
}
