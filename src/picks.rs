//! Windows to choose from or to read: the command chooser ("Befehl wählen"), the folder tree
//! ("Verzeichnisbaum"), the system information and the version information of a program file.
use super::more;
use super::{
    drive_index, egui, fastsearch, form, fsops, mech, sys, tr, vec2, views, App, Arc, Duration, Key, Mutex, Path,
    PathBuf, Sense, Tree,
};
use crate::more::Tip as _;
use crate::picks_data::{Row, GROUPS};
use crate::raw::{At, Raw};
use std::process::Command;
use std::sync::atomic::{
    AtomicBool,
    Ordering::{Acquire, Relaxed, Release},
};
use std::time::SystemTime;
use std::{fs, io};

/// "Befehl wählen": the commands by group, a filter, OK and Abbrechen; a double click takes one.
pub struct CmdPick {
    /// 0 = all groups, else the group + 1
    cat: usize,
    filter: String,
    sel: Option<&'static str>,
    then: Option<PickDone>,
}

/// The callback that gets the name of the command taken.
type PickDone = Box<dyn FnOnce(&mut App, &str)>;

/// Opens the chooser; the name of the command taken goes to `then`.
pub fn pick_command(app: &mut App, then: impl FnOnce(&mut App, &str) + 'static) {
    app.tool(CmdPick { cat: 0, filter: String::new(), sel: None, then: Some(Box::new(then)) });
}

enum Line {
    Head(String),
    Cmd(Row),
}

/// The lines of the list: a heading per group (under "Alle" only), then the commands that fit the filter.
fn cmd_lines(cat: usize, filter: &str, de: bool) -> Vec<Line> {
    let f = filter.trim().to_lowercase();
    let mut v = Vec::new();
    for (i, (name_de, name_en, rows)) in GROUPS.iter().enumerate() {
        if cat != 0 && cat != i + 1 {
            continue;
        }
        let hits: Vec<Row> =
            rows.iter().copied().filter(|r| [r.0, r.1, r.2].iter().any(|s| s.to_lowercase().contains(&f))).collect();
        if hits.is_empty() {
            continue;
        }
        if cat == 0 {
            v.push(Line::Head(tr(de, name_de, name_en).to_string()));
        }
        v.extend(hits.into_iter().map(Line::Cmd));
    }
    v
}

impl form::Tool for CmdPick {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        let de = app.de;
        let lines = cmd_lines(self.cat, &self.filter, de);
        let cmds: Vec<&'static str> = lines
            .iter()
            .filter_map(|l| match l {
                Line::Cmd(r) => Some(r.0),
                Line::Head(_) => None,
            })
            .collect();
        let (mut cat, mut filter, mut sel) = (self.cat, self.filter.clone(), self.sel);
        let (mut ok, mut cancel) = (enter, false);
        let down = ctx.input(|i| i.key_pressed(Key::ArrowDown));
        let up = ctx.input(|i| i.key_pressed(Key::ArrowUp));
        // the names need more room with a big font
        let scale = app.opts.m.scale.max(1.0);
        let (x, width) = (CMD_X * scale, 630.0 * scale);
        let closed = form::window(ctx, "cmdpick", tr(de, "Befehl wählen", "Choose command"), width, |ui| {
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.label(tr(de, "Kategorie:", "Category:"));
                    category_list(ui, de, &mut cat);
                });
                ui.vertical(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(x, 16.0), Sense::hover());
                    let at = |x: f32| egui::Rect::from_min_size(r.min + vec2(x, 0.0), r.size());
                    ui.put(at(4.0), left(tr(de, "Befehl:", "Command:")));
                    ui.put(at(x), left(tr(de, "Beschreibung:", "Description:")));
                    arrow_step(&mut sel, &cmds, down, up);
                    command_rows(ui, de, x, &lines, &mut sel, &mut ok);
                });
            });
            ui.horizontal(|ui| {
                ui.label(tr(de, "Filter:", "Filter:"));
                ui.add(egui::TextEdit::singleline(&mut filter).desired_width(300.0));
            });
            more::buttons(ui, |ui| {
                ok |= more::push(ui, "OK");
                cancel = more::push(ui, tr(de, "Abbrechen", "Cancel"));
            });
        });
        self.cat = cat;
        self.filter = filter;
        self.sel = sel;
        if closed || cancel {
            return false;
        }
        // a command the filter hides is not taken
        if let Some(name) = sel.filter(|s| ok && cmds.contains(s)) {
            if let Some(then) = self.then.take() {
                then(app, name);
            }
            return false;
        }
        true
    }
}

/// The categories of the commands: "All" first, then the groups.
fn category_list(ui: &mut egui::Ui, de: bool, cat: &mut usize) {
    more::sheet(ui, |ui| {
        ui.set_width(165.0);
        egui::ScrollArea::vertical().id_salt("cmd_cats").max_height(255.0).show(ui, |ui| {
            let all = std::iter::once(tr(de, "Alle", "All")).chain(GROUPS.iter().map(|g| tr(de, g.0, g.1)));
            for (i, n) in all.enumerate() {
                if ui.selectable_label(*cat == i, n).clicked() {
                    *cat = i;
                }
            }
        })
    });
}

/// The arrow keys step through the commands in the list.
fn arrow_step(sel: &mut Option<&'static str>, cmds: &[&'static str], down: bool, up: bool) {
    if !(down || up) {
        return;
    }
    let at = cmds.iter().position(|c| Some(*c) == *sel);
    let next = match (at, down) {
        (Some(n), true) => (n + 1).min(cmds.len().saturating_sub(1)),
        (Some(n), false) => n.saturating_sub(1),
        (None, _) => 0,
    };
    *sel = cmds.get(next).copied();
}

/// Where the description of a command starts in its row, with a normal font.
const CMD_X: f32 = 190.0;

/// A label at the left edge of the place it is put in.
fn left(text: &str) -> impl egui::Widget + '_ {
    move |ui: &mut egui::Ui| {
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.add(egui::Label::new(text).truncate().selectable(false))
        })
        .inner
    }
}

/// One command with its description, which starts at `x`.
fn command_row(ui: &mut egui::Ui, de: bool, x: f32, row: &Row, sel: &mut Option<&'static str>, ok: &mut bool) {
    let (name, de_t, en_t) = row;
    let r = ui.add(egui::Button::selectable(*sel == Some(*name), *name));
    ui.put(r.rect.with_min_x(r.rect.left() + x - 4.0), left(tr(de, de_t, en_t)));
    if r.clicked() {
        *sel = Some(*name);
    }
    if r.double_clicked() {
        *sel = Some(*name);
        *ok = true;
    }
}

/// The rows of the command list: a click picks a command, a double click takes it.
fn command_rows(ui: &mut egui::Ui, de: bool, x: f32, lines: &[Line], sel: &mut Option<&'static str>, ok: &mut bool) {
    more::sheet(ui, |ui| {
        let high = ui.spacing().interact_size.y;
        let area = egui::ScrollArea::vertical().id_salt("cmd_list").max_height(255.0).auto_shrink([false, false]);
        area.show_rows(ui, high, lines.len(), |ui, range| {
            for line in &lines[range] {
                match line {
                    Line::Head(h) => {
                        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), high), Sense::hover());
                        ui.put(r, left(h));
                        let line = egui::Stroke::new(1.0, more::pal().edge);
                        ui.painter().hline(r.x_range(), r.bottom() - 1.0, line);
                    }
                    Line::Cmd(row) => command_row(ui, de, x, row, sel, ok),
                }
            }
        })
    });
}

/// "Verzeichnisbaum" (Alt+F10): the folders of a drive, a quick search, Everything when it is there,
/// a re-read with F2, printing. Enter or OK opens the folder under the cursor in the active panel.
pub struct TreeWin {
    pub(crate) tree: Tree,
    /// index of the drive in `fsops::drives()`
    drive: usize,
    quick: String,
    everything: bool,
    have_es: bool,
    scan: Option<Scan>,
}

/// A re-read of a folder tree in a thread: the folders found so far, and the flags of Pause,
/// Abbrechen and the end of the read.
struct Scan {
    root: PathBuf,
    found: Arc<Mutex<Vec<PathBuf>>>,
    pause: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
}

/// Reads the folders below `root` in a thread: with Everything when `es` is given, else by walking.
fn start_scan(root: PathBuf, es: Option<PathBuf>, hidden: bool) -> Scan {
    let s = Scan {
        root: root.clone(),
        found: Arc::default(),
        pause: Arc::default(),
        stop: Arc::default(),
        done: Arc::default(),
    };
    let (found, pause, stop, done) = (s.found.clone(), s.pause.clone(), s.stop.clone(), s.done.clone());
    std::thread::spawn(move || {
        match es {
            Some(es) => {
                let list = es_folders(&es, &root);
                if let Ok(mut f) = found.lock() {
                    f.extend(list);
                }
            }
            None => walk(&root, hidden, &found, &pause, &stop),
        }
        done.store(true, Release);
    });
    s
}

impl TreeWin {
    pub fn new(dir: &Path, hidden: bool) -> TreeWin {
        let drive = drive_index(dir, &fsops::drives()).unwrap_or(0);
        TreeWin {
            tree: Tree::new(dir, hidden),
            drive,
            quick: String::new(),
            everything: false,
            have_es: fastsearch::es_exe().is_some(),
            scan: None,
        }
    }

    /// Re-reads the whole tree below its top folder; Everything when it is ticked and found.
    fn rescan_root(&mut self, hidden: bool) {
        let root = self.tree.rows.first().map(|r| r.0.clone()).unwrap_or_default();
        let es = if self.everything { fastsearch::es_exe() } else { None };
        self.scan = Some(start_scan(root, es, hidden));
    }

    /// The window of a re-read: the count of folders, Pause and Abbrechen. True = keep it open.
    fn scan_ui(&mut self, de: bool, ctx: &egui::Context) -> bool {
        let Some(s) = &self.scan else {
            return false;
        };
        let n = s.found.lock().map_or(0, |f| f.len());
        let paused = s.pause.load(Relaxed);
        let (mut toggle, mut abort) = (false, false);
        let closed = form::window(ctx, "treescan", tr(de, "Verzeichnisbaum", "Folder tree"), 300.0, |ui| {
            ui.label(format!("{} {n}", tr(de, "Verzeichnisse gelesen:", "Folders read:")));
            more::buttons(ui, |ui| {
                toggle = ui.button(if paused { tr(de, "Weiter", "Resume") } else { "Pause" }).clicked();
                abort = more::push(ui, tr(de, "Abbrechen", "Cancel"));
            });
        });
        ctx.request_repaint_after(Duration::from_millis(100));
        let Some(s) = &self.scan else {
            return false;
        };
        if toggle {
            s.pause.store(!paused, Relaxed);
        }
        if abort || closed {
            // what was read so far is dropped; the tree stays as it was
            s.stop.store(true, Relaxed);
            self.scan = None;
            return true;
        }
        if s.done.load(Acquire) {
            let list = s.found.lock().map(|f| f.clone()).unwrap_or_default();
            let at = self.tree.rows.get(self.tree.cur).map(|r| r.0.clone());
            self.tree = tree_of(&s.root, list, at.as_deref());
            self.scan = None;
        }
        true
    }

    /// The folders of the tree as lines, indented by depth, printed by the system.
    fn print(&self) -> io::Result<()> {
        let text: String = self
            .tree
            .rows
            .iter()
            .map(|(p, depth, _)| {
                let name = p.file_name().map_or_else(|| p.text(), |n| n.text());
                format!("{}{}\r\n", "    ".repeat(*depth), name)
            })
            .collect();
        fsops::print(&crate::ftptemp::hand_out("verzeichnisbaum.txt", text.as_bytes())?)
    }
}

impl form::Tool for TreeWin {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        let de = app.de;
        let hidden = app.hidden;
        if self.scan.is_some() {
            return self.scan_ui(de, ctx);
        }
        let drives = fsops::drives();
        let labels = drive_labels(&drives);
        let items: Vec<&str> = labels.iter().map(String::as_str).collect();
        let ctrl_enter = ctx.input(|i| i.key_pressed(Key::Enter) && i.modifiers.ctrl);
        let (mut ok, mut cancel, mut print, mut rescan) = (enter && !ctrl_enter, false, false, false);
        let (mut drive, mut quick, mut every) = (self.drive, self.quick.clone(), self.everything);
        let before = quick.clone();
        let have_es = self.have_es;
        let typing = ctx.memory(|m| m.focused().is_some());
        let tree = &mut self.tree;
        let closed = form::window(ctx, "treewin", tr(de, "Verzeichnisbaum", "Folder tree"), 440.0, |ui| {
            tree_top_row(ui, de, have_es, &mut drive, &mut every, &items);
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 289.0), Sense::hover());
            let (paper, edge) = (more::pal().paper, egui::Stroke::new(1.0, more::pal().edge));
            ui.painter().rect(rect, 0.0, paper, edge, egui::StrokeKind::Outside);
            views::tree_box(ui, rect, tree, hidden, typing);
            if ui.input(|i| i.key_pressed(Key::F2)) {
                rescan = true;
            }
            quick_row(ui, de, &mut quick, &mut rescan);
            more::buttons(ui, |ui| {
                ok |= more::push(ui, "OK");
                cancel = more::push(ui, tr(de, "Abbrechen", "Cancel"));
                print = ui.button(tr(de, "Drucken...", "Print...")).clicked();
            });
        });
        self.everything = every;
        self.quick = quick.clone();
        self.switch_drive(&drives, drive, hidden);
        quick_step(&mut self.tree, &quick, quick != before, ctrl_enter);
        if rescan {
            self.rescan_root(hidden);
            return true;
        }
        if print {
            if let Err(e) = self.print() {
                app.error(e);
                return true;
            }
        }
        if ok {
            self.open_cursor(app);
            return false;
        }
        !(closed || cancel)
    }
}

impl TreeWin {
    /// A new drive picked: the tree starts again at its root.
    fn switch_drive(&mut self, drives: &[PathBuf], drive: usize, hidden: bool) {
        if drive != self.drive {
            self.drive = drive;
            if let Some(d) = drives.get(drive) {
                self.tree = Tree::new(d, hidden);
            }
        }
    }

    /// Opens the folder under the cursor in the active panel.
    fn open_cursor(&self, app: &mut App) {
        if let Some((dir, _, _)) = self.tree.rows.get(self.tree.cur).cloned() {
            app.goto(app.active, dir, None, None);
        }
    }
}

/// The names of the drives in the drive choice; the root has none, so it is shown as "/".
fn drive_labels(drives: &[PathBuf]) -> Vec<String> {
    drives
        .iter()
        .map(|d| {
            let s = d.text().trim_end_matches(['\\', '/']).to_string();
            if s.is_empty() {
                "/".to_string()
            } else {
                s
            }
        })
        .collect()
}

/// The drive choice, and the Everything switch where es.exe is there.
fn tree_top_row(ui: &mut egui::Ui, de: bool, have_es: bool, drive: &mut usize, every: &mut bool, items: &[&str]) {
    ui.horizontal(|ui| {
        form::combo(ui, "tree_drive", drive, items, 273.0);
        let box_ = ui.add_enabled(have_es, egui::Checkbox::new(every, fastsearch::FAST));
        if !have_es {
            let name = if cfg!(windows) { "Everything (es.exe)" } else { fastsearch::FAST };
            let text = tr(de, "ist auf diesem System nicht zu finden.", "is not found on this system.");
            box_.tip_off(format!("{name} {text}"));
        }
    });
}

/// The quick search field, and the F2 reread next to it.
fn quick_row(ui: &mut egui::Ui, de: bool, quick: &mut String, rescan: &mut bool) {
    ui.horizontal(|ui| {
        let l = ui.label(tr(de, "Schnelle Suche:", "Quick search:"));
        ui.add(egui::TextEdit::singleline(quick).desired_width(150.0)).labelled_by(l.id);
        if ui.button(tr(de, "F2 neu einlesen", "F2 reread")).clicked() {
            *rescan = true;
        }
    });
}

/// ponytail: the quick search covers the folders shown open; F2 reads all of them.
/// A changed text goes to the first fitting folder from the cursor on; Ctrl+Enter goes on to the next.
fn quick_step(tree: &mut Tree, quick: &str, changed: bool, ctrl_enter: bool) {
    let n = tree.rows.len();
    if changed {
        if let Some(i) = quick_hit(&tree.rows, tree.cur, quick) {
            tree.cur = i;
            tree.reveal();
        }
    } else if ctrl_enter && n > 0 {
        if let Some(i) = quick_hit(&tree.rows, (tree.cur + 1) % n, quick) {
            tree.cur = i;
            tree.reveal();
        }
    }
}

/// The tree of the folders found (paths below `root`), the cursor on `at` when it is among them.
fn tree_of(root: &Path, mut found: Vec<PathBuf>, at: Option<&Path>) -> Tree {
    // sorted by the parts of the paths: the folders below one folder follow it at once
    let key = |p: &Path| p.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect::<Vec<_>>();
    found.sort_by_key(|p| key(p));
    found.dedup();
    let base = root.components().count();
    let mut rows = vec![(root.to_path_buf(), 0, !found.is_empty())];
    for (i, p) in found.iter().enumerate() {
        let open = found.get(i + 1).is_some_and(|n| n.starts_with(p) && n != p);
        rows.push((p.clone(), p.components().count() - base, open));
    }
    let cur = at.and_then(|a| rows.iter().position(|r| r.0 == a)).unwrap_or(0);
    Tree { rows, cur, top: 0, vis: 0, scroll: 0.0 }
}

/// The next row from `from` on (wrapping around) whose name starts with `pat`, else one whose name contains it.
fn quick_hit(rows: &[(PathBuf, usize, bool)], from: usize, pat: &str) -> Option<usize> {
    let pat = pat.trim().to_lowercase();
    if pat.is_empty() || rows.is_empty() {
        return None;
    }
    let name = |p: &PathBuf| p.file_name().unwrap_or(p.as_os_str()).to_string_lossy().to_lowercase();
    let order: Vec<usize> = (from..rows.len()).chain(0..from.min(rows.len())).collect();
    order
        .iter()
        .copied()
        .find(|&i| name(&rows[i].0).starts_with(&pat))
        .or_else(|| order.iter().copied().find(|&i| name(&rows[i].0).contains(&pat)))
}

/// The folders below `root`, found by walking; the list grows while the walk goes on.
// ponytail: no cap on the count, Abbrechen stops it; Everything (es.exe) is much faster on big drives
fn walk(root: &Path, hidden: bool, found: &Mutex<Vec<PathBuf>>, pause: &AtomicBool, stop: &AtomicBool) {
    let mut todo = vec![root.to_path_buf()];
    while let Some(dir) = todo.pop() {
        while pause.load(Relaxed) && !stop.load(Relaxed) {
            std::thread::sleep(Duration::from_millis(50));
        }
        if stop.load(Relaxed) {
            return;
        }
        for e in fsops::list_dir(&dir, hidden).unwrap_or_default() {
            if e.is_dir {
                let p = dir.at(&e.name);
                if let Ok(mut f) = found.lock() {
                    f.push(p.clone());
                }
                todo.push(p);
            }
        }
    }
}

/// The folders below `root` as Everything lists them.
fn es_folders(es: &Path, root: &Path) -> Vec<PathBuf> {
    #[cfg(all(unix, not(target_os = "macos")))]
    let text = String::from_utf8_lossy(&fastsearch::located(es, root).unwrap_or_default()).into_owned();
    #[cfg(any(windows, target_os = "macos"))]
    let text = {
        let mut c = Command::new(es);
        c.arg("-path").arg(root).arg("/ad");
        sys::output(&mut c).unwrap_or_default()
    };
    // plocate lists the files, too
    let dir = |p: &PathBuf| cfg!(not(all(unix, not(target_os = "macos")))) || p.is_dir();
    text.lines().map(|l| PathBuf::from(l.trim())).filter(|p| p.starts_with(root) && p != root && dir(p)).collect()
}

/// (key of `facts`, German, English) label.
type SysRow = (&'static str, &'static str, &'static str);
/// (German, English) title (empty = none), then the rows of the group.
type SysGroup = (&'static str, &'static str, &'static [SysRow]);
/// (German, English) name, then the groups of the tab.
type SysTab = (&'static str, &'static str, &'static [SysGroup]);

/// The tabs of the system information: (German, English) name, then the groups of the tab:
/// (German, English) title (empty = none), the rows of (key of `facts`, German, English) label.
const SYS_TABS: &[SysTab] = &[
    (
        "Hardware",
        "Hardware",
        &[(
            "Hardware",
            "Hardware",
            &[
                ("cpu", "CPU-Typ", "CPU type"),
                ("bios", "BIOS-Version", "BIOS version"),
                ("gpu", "Grafikkarte (Modus)", "Graphics card (mode)"),
                ("screen", "Bildschirmauflösung", "Screen resolution"),
                ("printer", "Aktiver Drucker", "Active printer"),
                ("com", "COM-Ports", "COM ports"),
                ("lpt", "LPT-Ports", "LPT ports"),
                ("ram", "Hauptspeicher (RAM)", "Main memory (RAM)"),
            ],
        )],
    ),
    (
        "Software",
        "Software",
        &[(
            "Software",
            "Software",
            &[
                ("winver", "Windows-Version", "Windows version"),
                ("winmode", "Windows-Modus", "Windows mode"),
                ("pid", "ProductId", "ProductId"),
                ("swap", "Swap-Datei", "Swap file"),
                ("free", "Freier Speicher", "Free memory"),
                ("res", "GDI-/USER-Objekte", "GDI/USER objects"),
                ("uptime", "Zeit seit Win.-Start", "Time since start"),
                ("temp", "Temp. Verzeichnis", "Temp. folder"),
            ],
        )],
    ),
    (
        "Netzwerk",
        "Network",
        &[(
            "Windows-Netzwerk",
            "Windows network",
            &[
                ("user", "Benutzername", "User name"),
                ("computer", "Computername", "Computer name"),
                ("workgroup", "Arbeitsgruppe", "Workgroup"),
                ("remark", "Bemerkung", "Remark"),
            ],
        )],
    ),
];

/// "System-Information": hardware, software and network of this computer. The facts are asked for in a thread.
pub struct SysWin {
    tab: usize,
    vals: SysFacts,
}

/// The facts once the thread has them.
type SysFacts = Arc<Mutex<Option<Vec<(String, String)>>>>;

impl SysWin {
    pub fn new() -> SysWin {
        let vals = Arc::new(Mutex::new(None));
        let v = vals.clone();
        std::thread::spawn(move || {
            let got = facts();
            if let Ok(mut g) = v.lock() {
                *g = Some(got);
            }
        });
        SysWin { tab: 0, vals }
    }
}

/// A text at the left of a field `w` wide.
fn cell(ui: &mut egui::Ui, w: f32, text: &str) {
    let left = egui::Layout::left_to_right(egui::Align::Center);
    ui.allocate_ui_with_layout(vec2(w, 18.0), left, |ui| {
        ui.set_min_width(w);
        ui.add(egui::Label::new(text).truncate());
    });
}

impl form::Tool for SysWin {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, _enter: bool) -> bool {
        let de = app.de;
        let loaded = self.vals.lock().map(|v| v.clone()).unwrap_or_default();
        if loaded.is_none() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        let value = |k: &str| -> String {
            match &loaded {
                None => "…".to_string(),
                Some(v) => v
                    .iter()
                    .find(|(n, _)| n == k)
                    .map(|x| x.1.clone())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "–".to_string()),
            }
        };
        let names: Vec<&str> = SYS_TABS.iter().map(|t| tr(de, t.0, t.1)).collect();
        let tab = &mut self.tab;
        let mut close = false;
        let closed = form::window(ctx, "sysinfo", tr(de, "System-Information", "System information"), 308.0, |ui| {
            form::tabs(ui, tab, &names);
            let (_, _, groups) = SYS_TABS[*tab];
            for (title, title_en, rows) in groups.iter() {
                ui.group(|ui| {
                    ui.set_width(294.0);
                    if !title.is_empty() {
                        ui.strong(tr(de, title, title_en));
                    }
                    egui::Grid::new(("sys_rows", *tab, *title)).num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                        for (key, d, e) in rows.iter() {
                            cell(ui, 130.0, tr(de, d, e));
                            cell(ui, 145.0, &value(key));
                            ui.end_row();
                        }
                    });
                });
            }
            more::buttons(ui, |ui| close = more::push(ui, "OK"));
        });
        !(closed || close)
    }
}

/// The facts of this computer as (key, text); the numbers are written in the German style.
/// A fact that cannot be had is an empty text.
fn facts() -> Vec<(String, String)> {
    let mut raw: Vec<(String, String)> = Vec::new();
    #[cfg(windows)]
    {
        let mut q = Command::new("powershell");
        q.args(["-NoProfile", "-NonInteractive", "-Command", "Invoke-Expression $env:TP_QUERY"])
            .env("TP_QUERY", WIN_QUERY);
        if let Ok(text) = sys::output(&mut q) {
            raw.extend(
                text.lines()
                    .filter_map(|l| l.split_once('='))
                    .map(|(k, v)| (k.trim().to_string(), v.trim().to_string())),
            );
        }
        if let Some(ms) = sys::uptime_ms() {
            raw.push(("uptime".into(), uptime_text(ms / 1000)));
        }
        if let Some((gdi, user)) = sys::gui_objects() {
            raw.push(("res".into(), format!("GDI {gdi}, USER {user}")));
        }
        raw.push(("temp".into(), std::env::var("TEMP").unwrap_or_default()));
        raw.push(("user".into(), std::env::var("USERNAME").unwrap_or_default()));
        raw.push(("computer".into(), std::env::var("COMPUTERNAME").unwrap_or_default()));
    }
    #[cfg(not(windows))]
    raw.extend(facts_other());
    let get = |k: &str| raw.iter().find(|(n, _)| n == k).map(|x| x.1.clone()).unwrap_or_default();
    let num = |k: &str| get(k).parse::<u64>().ok();
    let f = mech::Fmt::default();
    let mut out: Vec<(String, String)> = [
        "cpu",
        "bios",
        "gpu",
        "screen",
        "printer",
        "com",
        "lpt",
        "winver",
        "winmode",
        "pid",
        "workgroup",
        "remark",
        "uptime",
        "res",
        "temp",
        "user",
        "computer",
    ]
    .iter()
    .map(|k| (k.to_string(), get(k)))
    .collect();
    // raw values: ram in bytes, swap in MB, free and total memory in KB
    out.push((
        "ram".into(),
        num("ram").map_or(String::new(), |b| format!("{} M ({} G)", mech::thousands(b >> 20, &f), b >> 30)),
    ));
    out.push(("swap".into(), num("swap").map_or(String::new(), |mb| format!("{} M max.", mech::thousands(mb, &f)))));
    out.push((
        "free".into(),
        match (num("free"), num("total")) {
            (Some(free), Some(total)) if total > 0 => {
                format!("{} M ({} %)", mech::thousands(free >> 10, &f), free * 100 / total)
            }
            _ => String::new(),
        },
    ));
    out
}

fn uptime_text(secs: u64) -> String {
    format!("{}h {}m {}s", secs / 3600, secs / 60 % 60, secs % 60)
}

/// The facts on Linux and macOS, from /proc and /etc/os-release, else from sysctl, sw_vers and uname.
#[cfg(not(windows))]
fn facts_other() -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = Vec::new();
    let meminfo = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let kb = |key: &str| {
        meminfo
            .lines()
            .find_map(|l| l.strip_prefix(key))
            .and_then(|x| x.split_whitespace().next())
            .and_then(|x| x.parse::<u64>().ok())
    };
    let cpu = fs::read_to_string("/proc/cpuinfo").ok().and_then(|s| {
        s.lines().find_map(|l| l.strip_prefix("model name")).map(|x| x.trim_start_matches([' ', '\t', ':']).to_string())
    });
    let cpu = cpu.or_else(|| sys::output(Command::new("sysctl").args(["-n", "machdep.cpu.brand_string"])).ok());
    v.extend(cpu.map(|c| ("cpu".to_string(), c)));
    if let Some(total) = kb("MemTotal:") {
        v.push(("total".into(), total.to_string()));
        v.push(("ram".into(), (total * 1024).to_string()));
    }
    if let Some(free) = kb("MemAvailable:") {
        v.push(("free".into(), free.to_string()));
    }
    if let Some(swap) = kb("SwapTotal:") {
        v.push(("swap".into(), (swap / 1024).to_string()));
    }
    if !v.iter().any(|(k, _)| k == "ram") {
        if let Some(b) =
            sys::output(Command::new("sysctl").args(["-n", "hw.memsize"])).ok().and_then(|s| s.parse::<u64>().ok())
        {
            v.push(("ram".into(), b.to_string()));
        }
    }
    let up = fs::read_to_string("/proc/uptime").ok().and_then(|s| {
        s.split_whitespace().next().and_then(|x| x.split('.').next()).and_then(|x| x.parse::<u64>().ok())
    });
    v.extend(up.map(|u| ("uptime".to_string(), uptime_text(u))));
    let os = fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|s| s.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=")).map(|x| x.trim_matches('"').to_string()));
    let os =
        os.or_else(|| sys::output(Command::new("sw_vers").arg("-productVersion")).ok().map(|v| format!("macOS {v}")));
    v.extend(os.map(|o| ("winver".to_string(), o)));
    let kernel = fs::read_to_string("/proc/sys/kernel/osrelease")
        .ok()
        .or_else(|| sys::output(Command::new("uname").arg("-r")).ok());
    v.extend(kernel.map(|k| ("winmode".to_string(), k.trim().to_string())));
    v.push(("temp".into(), std::env::var("TMPDIR").unwrap_or_else(|_| "/tmp".into())));
    v.push(("user".into(), std::env::var("USER").unwrap_or_default()));
    let host = fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .or_else(|| sys::output(&mut Command::new("hostname")).ok());
    v.extend(host.map(|h| ("computer".to_string(), h.trim().to_string())));
    v
}

/// The query of Windows in one PowerShell run: one "key=value" line per fact, the memory in raw units.
#[cfg(windows)]
const WIN_QUERY: &str = "$o=Get-CimInstance Win32_OperatingSystem;$c=Get-CimInstance Win32_ComputerSystem;$b=Get-CimInstance Win32_BIOS;$p=Get-CimInstance Win32_Processor|Select-Object -First 1;$g=Get-CimInstance Win32_VideoController|Select-Object -First 1;$d=Get-CimInstance Win32_Printer|Where-Object Default|Select-Object -First 1;$s=Get-CimInstance Win32_PageFileUsage|Select-Object -First 1;$k=(Get-ItemProperty 'HKLM:\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion').ProductId;\"cpu=$($p.Name)\";\"bios=$($b.Manufacturer) $($b.SMBIOSBIOSVersion)\";\"gpu=$($g.Name)\";\"screen=$($g.CurrentHorizontalResolution)x$($g.CurrentVerticalResolution) ($($g.CurrentBitsPerPixel) bit)\";\"printer=$($d.Name)\";\"com=$((Get-CimInstance Win32_SerialPort|Measure-Object).Count)\";\"lpt=$((Get-CimInstance Win32_ParallelPort|Measure-Object).Count)\";\"ram=$($c.TotalPhysicalMemory)\";\"winver=$($o.Caption)\";\"winmode=$($o.Version.Substring(0,4)) (Build $($o.BuildNumber))\";\"pid=$k\";\"swap=$($s.AllocatedBaseSize)\";\"free=$($o.FreePhysicalMemory)\";\"total=$($o.TotalVisibleMemorySize)\";\"workgroup=$(if($c.PartOfDomain){$c.Domain}else{$c.Workgroup})\";\"remark=$($o.Description)\"";

/// "<name>: Eigenschaften": General, Compatibility, Digital Signatures, Security, Details and Previous
/// Versions of a program file. General and Details are read here; the other tabs
/// belong to the system's own properties window, which their button opens.
pub struct VersionWin {
    path: PathBuf,
    name: String,
    tab: usize,
    typ: String,
    location: String,
    size: u64,
    on_disk: Option<u64>,
    created: Option<SystemTime>,
    modified: Option<SystemTime>,
    accessed: Option<SystemTime>,
    /// the text fields of the version block, see `sys::version_strings`
    strings: Vec<(String, String)>,
    readonly: bool,
    hidden: bool,
}

/// The rows of the Details tab that come from the version block: key of `sys::version_strings`, German, English.
const VERSION_KEYS: &[(&str, &str, &str)] = &[
    ("FileDescription", "Beschreibung", "File description"),
    ("FileVersion", "Dateiversion", "File version"),
    ("ProductName", "Produktname", "Product name"),
    ("ProductVersion", "Produktversion", "Product version"),
    ("LegalCopyright", "Copyright", "Copyright"),
    ("LegalTrademarks", "Marken", "Legal trademarks"),
    ("OriginalFilename", "Originaldateiname", "Original filename"),
    ("Language", "Sprache", "Language"),
];

impl VersionWin {
    pub fn new(path: &Path) -> VersionWin {
        let meta = fs::metadata(path).ok();
        VersionWin {
            path: path.to_path_buf(),
            name: path.file_name().map_or_else(|| path.text(), |n| n.text()),
            tab: 0,
            typ: sys::type_name(path),
            location: path.parent().map_or(String::new(), |p| p.text()),
            size: meta.as_ref().filter(|m| m.is_file()).map_or(0, |m| m.len()),
            on_disk: sys::size_on_disk(path),
            created: meta.as_ref().and_then(|m| m.created().ok()),
            modified: meta.as_ref().and_then(|m| m.modified().ok()),
            accessed: meta.as_ref().and_then(|m| m.accessed().ok()),
            strings: sys::version_strings(path),
            readonly: meta.as_ref().is_some_and(|m| m.permissions().readonly()),
            hidden: is_hidden(path),
        }
    }

    /// The rows of the General tab: label and text.
    fn general_rows(&self, de: bool) -> Vec<(String, String)> {
        vec![
            (tr(de, "Typ der Datei:", "Type of file:").into(), self.typ.clone()),
            (tr(de, "Beschreibung:", "Description:").into(), field(&self.strings, "FileDescription")),
            (tr(de, "Ort:", "Location:").into(), self.location.clone()),
            (tr(de, "Größe:", "Size:").into(), size_text(self.size, de)),
            (
                tr(de, "Größe auf Datenträger:", "Size on disk:").into(),
                self.on_disk.map_or("–".to_string(), |n| size_text(n, de)),
            ),
            (tr(de, "Erstellt:", "Created:").into(), stamp(self.created)),
            (tr(de, "Geändert:", "Modified:").into(), stamp(self.modified)),
            (tr(de, "Zugriff:", "Accessed:").into(), stamp(self.accessed)),
        ]
    }

    /// The rows of the Details tab; the ones the file does not carry are left out.
    fn details_rows(&self, de: bool) -> Vec<(String, String)> {
        let mut v = vec![
            (tr(de, "Typ", "Type").to_string(), self.typ.clone()),
            (tr(de, "Größe", "Size").to_string(), size_text(self.size, de)),
        ];
        v.extend(VERSION_KEYS.iter().map(|(k, d, e)| (tr(de, d, e).to_string(), field(&self.strings, k))));
        v.retain(|(_, val)| !val.is_empty());
        v
    }
}

/// A text field of the version block; empty when it is missing.
fn field(strings: &[(String, String)], key: &str) -> String {
    strings.iter().find(|(n, _)| n == key).map(|x| x.1.clone()).unwrap_or_default()
}

/// Bytes as "10,2 MB (10.704.608 Bytes)" in the German style, else with the English separators; small ones alone.
fn size_text(n: u64, de: bool) -> String {
    let mb = format!("{:.1}", n as f64 / 1e6).replace('.', if de { "," } else { "." });
    let f = mech::Fmt { thousands: if de { '.' } else { ',' }, ..mech::Fmt::default() };
    let bytes = format!("{} {}", mech::thousands(n, &f), tr(de, "Bytes", "bytes"));
    if n < 100_000 {
        bytes
    } else {
        format!("{mb} MB ({bytes})")
    }
}

/// A time as "dd.mm.yyyy hh:mm:ss"; "–" when the system does not know it.
fn stamp(t: Option<SystemTime>) -> String {
    let t = t.and_then(|t| jiff::ZonedDateTime::try_from(t).ok());
    t.map_or("–".to_string(), |t| t.strftime("%d.%m.%Y %H:%M:%S").to_string())
}

/// A file the system hides: the hidden attribute on Windows, a dot in the name elsewhere.
fn is_hidden(p: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        fs::metadata(p).is_ok_and(|m| m.file_attributes() & 0x2 != 0)
    }
    #[cfg(not(windows))]
    {
        p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'))
    }
}

impl form::Tool for VersionWin {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, _enter: bool) -> bool {
        let de = app.de;
        let names = [
            tr(de, "Allgemein", "General"),
            tr(de, "Kompatibilität", "Compatibility"),
            tr(de, "Digitale Signaturen", "Digital Signatures"),
            tr(de, "Sicherheit", "Security"),
            tr(de, "Details", "Details"),
            tr(de, "Vorherige Versionen", "Previous Versions"),
        ];
        let title = format!("{}: {}", self.name, tr(de, "Eigenschaften", "Properties"));
        let general = self.general_rows(de);
        let details = self.details_rows(de);
        let (name, path) = (self.name.clone(), self.path.clone());
        let (mut ro, mut hid) = (self.readonly, self.hidden);
        let tab = &mut self.tab;
        let (mut ok, mut open_props) = (false, false);
        let closed = form::window(ctx, "version", &title, 400.0, |ui| {
            // the other tabs hold what only Windows files have
            if cfg!(windows) {
                form::tabs(ui, tab, &names);
            }
            match *tab {
                0 => general_tab(ui, de, &name, &general, &mut ro, &mut hid),
                4 => details_tab(ui, de, &details),
                _ => open_props = other_tab(ui, de),
            }
            ui.separator();
            more::buttons(ui, |ui| ok = more::push(ui, "OK"));
        });
        self.readonly = ro;
        self.hidden = hid;
        if open_props {
            if let Err(e) = sys::props(&path, None) {
                app.error(e);
                return true;
            }
        }
        !(closed || ok)
    }
}

/// The general tab: the name, the facts of the file, and the attributes (shown, not changed here).
fn general_tab(ui: &mut egui::Ui, de: bool, name: &str, general: &[(String, String)], ro: &mut bool, hid: &mut bool) {
    ui.label(egui::RichText::new(name).strong());
    ui.separator();
    egui::Grid::new("version_general").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
        for (label, text) in general {
            ui.label(label.as_str());
            ui.add(egui::Label::new(text.as_str()).truncate());
            ui.end_row();
        }
    });
    ui.separator();
    // shown, not changed here: the attributes of the file are read only in this window
    ui.add_enabled(false, egui::Checkbox::new(ro, tr(de, "Schreibgeschützt", "Read-only")));
    ui.add_enabled(false, egui::Checkbox::new(hid, tr(de, "Versteckt", "Hidden")));
}

/// The details tab: the version block of the file, or a note that it has none.
fn details_tab(ui: &mut egui::Ui, de: bool, details: &[(String, String)]) {
    egui::Grid::new("version_details").num_columns(2).spacing([12.0, 6.0]).striped(true).show(ui, |ui| {
        ui.strong(tr(de, "Eigenschaft", "Property"));
        ui.strong(tr(de, "Wert", "Value"));
        ui.end_row();
        for (label, text) in details {
            ui.label(label.as_str());
            ui.add(egui::Label::new(text.as_str()).truncate());
            ui.end_row();
        }
    });
    if details.is_empty() {
        ui.label(tr(de, "Diese Datei hat keine Versionsangaben.", "This file has no version information."));
    }
}

/// The tab of the system's properties: a button opens them. True = the button was pressed.
fn other_tab(ui: &mut egui::Ui, de: bool) -> bool {
    ui.label(tr(
        de,
        "Dieser Reiter gehört zu den Eigenschaften des Systems.",
        "This tab belongs to the system's properties.",
    ));
    ui.button(tr(de, "Systemeigenschaften öffnen", "Open system properties")).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::e2e::*;
    use crate::*;
    use egui::Role;
    use std::collections::HashSet;

    /// Runs the frames until `done` holds: the facts come from a thread.
    fn wait_for(r: &mut Rig, done: impl Fn(&mut Rig) -> bool) {
        let t = std::time::Instant::now();
        while !done(r) {
            assert!(t.elapsed() < Duration::from_secs(60), "the background work did not finish");
            std::thread::sleep(Duration::from_millis(20));
            r.run(vec![], NONE);
        }
        r.settle();
    }

    #[test]
    fn command_list_is_the_working_commands_once() {
        let names: Vec<&str> = GROUPS.iter().flat_map(|g| g.2.iter().map(|r| r.0)).collect();
        let mut seen = HashSet::new();
        assert!(names.iter().all(|n| seen.insert(*n)), "a command in two groups");
        let want: HashSet<&str> =
            crate::cmds::table().iter().filter(|r| r.state != b'n').map(|r| r.name.as_str()).collect();
        let (only_table, only_groups): (Vec<&&str>, Vec<&&str>) =
            (want.difference(&seen).collect(), seen.difference(&want).collect());
        assert!(
            only_table.is_empty() && only_groups.is_empty(),
            "only in the table: {only_table:?}; only in the groups: {only_groups:?}"
        );
        assert!(GROUPS.len() >= 20 && GROUPS.iter().all(|g| !g.2.is_empty()));
    }

    #[test]
    fn command_chooser_filters_and_takes_a_command() {
        let mut r = Rig::plain("cmdpick", &[("f.txt", "f")]);
        cmd(&mut r, "cm_CommandBrowser");
        assert!(matches!(&r.app.dlg, Dlg::Tool(_)));
        assert!(r.sees(Role::Label, "Filter:"));
        r.fill(0, "SrcComments");
        assert!(r.sees(Role::Button, "cm_SrcComments"));
        r.click(Role::Button, "cm_SrcComments", 0);
        r.click(Role::Button, "OK", 0);
        assert!(r.calm());
        assert_eq!(r.app.cmdline, "cm_SrcComments");
    }

    #[test]
    fn command_chooser_filters_by_text_and_cancels() {
        let mut r = Rig::plain("cmdpick2", &[("f.txt", "f")]);
        cmd(&mut r, "cm_CommandBrowser");
        let row = GROUPS[0].2[0];
        r.fill(0, row.1);
        assert!(r.sees(Role::Button, row.0));
        r.click(Role::Button, "Abbrechen", 0);
        assert!(r.calm());
        assert!(r.app.cmdline.is_empty());
    }

    #[test]
    fn tree_rows_are_in_order_and_the_cursor_stays() {
        let root = PathBuf::from("/r");
        let found =
            vec![PathBuf::from("/r/b"), PathBuf::from("/r/a/x/y"), PathBuf::from("/r/a"), PathBuf::from("/r/a/x")];
        let t = tree_of(&root, found, Some(Path::new("/r/a/x")));
        let depths: Vec<usize> = t.rows.iter().map(|r| r.1).collect();
        assert_eq!(depths, [0, 1, 2, 3, 1]);
        assert_eq!(t.cur, 2);
        assert!(t.rows[0].2 && t.rows[1].2 && !t.rows[3].2 && !t.rows[4].2);
    }

    #[test]
    fn quick_search_takes_the_next_hit_and_wraps() {
        let rows: Vec<(PathBuf, usize, bool)> =
            ["/r", "/r/ta1", "/r/tb", "/r/ta2", "/r/xta"].iter().map(|p| (PathBuf::from(p), 0, false)).collect();
        assert_eq!(quick_hit(&rows, 0, "TA"), Some(1));
        assert_eq!(quick_hit(&rows, 2, "ta"), Some(3));
        assert_eq!(quick_hit(&rows, 4, "ta"), Some(1), "wraps around");
        assert_eq!(quick_hit(&rows, 0, "xt"), Some(4), "contains when nothing starts with it");
        assert_eq!(quick_hit(&rows, 0, "zz"), None);
        assert_eq!(quick_hit(&rows, 0, " "), None);
    }

    #[test]
    fn tree_quick_search_ctrl_enter_and_ok_open_the_folder() {
        let mut r = Rig::plain("treewin", &[("ta1/", ""), ("ta2/", ""), ("tb/", "")]);
        cmd(&mut r, "cm_CDtree");
        let t = form::state::<TreeWin>(&mut r.app.dlg).expect("the tree window");
        assert_eq!(t.tree.rows[t.tree.cur].0, r.base);
        // open the folder under the cursor, then search for the start of the names
        r.key(Key::ArrowRight, NONE);
        r.fill(0, "ta");
        let at = |r: &mut Rig| form::state::<TreeWin>(&mut r.app.dlg).map(|t| t.tree.rows[t.tree.cur].0.clone());
        assert_eq!(at(&mut r), Some(r.p("ta1")));
        r.key(Key::Enter, CTRL);
        assert_eq!(at(&mut r), Some(r.p("ta2")));
        r.click(Role::Button, "OK", 0);
        assert!(r.calm());
        assert_eq!(r.dir(r.app.active), r.p("ta2"));
    }

    #[test]
    fn tree_rows_follow_the_font() {
        let mut r = Rig::plain("treefont", &[]);
        let high = |r: &mut Rig| {
            cmd(r, "cm_CDtree");
            let row = r.find(Role::TreeItem, &r.base.file_name().unwrap().to_string_lossy(), 0);
            r.key(Key::Escape, NONE);
            row.expect("the folder of the panel").1.height()
        };
        assert_eq!(high(&mut r), 17.0);
        let fonts = egui::FontDefinitions::default();
        let file = r.p("big.ttf");
        let font = &fonts.font_data[&fonts.families[&egui::FontFamily::Proportional][0]];
        fs::write(&file, (*font.font).as_ref()).unwrap();
        r.app.set.set_free("font.main", &format!("{}\tBig\t15", file.display()));
        r.app.opts_changed();
        r.settle();
        let (now, need) = (high(&mut r), r.ctx.fonts_mut(|f| f.row_height(&more::font())));
        assert!(need > 17.0 && now >= need, "rows of {now} for a font of {need}");
    }

    #[test]
    fn tree_escape_closes_and_everything_needs_the_program() {
        let mut r = Rig::plain("treees", &[("ta/", "")]);
        cmd(&mut r, "cm_CDtree");
        if crate::fastsearch::es_exe().is_none() {
            assert!(r.greyed(crate::fastsearch::FAST));
        }
        r.key(Key::Escape, NONE);
        assert!(r.calm());
    }

    #[test]
    fn folder_re_read_finds_every_folder() {
        let mut r = Rig::plain("treescan", &[("s/a/b/", ""), ("s/c/", ""), ("s/f.txt", "x")]);
        let root = r.p("s");
        let scan = start_scan(root, None, false);
        let t = std::time::Instant::now();
        while !scan.done.load(Acquire) {
            assert!(t.elapsed() < Duration::from_secs(20), "the read did not finish");
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut found = scan.found.lock().unwrap().clone();
        found.sort();
        assert_eq!(found, [r.p("s/a"), r.p("s/a/b"), r.p("s/c")]);
        r.settle();
    }

    #[test]
    fn system_information_has_three_tabs_and_real_values() {
        let mut r = Rig::plain("sysinfo", &[("f.txt", "f")]);
        cmd(&mut r, "cm_SysInfo");
        assert!(r.sees(Role::Label, "CPU-Typ"));
        r.click(Role::Button, "Netzwerk", 0);
        assert!(r.sees(Role::Label, "Computername"));
        wait_for(&mut r, |r| {
            form::state::<SysWin>(&mut r.app.dlg).is_some_and(|s| s.vals.lock().is_ok_and(|v| v.is_some()))
        });
        let s = form::state::<SysWin>(&mut r.app.dlg).unwrap();
        let v = s.vals.lock().unwrap().clone().unwrap();
        assert!(v.iter().any(|(k, val)| k == "computer" && !val.is_empty()), "{v:?}");
        assert!(v.iter().any(|(k, val)| k == "uptime" && !val.is_empty()), "{v:?}");
        r.click(Role::Button, "OK", 0);
        assert!(r.calm());
    }

    #[test]
    fn version_window_reads_the_file() {
        let mut r = Rig::plain("versionwin", &[("a.txt", "hello")]);
        let p = r.p("a.txt");
        r.app.tool(VersionWin::new(&p));
        r.settle();
        assert!(r.sees(Role::Label, "Ort:"));
        assert_eq!(form::state::<VersionWin>(&mut r.app.dlg).unwrap().size, 5);
        assert_eq!((size_text(5, true), size_text(5, false)), ("5 Bytes".into(), "5 bytes".into()));
        if cfg!(windows) {
            r.click(Role::Button, "Details", 0);
            assert!(r.sees(Role::Label, "Typ"));
        }
        r.click(Role::Button, "OK", 0);
        assert!(r.calm());
    }

    #[cfg(windows)]
    #[test]
    fn version_window_shows_the_version_block_of_a_program() {
        let exe =
            PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into())).join("notepad.exe");
        let w = VersionWin::new(&exe);
        assert!(w.strings.iter().any(|(k, v)| k == "ProductName" && !v.is_empty()), "{:?}", w.strings);
        assert!(w.size > 0 && w.details_rows(true).iter().any(|(_, v)| v.contains("Bytes")));
    }

    #[test]
    fn command_names_end_before_their_description() {
        let mut r = Rig::plain("cmdpick-font", &[]);
        let rows = GROUPS.iter().flat_map(|g| g.2);
        let row = rows.max_by_key(|r| r.0.len()).unwrap();
        for dpi in ["96", "154", "192"] {
            r.dpi(dpi);
            cmd(&mut r, "cm_CommandBrowser");
            r.fill(0, row.0);
            let name = r.find(Role::Button, row.0, 0).unwrap().1;
            let text = r.find(Role::Label, row.1, 0).unwrap().1;
            let mut font = egui::TextStyle::Button.resolve(&r.ctx.global_style());
            font.size *= r.app.opts.m.scale;
            let wide = r.ctx.fonts_mut(|f| f.layout_no_wrap(row.0.into(), font, egui::Color32::BLACK).size().x);
            assert!(name.left() + wide < text.left(), "{dpi} dpi: {name:?}, the description at {text:?}");
            r.key(Key::Escape, NONE);
        }
    }
}
