//! The page "Bedienung": paths completed in the command line, folder sizes counted by themselves,
//! marking by touch only, and the icon beside the clock.

use super::{
    cmd_id, egui, fsops, more, mpsc, places, pos2, sys, tools, tr, views, Align2, App, Arc, Dlg, Entry, HashMap, Job,
    Key, Ordering, Out, Path, PathBuf, Rect,
};
use crate::raw::{At, Raw};
use std::collections::HashSet;
use std::sync::atomic::AtomicBool;

// ---- the command line completes paths ----

/// What the command line was last completed for.
#[derive(Default)]
pub struct Comp {
    /// the line as it was last looked at
    seen: String,
    /// bytes at the line's end that were appended, not typed
    tail: usize,
    /// where the last name of the path begins, and the names that would fit
    pub list: (usize, Vec<String>),
    /// the list is on screen, so the arrow keys and Tab are its own
    pub shown: bool,
    /// the name the arrow keys stand on
    pick: Option<usize>,
}

/// Whether the line changes the folder, and where its path begins.
fn word_start(line: &str) -> (bool, usize) {
    let cd = line.get(..3).is_some_and(|c| c.eq_ignore_ascii_case("cd "));
    let open = line.matches('"').count() % 2 == 1;
    let space = if cd { 3 } else { line.rfind(' ').map_or(0, |i| i + 1) };
    // behind an open quote a path may hold spaces
    (cd, line.rfind('"').filter(|_| open).map_or(space, |i| i + 1))
}

/// Where the name being typed begins in `line`, and what in the folders fits it (folders only after "cd").
/// ponytail: the folder is read in one go while typing; one on the network that does not answer at once offers nothing
pub fn completions(line: &str, dir: &Path) -> (usize, Vec<String>) {
    let (cd, start) = word_start(line);
    let word = &line[start..];
    let cut = word.rfind(['\\', '/']).map_or(0, |i| i + 1);
    let (base, leaf) = word.split_at(cut);
    // a plain word is a program or a command, not a path
    if (!cd && base.is_empty()) || matches!(leaf, "." | "..") || (base.is_empty() && leaf.is_empty()) {
        return (0, Vec::new());
    }
    let low = leaf.to_lowercase();
    let from = places::typed_path(dir, base);
    let mut v: Vec<String> = Some(&from)
        .filter(|d| fsops::there(d))
        .and_then(|d| std::fs::read_dir(d).ok())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| !cd || e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.file_name().text())
        .filter(|n| n.to_lowercase().starts_with(&low))
        .collect();
    v.sort_by_key(|n| n.to_lowercase());
    v.truncate(12);
    (start + cut, v)
}

impl App {
    /// A key goes to the command line: what was only appended makes room first. True when there was such a tail.
    pub fn comp_cut(&mut self) -> bool {
        let c = &mut self.x.comp;
        let n = std::mem::take(&mut c.tail);
        if n == 0 || self.cmdline != c.seen {
            return false;
        }
        self.cmdline.truncate(self.cmdline.len() - n);
        c.seen.clone_from(&self.cmdline);
        true
    }

    /// The keys of the list of names: the arrows choose, Tab takes the chosen or first name, Enter a chosen one.
    pub fn comp_key(&mut self, key: Key) -> bool {
        let c = &mut self.x.comp;
        let n = c.list.1.len();
        if !c.shown || n == 0 {
            return false;
        }
        let take = match (key, c.pick) {
            (Key::ArrowDown, k) => {
                c.pick = Some(k.map_or(0, |k| (k + 1) % n));
                return true;
            }
            (Key::ArrowUp, k) => {
                c.pick = Some(k.unwrap_or(0).checked_sub(1).unwrap_or(n - 1));
                return true;
            }
            (Key::Tab, k) => k.unwrap_or(0),
            (Key::Enter, Some(k)) => k,
            _ => return false,
        };
        self.comp_take(take);
        true
    }

    /// The `k`-th name of the list goes into the line, a folder with a separator behind it.
    fn comp_take(&mut self, k: usize) {
        let c = &mut self.x.comp;
        let Some(name) = c.list.1.get(k).cloned() else { return };
        (c.tail, c.pick, c.shown) = (0, None, false);
        let (cd, word) = word_start(&self.cmdline);
        let from = places::typed_path(&self.panels[self.active].dir, &self.cmdline[word..c.list.0]);
        self.cmdline.truncate(c.list.0);
        self.cmdline.push_str(&name);
        // a program would take a name with a space for two; the quote stays open while the path can go on
        if !cd && name.contains(' ') && self.cmdline.matches('"').count().is_multiple_of(2) {
            self.cmdline.insert(word, '"');
        }
        if from.at(&name).is_dir() {
            self.cmdline.push(std::path::MAIN_SEPARATOR);
        }
    }

    /// After the command line was drawn: the list of fitting names above it, and the first one appended.
    pub fn complete(&mut self, ui: &egui::Ui, te: &egui::Response, cmd: Rect) {
        let pan = &self.panels[self.active];
        let local = pan.remote.is_none() && pan.zip.is_none();
        if !local || !self.set.on("operation.pfade_auto_vervollstaendigen") {
            self.x.comp = Comp::default();
            return;
        }
        if self.cmdline != self.x.comp.seen {
            retype(&mut self.cmdline, &mut self.x.comp, &pan.dir, &self.set, ui, te);
        }
        self.x.comp.shown = false;
        let c = &self.x.comp;
        if c.tail > 0 && !te.has_focus() {
            tail_band(ui, te, &self.cmdline, c.tail);
        }
        let leaf = self.cmdline.get(c.list.0..).unwrap_or("");
        let busy = !matches!(self.dlg, Dlg::None) || self.job.is_some();
        if busy
            || self.cmdline.is_empty()
            || c.list.1.is_empty()
            || (c.list.1.len() == 1 && c.list.1[0].eq_ignore_ascii_case(leaf))
        {
            return;
        }
        let clicked = completion_popup(ui, cmd, &c.list.1, c.pick);
        self.x.comp.shown = true;
        if let Some(n) = clicked {
            self.comp_take(n);
        }
    }
}

/// The names of the folder that fit what is typed are looked up again; the first fitting one is appended
/// when the name is not there yet, and the caret goes behind the typed part.
fn retype(
    cmdline: &mut String,
    c: &mut Comp,
    dir: &Path,
    set: &super::conf::Settings,
    ui: &egui::Ui,
    te: &egui::Response,
) {
    // the line without what was appended last time is what the person typed
    let typed = c.seen.len() - c.tail;
    let grown = cmdline.len() > typed && cmdline.get(..typed) == c.seen.get(..typed);
    (c.tail, c.pick) = (0, None);
    c.list = completions(cmdline, dir);
    let leaf = &cmdline[c.list.0.min(cmdline.len())..];
    let exact = c.list.1.iter().any(|n| n.eq_ignore_ascii_case(leaf));
    let rest = c
        .list
        .1
        .first()
        .filter(|_| grown && !exact && !leaf.is_empty())
        .and_then(|n| n.get(leaf.len()..))
        .map(str::to_string);
    if let Some(rest) = rest.filter(|r| !r.is_empty() && set.on("operation.namen_automatisch_anhaengen")) {
        let from = cmdline.chars().count();
        cmdline.push_str(&rest);
        c.tail = rest.len();
        // typed into the field itself, the next letter replaces what is selected
        if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), cmd_id()).filter(|_| te.has_focus()) {
            let to = egui::text::CCursor::new(cmdline.chars().count());
            state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(from), to)));
            state.store(ui.ctx(), cmd_id());
        }
    }
    c.seen.clone_from(cmdline);
}

/// What was appended is shown like a selection.
fn tail_band(ui: &egui::Ui, te: &egui::Response, cmdline: &str, tail: usize) {
    let p = ui.painter();
    let width = |s: &str| p.layout_no_wrap(s.to_string(), more::font(), more::pal().ink).rect.width();
    let x = te.rect.left() + width(&cmdline[..cmdline.len() - tail]);
    let band = Rect::from_min_max(
        pos2(x, te.rect.top()),
        pos2((x + width(&cmdline[cmdline.len() - tail..])).min(te.rect.right()), te.rect.bottom()),
    );
    p.rect_filled(band, 0.0, ui.visuals().selection.bg_fill.gamma_multiply(0.45));
}

/// The list of fitting names above the command line; the number of the name clicked is returned.
fn completion_popup(ui: &egui::Ui, cmd: Rect, names: &[String], on: Option<usize>) -> Option<usize> {
    let mut pick = None;
    egui::Area::new(egui::Id::unique("complete"))
        .order(egui::Order::Foreground)
        .pivot(Align2::LEFT_BOTTOM)
        .fixed_pos(cmd.left_top())
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_min_width(cmd.width().min(320.0));
                for (k, n) in names.iter().enumerate() {
                    if ui.selectable_label(on == Some(k), n.as_str()).clicked() {
                        pick = Some(k);
                    }
                }
            });
        });
    pick
}

// ---- folder sizes that count themselves ----

/// One side's folders being counted in the background.
pub struct Sizes {
    dir: PathBuf,
    rx: mpsc::Receiver<(String, u64)>,
    stop: Arc<AtomicBool>,
    got: HashMap<String, u64>,
    /// names sent for counting
    asked: usize,
}

impl Drop for Sizes {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// What the box for the fast search is called.
pub const FAST: &str = if cfg!(all(unix, not(target_os = "macos"))) { "plocate" } else { "'Everything'" };

/// Everything below `root` in the list of `plocate`. An error sends the search the usual way: the list does not know
/// the folder, or its name means a pattern.
/// ponytail: files newer than the list (it is made once a day) are not in it
#[cfg(all(unix, not(target_os = "macos")))]
pub fn located(prog: &Path, root: &Path) -> std::io::Result<Vec<u8>> {
    let text = root.text();
    if text.contains(['*', '?', '[', '\\', '\n']) {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    let mut c = std::process::Command::new(prog);
    c.arg("--").arg(crate::raw::path(&format!("{}/", text.trim_end_matches('/'))));
    sys::output(&mut c).map(String::into_bytes).and_then(|t| match t.is_empty() {
        true => Err(std::io::ErrorKind::NotFound.into()),
        false => Ok(t),
    })
}

/// The search program's command line tool, where it is installed.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn es_exe() -> Option<PathBuf> {
    crate::lnx::on_path("plocate")
}

/// The search program's command line tool, where it is installed.
#[cfg(any(windows, target_os = "macos"))]
pub fn es_exe() -> Option<PathBuf> {
    let name = if cfg!(windows) { "es.exe" } else { "es" };
    let path = std::env::var_os("PATH").unwrap_or_default();
    let beside = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf));
    let fixed = ["C:\\Program Files\\Everything", "C:\\Program Files (x86)\\Everything"].map(PathBuf::from);
    std::env::split_paths(&path)
        .chain(beside)
        .chain(fixed.into_iter().filter(|_| cfg!(windows)))
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

/// A folder's size as the search program knows it: the sizes of all files below it.
fn es_size(es: &Path, dir: &Path) -> Option<u64> {
    // plocate knows names only
    if cfg!(all(unix, not(target_os = "macos"))) {
        return None;
    }
    let mut c = std::process::Command::new(es);
    c.arg("-path").arg(dir).args(["/a-d", "-get-total-size"]);
    sys::output(&mut c).ok()?.parse().ok()
}

/// Like `fsops::count`, but gives up when told to.
fn count_until(dir: &Path, stop: &AtomicBool) -> Option<u64> {
    let (mut sum, mut todo) = (0, vec![dir.to_path_buf()]);
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            match e.file_type() {
                Ok(t) if t.is_dir() => todo.push(e.path()),
                Ok(t) if t.is_file() => sum += e.metadata().map_or(0, |m| m.len()),
                _ => {}
            }
        }
    }
    Some(sum)
}

/// Counts the folders `names` of `dir` one by one and sends each size; the search program's size first,
/// else counted here when `own` is set. Stops when asked or when nobody listens any more.
fn count_names(
    dir: &Path,
    names: Vec<String>,
    es: Option<&Path>,
    halt: &AtomicBool,
    own: bool,
    tx: &mpsc::Sender<(String, u64)>,
    ctx: &egui::Context,
) {
    for n in names {
        let p = dir.at(&n);
        let size = match es.and_then(|e| es_size(e, &p)) {
            Some(s) => s,
            // what the search program does not know is counted here, unless only it was asked for
            None if own => match count_until(&p, halt) {
                Some(s) => s,
                None => return,
            },
            None => continue,
        };
        if halt.load(Ordering::Relaxed) || tx.send((n, size)).is_err() {
            return;
        }
        ctx.request_repaint();
    }
}

/// Whether the folder lies on another computer.
pub fn on_net(dir: &Path) -> bool {
    let s = sys::net_name(dir);
    s.starts_with("\\\\") || s.starts_with("//")
}

impl App {
    /// Once a frame: the folders of both sides get their sizes when the settings ask for that.
    /// ponytail: a size stays as counted until the folder is left or a file operation ends; a list sorted by size is not sorted again
    fn sizes_frame(&mut self, ctx: &egui::Context) {
        let mode = self.set.num("operation.platz_auto", 0, 3);
        if mode == 0 || self.job.is_some() {
            self.x.sizes = Default::default();
            return;
        }
        let es = if mode == 3 || self.set.on("operation.everything") {
            self.x.es.get_or_insert_with(es_exe).clone()
        } else {
            None
        };
        for i in 0..2 {
            self.size_side(ctx, i, mode, &es);
        }
    }

    /// One side of the sizes: counts its folders again when they changed, and takes in what the count found.
    fn size_side(&mut self, ctx: &egui::Context, i: usize, mode: usize, es: &Option<PathBuf>) {
        let pan = &mut self.panels[i];
        let plain = pan.remote.is_none() && pan.zip.is_none() && pan.tree.is_none() && !pan.branch;
        if !plain || (mode == 3 && es.is_none()) {
            self.x.sizes[i] = None;
            return;
        }
        let dirs = || pan.entries.iter().filter(|e| e.is_dir && e.name != "..");
        let fresh = match &self.x.sizes[i] {
            Some(s) if s.dir == pan.dir => s.got.len() == s.asked && dirs().any(|e| !s.got.contains_key(&e.name)),
            _ => true,
        };
        if fresh {
            self.x.sizes[i] = None;
            if mode == 1 && on_net(&pan.dir) {
                return;
            }
            let names: Vec<String> = dirs().map(|e| e.name.clone()).collect();
            let (tx, rx) = mpsc::channel();
            let stop = Arc::new(AtomicBool::new(false));
            let (dir, halt, es, ctx, own) = (pan.dir.clone(), stop.clone(), es.clone(), ctx.clone(), mode != 3);
            self.x.sizes[i] = Some(Sizes { dir: dir.clone(), rx, stop, got: HashMap::new(), asked: names.len() });
            std::thread::spawn(move || count_names(&dir, names, es.as_deref(), &halt, own, &tx, &ctx));
        }
        let Some(s) = &mut self.x.sizes[i] else { return };
        s.got.extend(s.rx.try_iter());
        for e in pan.entries.iter_mut().filter(|e| e.is_dir && !e.sized) {
            if let Some(n) = s.got.get(&e.name) {
                (e.size, e.sized) = (*n, true);
            }
        }
    }

    /// Once a frame, after the lists were drawn.
    pub fn ops_frame(&mut self, ctx: &egui::Context) {
        // a finger or the mouse: what pressed last
        let touch = ctx.input(|i| {
            let began = |e: &egui::Event| matches!(e, egui::Event::Touch { phase: egui::TouchPhase::Start, .. });
            let pressed = |e: &egui::Event| matches!(e, egui::Event::PointerButton { pressed: true, .. });
            if i.events.iter().any(began) {
                Some(true)
            } else {
                i.events.iter().any(pressed).then_some(false)
            }
        });
        if let Some(t) = touch {
            views::touch_set(t);
        }
        self.sizes_frame(ctx);
        self.branch_frame();
    }

    /// A branch view with many files showed the first ones at once: the others are read beside the window's work.
    fn branch_frame(&mut self) {
        if self.busy.is_some() || self.job.is_some() || !matches!(self.dlg, Dlg::None) {
            return;
        }
        let Some(i) = (0..2).find(|i| self.panels[*i].x.cut) else { return };
        self.panels[i].x.cut = false;
        let (dir, hidden, de) = (self.panels[i].dir.clone(), self.hidden, self.de);
        self.spawn(tr(de, "Zweigansicht", "Branch view"), move |stop, note| {
            let seen = |n: usize| {
                if let Ok(mut t) = note.lock() {
                    *t = format!("{n} {}", tr(de, "Dateien", "files"));
                }
                !stop.load(Ordering::Relaxed)
            };
            match fsops::list_branch(&dir, hidden, fsops::BRANCH_MOST, seen) {
                Ok(v) => Out::Then(Box::new(move |app: &mut App| app.branch_full(i, &dir, v))),
                // stopped: the first files stay
                Err(_) => Out::Msg(String::new(), String::new(), false),
            }
        });
    }

    fn branch_full(&mut self, i: usize, dir: &Path, v: Vec<Entry>) {
        let hidden = self.hidden;
        let p = &mut self.panels[i];
        if !p.branch || p.dir != dir {
            return; // the panel went on in the meantime
        }
        let marked: HashSet<String> = p.entries.iter().filter(|e| e.selected).map(|e| e.name.clone()).collect();
        p.x.full = Some(v);
        if let Err(e) = p.load(hidden, None) {
            return self.error(e);
        }
        for e in &mut p.entries {
            e.selected = marked.contains(&e.name);
        }
    }

    /// The settings changed.
    pub fn ops_changed(&mut self) {
        let s = &self.set;
        tools::note_conf_set(tools::NoteConf {
            kind: s.num("operation.kommentar_typ", 0, 8) as u8,
            dos: s.on("operation.dos_zeichensatz"),
            both: s.on("operation.lese_aus_beiden"),
            carry: s.on("operation.kopiere_kommentare_mit"),
        });
        if self.shot.is_none() {
            tray::set(s.on("operation.bewege_symbol_in"), self.de);
        }
    }
}

/// What a job counted before it began, for its progress window.
pub fn job_scope(de: bool, job: &Job) -> Option<String> {
    let mb = |n: u64| format!("{:.1} MB", n as f64 / 1048576.0).replace('.', if de { "," } else { "." });
    if let Some((done, all)) = job.size {
        return Some(format!("{} {} {}", mb(done), tr(de, "von", "of"), mb(all)));
    }
    let (files, dirs, bytes) = job.found?;
    Some(format!(
        "{files} {}, {dirs} {}, {}",
        tr(de, "Datei(en)", "file(s)"),
        tr(de, "Verzeichnis(se)", "folder(s)"),
        mb(bytes)
    ))
}

// ---- the icon beside the clock ----

/// A minimized window leaves the task bar and waits as an icon beside the clock; a click there brings it back.
/// All of it runs in a thread of its own, which looks at the window a few times a second: the hidden window
/// itself would not be told to draw, so it could not look after its own return.
#[cfg(windows)]
pub mod tray {
    use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering::Relaxed};

    // what the system reads from these records, the program itself never reads back
    #[allow(dead_code)]
    #[repr(C)]
    pub struct IconData {
        size: u32,
        hwnd: isize,
        id: u32,
        flags: u32,
        message: u32,
        icon: isize,
        tip: [u16; 128],
        state: u32,
        state_mask: u32,
        info: [u16; 256],
        version: u32,
        info_title: [u16; 64],
        info_flags: u32,
        guid: [u32; 4],
        balloon_icon: isize,
    }

    #[allow(dead_code)]
    #[repr(C)]
    struct Class {
        style: u32,
        proc: unsafe extern "system" fn(isize, u32, usize, isize) -> isize,
        cls_extra: i32,
        wnd_extra: i32,
        instance: isize,
        icon: isize,
        cursor: isize,
        background: isize,
        menu: *const u16,
        name: *const u16,
    }

    #[allow(dead_code)]
    #[repr(C)]
    struct Msg {
        hwnd: isize,
        message: u32,
        w: usize,
        l: isize,
        time: u32,
        pt: [i32; 2],
    }

    #[link(name = "shell32")]
    extern "system" {
        fn Shell_NotifyIconW(what: u32, data: *const IconData) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThreadId() -> u32;
        fn GetModuleHandleW(name: *const u16) -> isize;
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterClassW(class: *const Class) -> u16;
        fn CreateWindowExW(
            ex: u32,
            class: *const u16,
            name: *const u16,
            style: u32,
            x: i32,
            y: i32,
            w: i32,
            h: i32,
            parent: isize,
            menu: isize,
            instance: isize,
            param: isize,
        ) -> isize;
        fn DefWindowProcW(hwnd: isize, msg: u32, w: usize, l: isize) -> isize;
        fn GetMessageW(msg: *mut Msg, hwnd: isize, min: u32, max: u32) -> i32;
        fn DispatchMessageW(msg: *const Msg) -> isize;
        fn SetTimer(hwnd: isize, id: usize, ms: u32, f: isize) -> usize;
        fn RegisterWindowMessageW(name: *const u16) -> u32;
        fn EnumThreadWindows(thread: u32, f: unsafe extern "system" fn(isize, isize) -> i32, l: isize) -> i32;
        fn IsWindowVisible(hwnd: isize) -> i32;
        fn IsIconic(hwnd: isize) -> i32;
        fn GetWindow(hwnd: isize, what: u32) -> isize;
        fn ShowWindow(hwnd: isize, how: i32) -> i32;
        fn SetForegroundWindow(hwnd: isize) -> i32;
        fn SendMessageW(hwnd: isize, msg: u32, w: usize, l: isize) -> isize;
        fn LoadIconW(instance: isize, name: usize) -> isize;
    }

    /// the thread that owns the program's window; 0 until the icon was first asked for
    static MAIN: AtomicU32 = AtomicU32::new(0);
    static ON: AtomicBool = AtomicBool::new(false);
    /// the window that waits behind the icon, or 0
    static HIDDEN: AtomicIsize = AtomicIsize::new(0);
    /// the message the task bar sends when it was started anew
    static REBORN: AtomicU32 = AtomicU32::new(0);
    const CLICK: u32 = 0x8000 + 1;
    pub const CLASS: &str = "TwinPanelTray";

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    /// Called from the thread that owns the window.
    pub fn set(on: bool, _de: bool) {
        ON.store(on, Relaxed);
        // SAFETY: no arguments, no state
        let me = unsafe { GetCurrentThreadId() };
        if on && MAIN.swap(me, Relaxed) == 0 {
            std::thread::spawn(run);
        }
    }

    unsafe extern "system" fn first(hwnd: isize, out: isize) -> i32 {
        // the program's own window: shown, minimized and owned by no other
        if IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) != 0 && GetWindow(hwnd, 4) == 0 {
            *(out as *mut isize) = hwnd;
            return 0;
        }
        1
    }

    fn data(owner: isize, main: isize) -> IconData {
        // SAFETY: plain calls; the window handles come from the system
        let icon = unsafe {
            match SendMessageW(main, 0x7F, 0, 0) {
                0 => LoadIconW(0, 32512),
                i => i,
            }
        };
        let mut tip = [0u16; 128];
        for (t, c) in tip.iter_mut().zip("Twin Panel".encode_utf16()) {
            *t = c;
        }
        // message, icon and tip are set
        IconData {
            size: std::mem::size_of::<IconData>() as u32,
            hwnd: owner,
            id: 1,
            flags: 1 | 2 | 4,
            message: CLICK,
            icon,
            tip,
            state: 0,
            state_mask: 0,
            info: [0; 256],
            version: 0,
            info_title: [0; 64],
            info_flags: 0,
            guid: [0; 4],
            balloon_icon: 0,
        }
    }

    unsafe fn back(owner: isize) {
        let main = HIDDEN.swap(0, Relaxed);
        if main != 0 {
            Shell_NotifyIconW(2, &data(owner, 0));
            ShowWindow(main, 9);
            SetForegroundWindow(main);
        }
    }

    unsafe extern "system" fn proc(hwnd: isize, msg: u32, w: usize, l: isize) -> isize {
        match msg {
            // the timer: a minimized window goes behind the icon, but only when the icon could be shown
            0x0113 if HIDDEN.load(Relaxed) == 0 && ON.load(Relaxed) => {
                let mut main = 0isize;
                EnumThreadWindows(MAIN.load(Relaxed), first, &mut main as *mut isize as isize);
                if main != 0 && Shell_NotifyIconW(0, &data(hwnd, main)) != 0 {
                    HIDDEN.store(main, Relaxed);
                    ShowWindow(main, 0);
                }
            }
            0x0113 if !ON.load(Relaxed) => back(hwnd),
            // a click or a double click on the icon
            CLICK if matches!(l as u32 & 0xFFFF, 0x0202 | 0x0203) => back(hwnd),
            // the task bar was started anew and has forgotten the icon
            m if m != 0 && m == REBORN.load(Relaxed) => {
                let main = HIDDEN.load(Relaxed);
                if main != 0 && Shell_NotifyIconW(0, &data(hwnd, main)) == 0 {
                    back(hwnd);
                }
            }
            _ => return DefWindowProcW(hwnd, msg, w, l),
        }
        0
    }

    fn run() {
        let (class, task_bar) = (wide(CLASS), wide("TaskbarCreated"));
        // SAFETY: the strings end with 0 and outlive the calls; the window lives and dies with this thread
        unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            let c = Class {
                style: 0,
                proc,
                cls_extra: 0,
                wnd_extra: 0,
                instance,
                icon: 0,
                cursor: 0,
                background: 0,
                menu: std::ptr::null(),
                name: class.as_ptr(),
            };
            RegisterClassW(&c);
            // an ordinary window that is never shown: one for messages only would not hear of a new task bar
            let hwnd = CreateWindowExW(0, class.as_ptr(), class.as_ptr(), 0, 0, 0, 0, 0, 0, 0, instance, 0);
            if hwnd == 0 {
                return;
            }
            REBORN.store(RegisterWindowMessageW(task_bar.as_ptr()), Relaxed);
            SetTimer(hwnd, 1, 300, 0);
            let mut m = std::mem::zeroed::<Msg>();
            while GetMessageW(&mut m, 0, 0, 0) > 0 {
                DispatchMessageW(&m);
            }
        }
    }

    #[test]
    fn the_icon_record_has_the_size_the_system_expects() {
        assert_eq!(std::mem::size_of::<IconData>(), if cfg!(target_pointer_width = "64") { 976 } else { 956 });
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(crate) use super::tray;

#[cfg(target_os = "macos")]
pub mod tray {
    pub fn set(_on: bool, _de: bool) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_completed() {
        let d = std::env::temp_dir().join(format!("tp-ops-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("Alpha/inner")).unwrap();
        std::fs::create_dir_all(d.join("alps")).unwrap();
        std::fs::write(d.join("all.txt"), "x").unwrap();
        // after "cd": folders only, whatever the case
        assert_eq!(completions("cd al", &d), (3, vec!["Alpha".to_string(), "alps".to_string()]));
        // a path in any other line: files too
        assert_eq!(completions("view ./al", &d).1.len(), 3);
        assert_eq!(completions("cd Alpha/i", &d), (9, vec!["inner".to_string()]));
        // a plain word is no path, and the dots mean folders that are always there
        assert!(
            completions("al", &d).1.is_empty()
                && completions("cd ..", &d).1.is_empty()
                && completions("cd ", &d).1.is_empty()
        );
        let stop = AtomicBool::new(false);
        assert_eq!(count_until(&d, &stop), Some(1));
        stop.store(true, Ordering::Relaxed);
        assert_eq!(count_until(&d, &stop), None);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
