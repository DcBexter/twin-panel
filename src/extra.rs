//! What stands behind the menu entries that main.rs does not handle itself:
//! the folder tree, tabs, saved settings, FTP, and the tools of the Files, Mark, Commands and Net menus.
use super::{
    assoc, attrdlg, bars, cmds, cmpdlg, egui, favs, fsops, ftpdlg, mech, modes, more, mpsc, picks, places, pos2,
    renamer, startargs, syncdlg, sys, tools, tr, App, Arc, Ask, Busy, Cmd, Dlg, Duration, Job, Key, Mutex, Out, Panel,
    Path, PathBuf, Tree, TOOLS,
};
use crate::raw::{self, At, Raw};
use std::collections::HashSet;
use std::io::{self, Write};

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

/// Closes the tabs of side `a` except the open one and the locked ones.
pub fn close_other_tabs(app: &mut App, a: usize) {
    let open = app.tab[a];
    let keep: Vec<bool> = (0..app.tabs[a].len()).map(|k| k == open || app.tabs[a][k].x.lock != 0).collect();
    app.tab[a] = keep[..open].iter().filter(|k| **k).count();
    let mut k = 0;
    app.tabs[a].retain(|_| {
        k += 1;
        keep[k - 1]
    });
    if app.tabs[a].len() < 2 {
        app.tabs[a].clear();
        app.tab[a] = 0;
    }
    app.save_conf();
}

/// Writes one `key=value` line of the saved settings; line breaks in the value become spaces.
fn put_line(out: &mut String, k: &str, v: String) {
    *out += &format!("{k}={}\n", v.replace(['\n', '\r'], " "));
}

/// The lock and the own title of a tab, as the saved settings keep them.
fn tab_extra(t: &Panel) -> Option<String> {
    (t.x.lock != 0 || !t.x.title.is_empty())
        .then(|| format!("{}\t{}", t.x.lock, t.x.title.replace(['\t', '\r', '\n'], " ")))
}

impl Tree {
    /// The tree opened down to `dir`, with the cursor on it.
    pub fn new(dir: &Path, hidden: bool) -> Tree {
        let chain: Vec<&Path> = dir.ancestors().collect(); // dir first, the root last
        let root = chain.last().copied().unwrap_or(dir).to_path_buf();
        let mut t = Tree { rows: vec![(root, 0, false)], cur: 0, top: 0, vis: 0, scroll: 0.0 };
        for want in chain.iter().rev().skip(1) {
            t.toggle(t.cur, hidden);
            let depth = t.rows[t.cur].1 + 1;
            let same = |a: &Path| match (a.file_name(), want.file_name()) {
                (Some(a), Some(b)) if cfg!(windows) => a.eq_ignore_ascii_case(b),
                (a, b) => a == b,
            };
            let found = t
                .rows
                .iter()
                .enumerate()
                .skip(t.cur + 1)
                .take_while(|(_, r)| r.1 >= depth)
                .find(|(_, r)| r.1 == depth && same(&r.0))
                .map(|(n, _)| n);
            match found {
                Some(n) => t.cur = n,
                None => break, // hidden or gone: the cursor stays on the last folder found
            }
        }
        if t.rows.len() == 1 {
            t.toggle(0, hidden);
        }
        if more::tree_all() {
            more::tree_full(&mut t, hidden);
        }
        t
    }

    /// Opens or closes the branch of row `n`.
    pub fn toggle(&mut self, n: usize, hidden: bool) {
        let Some((path, depth, open)) = self.rows.get(n).cloned() else {
            return;
        };
        if open {
            let end = self.rows[n + 1..].iter().position(|r| r.1 <= depth).map_or(self.rows.len(), |k| n + 1 + k);
            if self.cur > n {
                self.cur = if self.cur < end { n } else { self.cur - (end - n - 1) };
            }
            self.rows.drain(n + 1..end);
        } else {
            let mut kids: Vec<String> = fsops::list_dir(&path, hidden)
                .unwrap_or_default()
                .into_iter()
                .filter(|e| e.is_dir)
                .map(|e| e.name)
                .collect();
            kids.sort_by_key(|k| k.to_lowercase());
            if self.cur > n {
                self.cur += kids.len();
            }
            self.rows.splice(n + 1..n + 1, kids.into_iter().map(|k| (path.at(k), depth + 1, false)));
        }
        self.rows[n].2 = !open;
    }

    pub fn reveal(&mut self) {
        if self.cur < self.top {
            self.top = self.cur;
        } else if self.vis > 0 && self.cur >= self.top + self.vis {
            self.top = self.cur + 1 - self.vis;
        }
    }

    /// Cursor keys in the tree; false = not a key of the tree.
    pub fn key(&mut self, key: Key, hidden: bool) -> bool {
        let last = self.rows.len().saturating_sub(1);
        let page = self.vis.max(2) - 1;
        let (depth, open) = self.rows.get(self.cur).map_or((0, false), |r| (r.1, r.2));
        match key {
            Key::ArrowUp => self.cur = self.cur.saturating_sub(1),
            Key::ArrowDown => self.cur = (self.cur + 1).min(last),
            Key::PageUp => self.cur = self.cur.saturating_sub(page),
            Key::PageDown => self.cur = (self.cur + page).min(last),
            Key::Home => self.cur = 0,
            Key::End => self.cur = last,
            Key::ArrowRight if !open => self.toggle(self.cur, hidden),
            Key::ArrowRight => self.cur = (self.cur + 1).min(last),
            Key::ArrowLeft if open => self.toggle(self.cur, hidden),
            // a closed folder: up to the one it lies in
            Key::ArrowLeft => {
                if let Some(up) = self.rows[..self.cur].iter().rposition(|r| r.1 < depth) {
                    self.cur = up;
                }
            }
            _ => return false,
        }
        self.reveal();
        true
    }
}

/// Four numbers "x,y,width,height" of a saved window; x and y are NaN when the place is not known.
pub fn parse_pos(v: &str) -> Option<[f32; 4]> {
    let n: Vec<f32> = v.split(',').map(|s| s.trim().parse().ok()).collect::<Option<_>>()?;
    let [mut x, mut y, w, h] = <[f32; 4]>::try_from(n).ok()?;
    if !(640.0..=20000.0).contains(&w) || !(360.0..=20000.0).contains(&h) {
        return None;
    }
    // whether a screen is there is asked where a window opens, see `sys::on_screen`
    if !(x.abs() <= 100000.0 && y.abs() <= 100000.0) {
        (x, y) = (f32::NAN, f32::NAN);
    }
    Some([x, y, w, h])
}

/// A name from an FTP server that is safe to use as a file name here and as one path step there.
pub fn ok_name(n: &str) -> bool {
    let stem = n.split('.').next().unwrap_or("").to_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")));
    !n.is_empty()
        && n != "."
        && n != ".."
        && !n.contains('/')
        && !n.chars().any(char::is_control)
        && (!cfg!(windows)
            || (!n.contains(['\\', ':', '*', '?', '"', '<', '>', '|']) && !n.ends_with(['.', ' ']) && !device))
}

pub fn rjoin(dir: &str, name: &str) -> String {
    format!("{}/{name}", dir.trim_end_matches('/'))
}

/// The file name of a list entry (the branch view lists files with their sub-folder).
pub fn leaf(n: &str) -> &str {
    n.rsplit(std::path::is_separator).next().unwrap_or(n)
}

/// What follows a step of work behind the panels: the same as `PanelX` holds for the one in front.
#[derive(Default)]
pub struct Chain {
    then: Option<super::cmds::JobEnd>,
    packq: Vec<super::pack::Req>,
    gone: super::arch::Gone,
    names: Option<u8>,
    /// it does not wait for the queue, and the queue not for it
    beside: bool,
}

impl Busy {
    /// Runs `f` in a thread of its own.
    pub fn start(title: &str, f: impl FnOnce(&tools::Stop, &Mutex<String>) -> Out + Send + 'static) -> Busy {
        let (tx, rx) = mpsc::channel();
        let stop = tools::Stop::default();
        let note = Arc::new(Mutex::new(String::new()));
        let (s, n) = (stop.clone(), note.clone());
        std::thread::spawn(move || {
            let _ = tx.send(f(&s, &n));
        });
        Busy { can_background: false, chain: None, title: title.into(), note, stop, rx }
    }
}

/// Whether this is a step of work that has its place in the queue.
pub fn queued(b: &Busy) -> bool {
    b.chain.as_ref().is_some_and(|c| !c.beside)
}

/// The time and the size of a file, to see that it was changed.
pub type Stamp = Option<(std::time::SystemTime, u64)>;

pub fn stamp(p: &Path) -> Stamp {
    let m = std::fs::metadata(p).ok()?;
    Some((m.modified().ok()?, m.len()))
}

pub fn say(note: &Mutex<String>, s: impl ToString) {
    if let Ok(mut n) = note.lock() {
        *n = s.to_string();
    }
}

/// A stopped tool says nothing, a failed one shows its error.
pub fn fail(e: io::Error) -> Out {
    if e.kind() == io::ErrorKind::Interrupted {
        Out::Msg(String::new(), String::new(), true)
    } else {
        Out::Err(e.to_string())
    }
}

/// Text that may stand between double quotes on a command line without changing the command.
pub fn shell_safe(s: &str) -> bool {
    !s.chars().any(|c| c.is_control() || "\"%$`!^".contains(c) || (!cfg!(windows) && c == '\\'))
}

/// Puts a `shell_safe` path where one of `marks` stands in a command line, or at the end when none does. It gets
/// quotes unless the mark stands between some already: a second pair would end those, and what follows a "&" in the
/// name would run as a command.
pub fn put_path(line: &str, marks: &[&str], path: &str) -> String {
    let (mut out, mut rest) = (String::new(), line);
    let (mut open, mut hit) = (None, false);
    while let Some(c) = rest.chars().next() {
        if let Some(mark) = marks.iter().find(|m| rest.starts_with(**m)) {
            hit = true;
            match open {
                None => out += &format!("\"{path}\""),
                Some('"') => out += path,
                Some(_) => out += &path.replace('\'', r"'\''"),
            }
            rest = &rest[mark.len()..];
            continue;
        }
        // only the shells outside Windows know single quotes
        if c == '"' || (c == '\'' && !cfg!(windows)) {
            open = match open {
                None => Some(c),
                Some(q) if q == c => None,
                other => other,
            };
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    if !hit {
        out += &format!(" \"{path}\"");
    }
    out.trim().to_string()
}

impl App {
    // ----- folder tree, quick view, tabs -----

    /// Keys while the active panel shows the tree; true = the key is used up.
    pub fn tree_key(&mut self, key: Key) -> bool {
        let a = self.active;
        let hidden = self.hidden;
        let Some(tree) = &mut self.panels[a].tree else {
            return false;
        };
        if key == Key::Enter && self.cmdline.is_empty() {
            if self.opts.tree_enter {
                // Enter shows the folder in the other panel, the tree keeps the keyboard
                if let Some(d) = tree.rows.get(tree.cur).map(|r| r.0.clone()) {
                    self.go = Some((1 - a, d));
                }
            } else {
                self.active = 1 - a; // the folder is open in the other panel already
            }
            return true;
        }
        let before = tree.rows.get(tree.cur).map(|r| r.0.clone());
        if !tree.key(key, hidden) {
            return false;
        }
        let now = tree.rows.get(tree.cur).map(|r| r.0.clone());
        if let Some(d) = now.filter(|d| Some(d) != before.as_ref()) {
            self.panels[a].dir = d.clone();
            if !self.opts.tree_enter {
                self.go = Some((1 - a, d));
            }
        }
        true
    }

    /// Shows tab `k` of side `i`: the open tab goes back to its slot, the other one comes out.
    pub fn tab_switch(&mut self, i: usize, k: usize) {
        let cur = self.tab[i];
        if k == cur || k >= self.tabs[i].len() {
            return;
        }
        std::mem::swap(&mut self.panels[i], &mut self.tabs[i][cur]);
        std::mem::swap(&mut self.panels[i], &mut self.tabs[i][k]);
        self.tab[i] = k;
        self.x.last_tab[i] = cur;
        self.rename = None;
        // one file type filter for all tabs unless the settings keep them apart
        if !self.set.on("tabs.angezeigte_dateitypen_separa") {
            let (filter, execs) = (self.tabs[i][cur].x.filter.clone(), self.tabs[i][cur].x.execs);
            (self.panels[i].x.filter, self.panels[i].x.execs) = (filter, execs);
        }
        // a tab locked with folder changes allowed starts again in its own folder
        let back = self.set.on("tabs.zurueck_zum_gesperrten");
        let p = &mut self.panels[i];
        if back && p.x.lock == 2 && fsops::there(&p.x.base) && p.zip.is_none() && p.remote.is_none() {
            p.dir = p.x.base.clone();
        }
        self.reload();
        self.save_conf();
        self.open_far(i);
    }

    // ----- saved settings -----

    /// Everything beyond language, hidden files and the two folders; only what differs from the defaults.
    pub fn conf_extra(&self) -> String {
        let mut out = String::new();
        self.conf_views(&mut out);
        self.conf_history(&mut out);
        self.conf_settings(&mut out);
        self.conf_lists(&mut out);
        self.conf_tabs(&mut out);
        out
    }

    /// The list style, columns and view mode of both panels.
    fn conf_views(&self, out: &mut String) {
        for (i, p) in self.panels.iter().enumerate() {
            self.conf_view(i, p, out);
        }
    }

    /// The list style, columns, view mode, order and cursor of panel `i`.
    fn conf_view(&self, i: usize, p: &Panel, out: &mut String) {
        // the list style of program start stays when new ones are not to be saved
        let mode = if self.opts.save_mode { p.mode } else { self.start_state.1[i] };
        if mode != 0 {
            put_line(out, &format!("mode{i}"), mode.to_string());
        }
        if p.x.cols != 0 {
            put_line(out, &format!("cols{i}"), p.x.cols.to_string());
        }
        if p.x.vmode != 0 {
            put_line(out, &format!("vmode{i}"), p.x.vmode.to_string());
        }
        let sort = if self.opts.save_mode { modes::order_text(p) } else { self.x.start_sort[i].clone() };
        if sort != modes::order_text(&Panel::default()) {
            put_line(out, &format!("sort{i}"), sort);
        }
        if let Some(e) = p.cur().filter(|e| e.name != "..") {
            put_line(out, &format!("focus{i}"), e.name.clone());
        }
    }

    /// The command lines and the visited folders.
    fn conf_history(&self, out: &mut String) {
        if self.opts.save_cmds {
            for c in self.cmd_hist.iter().rev() {
                put_line(out, "cmd", c.clone());
            }
        }
        if self.opts.hist_save {
            for (i, p) in self.panels.iter().enumerate() {
                for h in p.hist.iter().filter(|h| **h != p.dir) {
                    put_line(out, &format!("hist{i}"), h.text());
                }
            }
        }
    }

    /// The settings switches, the free settings and the window position.
    fn conf_settings(&self, out: &mut String) {
        if self.vertical {
            put_line(out, "vertical", "1".into());
        }
        // a switch set for this run alone is written as it was before
        let mut set = self.set.clone();
        for (k, (temp, kept)) in self.x.unsaved.iter().filter(|u| *u.0 != "hidden") {
            if set.on(k) == *temp {
                set.set(k, if *kept { "1" } else { "0" });
            }
        }
        for (k, v) in set.lines() {
            put_line(out, &format!("set.{k}"), v);
        }
        for (k, v) in self.set.free_lines() {
            put_line(out, &format!("free.{k}"), v.clone());
        }
        if let Some([x, y, w, h]) = self.pos {
            put_line(out, "pos", format!("{x},{y},{w},{h}"));
        }
        if self.x.maxed {
            put_line(out, "maxed", "1".into());
        }
    }

    /// The button bars that differ from the built-in ones, the hotlist, the menu starts and the connections.
    fn conf_lists(&self, out: &mut String) {
        // a bar that is not the built-in one: its number first, then its buttons
        for (k, bar) in self.bars.iter().enumerate() {
            if *bar != bars::standard(k) {
                put_line(out, "barset", k.to_string());
                for b in bar {
                    put_line(out, "btn", b.line(k));
                }
            }
        }
        for h in &self.hot {
            put_line(out, "hot", h.join("\t"));
        }
        for s in &self.starts {
            put_line(out, "start", s.join("\t"));
        }
        // Saved credentials are sealed by the connection editor.
        if startargs::SERVERS.get().is_none() {
            out.push_str(&self.servers_text());
        }
        for l in &self.x.servers_kept {
            put_line(out, "ftp", l.clone());
        }
    }

    /// The saved connections, one a line.
    pub fn servers_text(&self) -> String {
        let mut out = String::new();
        for f in &self.ftps {
            put_line(&mut out, "ftp", f.line());
        }
        out
    }

    /// The tabs of both sides; a single tab keeps its lock and title too.
    fn conf_tabs(&self, out: &mut String) {
        for (i, tabs) in self.tabs.iter().enumerate() {
            if tabs.len() > 1 {
                self.conf_tab_list(out, i, tabs);
            } else if let Some(x) = tab_extra(&self.panels[i]) {
                put_line(out, &format!("tabx{i}"), x);
            }
        }
    }

    /// The tabs of side `i` with more than one tab: each folder with its lock and title, and the open tab.
    fn conf_tab_list(&self, out: &mut String, i: usize, tabs: &[Panel]) {
        // lock and own title follow the tab they belong to
        for (k, t) in tabs.iter().enumerate() {
            let t = if k == self.tab[i] { &self.panels[i] } else { t };
            put_line(out, &format!("tab{i}"), t.dir.text());
            if let Some(far) = t.far() {
                put_line(out, &format!("tabr{i}"), far);
            }
            if let Some(x) = tab_extra(t) {
                put_line(out, &format!("tabx{i}"), x);
            }
            // the open tab's list is the panel's own, saved with it
            if self.opts.save_mode && k != self.tab[i] {
                let view = format!("{}\t{}\t{}\t{}", t.mode, t.x.cols, t.x.vmode, modes::order_text(t));
                put_line(out, &format!("tabv{i}"), view);
            }
        }
        put_line(out, &format!("tabpos{i}"), self.tab[i].to_string());
    }

    /// One saved line; anything that does not fit is left at its default.
    pub fn conf_line(&mut self, k: &str, v: &str) {
        let side = k.ends_with('1') as usize;
        match k {
            "mode0" | "mode1" | "cols0" | "cols1" | "vmode0" | "vmode1" | "vertical" | "sort0" | "sort1" | "focus0"
            | "focus1" => self.conf_view_line(k, side, v),
            "cmd" | "hist0" | "hist1" => self.conf_history_line(k, side, v),
            _ if k.starts_with("set.") => self.set.load(&k[4..], v),
            _ if k.starts_with("free.") => self.set.set_free(&k[5..], v),
            "trash" | "rmb" | "brackets" | "showbar" | "showcmd" | "showfkeys" | "sizefmt" | "editor" => {
                self.conf_old_line(k, v)
            }
            "pos" => self.pos = parse_pos(v),
            "maxed" => self.x.maxed = v == "1",
            "bar" | "barset" | "btn" => self.conf_bar_line(k, v),
            "hot" | "start" | "ftp" => self.conf_list_line(k, v),
            "tab0" | "tab1" | "tabpos0" | "tabpos1" | "tabr0" | "tabr1" | "tabx0" | "tabx1" | "tabv0" | "tabv1" => {
                self.conf_tab_line(k, side, v)
            }
            _ => {}
        }
    }

    /// The list style, columns, view mode of a panel and the vertical layout.
    fn conf_view_line(&mut self, k: &str, side: usize, v: &str) {
        match k {
            "mode0" | "mode1" => {
                if let Some(m) = v.parse::<u8>().ok().filter(|m| *m < 5) {
                    self.panels[side].mode = m;
                }
            }
            "cols0" | "cols1" => self.panels[side].x.cols = v.parse().unwrap_or(0).min(200),
            "vmode0" | "vmode1" => self.panels[side].x.vmode = v.parse().unwrap_or(0).min(200),
            "vertical" => self.vertical = v == "1",
            "sort0" | "sort1" => {
                modes::order_read(&mut self.panels[side], v);
                self.x.start_sort[side] = v.into();
            }
            "focus0" | "focus1" => self.x.start_at[side] = Some(v.into()),
            _ => {}
        }
    }

    /// The command lines and the folders visited.
    fn conf_history_line(&mut self, k: &str, side: usize, v: &str) {
        match k {
            "cmd" => {
                self.cmd_hist.insert(0, v.into());
                self.cmd_hist.truncate(mech::CMD_HISTORY);
            }
            // earlier folders stand before the one the panel shows
            "hist0" | "hist1" => {
                let p = &mut self.panels[side];
                if (Path::new(v).is_absolute() || places::is_address(v)) && p.hist.len() < 10000 {
                    p.hist.insert(p.hist.len() - 1, raw::path(v));
                    p.hist_pos = p.hist.len() - 1;
                }
            }
            _ => {}
        }
    }

    /// Lines of the earlier, small settings window.
    fn conf_old_line(&mut self, k: &str, v: &str) {
        let on = v == "1";
        match k {
            "trash" => self.set.load("kopieren.f8_entf_loescht", v),
            "rmb" => self.set.load("operation.markieren_mit_der", if on { "0" } else { "1" }),
            "brackets" => self.set.load("ansicht.zeige_eckige_klammern", v),
            "showbar" => self.set.load("layout.buttonbar", v),
            "showcmd" => self.set.load("layout.kommandozeile", v),
            "showfkeys" => self.set.load("layout.funktionstastenknoepfe", v),
            "sizefmt" => self.set.load("format.groesse_liste", if v == "2" { "3" } else { v }),
            "editor" => self.set.load("viewer.editor", v),
            _ => {}
        }
    }

    /// The button bars: the built-in one replaced by the saved ids, or the buttons of a bar.
    fn conf_bar_line(&mut self, k: &str, v: &str) {
        match k {
            "bar" => {
                let known = |id: &u8| *id == 255 || TOOLS.iter().any(|t| t.0 == *id);
                let ids: Option<Vec<u8>> =
                    v.split(',').filter(|s| !s.is_empty()).map(|s| s.parse().ok().filter(known)).collect();
                if let Some(ids) = ids {
                    self.bars[0] = bars::from_ids(&ids);
                }
            }
            "barset" => {
                if let Some(k) = v.parse::<usize>().ok().filter(|k| *k < 3) {
                    self.bars[k].clear();
                }
            }
            "btn" => {
                if let Some((k, b)) = bars::Btn::parse(v).filter(|(k, _)| self.bars[*k].len() < bars::MAX) {
                    self.bars[k].push(b);
                }
            }
            _ => {}
        }
    }

    /// The hotlist, the menu starts and the saved connections.
    fn conf_list_line(&mut self, k: &str, v: &str) {
        match k {
            "hot" => {
                let f = match v.split('\t').collect::<Vec<_>>()[..] {
                    [t, c, d] => favs::fav(t, c, d),
                    // earlier versions kept the folder alone
                    _ if Path::new(v).is_absolute() => favs::fav(&v.replace('&', "&&"), v, ""),
                    _ => return,
                };
                if self.hot.len() < favs::MAX {
                    self.hot.push(f);
                }
            }
            "start" => {
                let mut p = v.splitn(3, '\t').map(str::to_string);
                if let (Some(t), Some(c)) = (p.next(), p.next()) {
                    self.starts.push([t, c, p.next().unwrap_or_default()]);
                }
            }
            // another file holds the connections in use: these are only kept
            "ftp" if startargs::SERVERS.get().is_some() => self.x.servers_kept.push(v.into()),
            "ftp" => {
                if let Some(e) = ftpdlg::Entry::parse(v) {
                    self.ftps.push(e);
                }
            }
            _ => {}
        }
    }

    /// The tabs of a side: their folders, the open one, and the lock and title of the last tab.
    fn conf_tab_line(&mut self, k: &str, side: usize, v: &str) {
        match k {
            "tab0" | "tab1" => {
                if fsops::worth_a_try(Path::new(v)) {
                    self.tabs[side].push(Panel { dir: v.into(), hist: vec![v.into()], ..Default::default() });
                }
            }
            // the open tab stays on this computer: a start of the program connects to nothing
            "tabr0" | "tabr1" if places::is_address(v) => {
                if let Some(p) = self.tabs[side].last_mut() {
                    p.x.far = Some(v.into());
                }
            }
            "tabpos0" | "tabpos1" => self.tab[side] = v.parse().unwrap_or(0),
            "tabx0" | "tabx1" => {
                if let Some((lock, title)) = v.split_once('\t') {
                    let p = match self.tabs[side].last_mut() {
                        Some(p) => p,
                        None => &mut self.panels[side],
                    };
                    p.x.lock = lock.parse::<u8>().unwrap_or(0).min(2);
                    p.x.title = title.chars().take(100).collect();
                    p.x.base = p.dir.clone();
                }
            }
            "tabv0" | "tabv1" => {
                let Some(p) = self.tabs[side].last_mut() else { return };
                let f: Vec<&str> = v.split('\t').collect();
                let num = |n: usize| f.get(n).and_then(|t| t.parse::<usize>().ok()).unwrap_or(0);
                p.mode = num(0).min(4) as u8;
                (p.x.cols, p.x.vmode) = (num(1).min(200), num(2).min(200));
                modes::order_read(p, f.get(3).copied().unwrap_or_default());
            }
            _ => {}
        }
    }

    /// After the last saved line.
    pub fn conf_done(&mut self) {
        for i in 0..2 {
            let n = self.tabs[i].len();
            if n < 2 {
                self.tabs[i].clear();
                self.tab[i] = 0;
            } else {
                self.tab[i] = self.tab[i].min(n - 1);
                // the open tab lives in the panel, its slot only carried the saved lines
                let x = &self.tabs[i][self.tab[i]].x;
                let (lock, title) = (x.lock, x.title.clone());
                (self.panels[i].x.lock, self.panels[i].x.title) = (lock, title);
            }
            self.panels[i].x.base = self.panels[i].dir.clone();
        }
        self.opts_changed();
        self.often_load();
        self.reload();
        // the cursor goes back to where it stood when the program ended
        for i in 0..2 {
            if let Some(n) = self.x.start_at[i].take() {
                self.panels[i].resort(Some(&n));
            }
        }
    }

    // ----- long-running work -----

    /// Starts a copy: in front of the panels, or in the background queue when that button was pressed.
    pub fn start(&mut self, job: Job) {
        if std::mem::take(&mut self.queue) {
            self.land = None;
            self.bg.push(job);
            self.bg_open = true;
        } else {
            self.job = Some(job);
        }
    }

    /// Runs `f` in a thread of its own; the window shows `title` and a cancel button meanwhile.
    pub fn spawn(&mut self, title: &str, f: impl FnOnce(&tools::Stop, &Mutex<String>) -> Out + Send + 'static) {
        self.busy = Some(Busy { can_background: self.x.free, ..Busy::start(title, f) });
        self.x.ftp_since = None;
    }

    /// Puts work of several steps into the queue; `f` begins it once its turn comes.
    pub fn line_up(&mut self, title: &str, what: String, f: impl FnOnce(&mut App) + 'static) {
        // an empty job waits like the others, and ends as soon as it may begin
        let chain = Chain { then: Some(Box::new(|app: &mut App, _| f(app))), ..Default::default() };
        let mut job = Job::default();
        (job.title, job.current, job.chain) = (title.into(), what, Some(chain.into()));
        self.bg.push(job);
        self.bg_open = true;
    }

    /// The work in front goes on behind the panels, with all that follows it: beside the queue, or in it at the place `at`.
    pub fn go_behind(&mut self, beside: bool, at: usize) {
        let chain = std::mem::take(&mut self.x.free).then(|| {
            let x = &mut self.x;
            let (then, packq, gone) = (x.then.take(), std::mem::take(&mut x.packq), x.arc_gone.take());
            Box::new(Chain { then, packq, gone, names: x.pack_names.take(), beside })
        });
        self.x.behind = None;
        if let Some(b) = self.busy.take() {
            self.x.checks_bg.push(Busy { chain, ..b });
        } else if let Some(mut j) = self.job.take() {
            (j.beside, j.paused, j.chain) = (beside, false, chain);
            self.bg.insert(at.min(self.bg.len()), j);
        }
        self.bg_open = true;
    }

    /// A step behind the panels is done: `f` ends it in front, where a question can come up, and the next step goes
    /// back behind them.
    // ponytail: it waits for that until nothing else is in front; a state of its own for each work would lift it
    fn step_behind(&mut self, chain: Chain, f: impl FnOnce(&mut App)) {
        let marks = self.marks();
        let x = &mut self.x;
        (x.then, x.packq, x.arc_gone, x.pack_names) = (chain.then, chain.packq, chain.gone, chain.names);
        (x.free, x.behind) = (true, Some(chain.beside));
        f(self);
        self.mark_again(&marks);
        self.back_behind();
    }

    /// Once a frame: what was answered for work behind the panels goes on there; nothing in front ends it.
    fn back_behind(&mut self) {
        let works = self.busy.is_some() || self.job.is_some();
        match self.x.behind {
            Some(beside) if works => self.go_behind(beside, 0),
            _ if !works && matches!(self.dlg, Dlg::None) && self.x.back.is_empty() => {
                (self.x.free, self.x.behind) = (false, None);
                // a question was closed instead of answered: the runs that waited for it are given up
                (self.x.packq, self.x.arc_gone) = (Vec::new(), None);
            }
            _ => {}
        }
    }

    pub fn spawn_checksum(
        &mut self,
        title: &str,
        f: impl FnOnce(&tools::Stop, &Mutex<String>) -> Out + Send + 'static,
    ) {
        self.spawn(title, f);
        if let Some(worker) = &mut self.busy {
            worker.can_background = true;
        }
    }

    fn finish_background_check(&mut self, ctx: &egui::Context) {
        if self.x.checks_bg.is_empty() || !self.idle(ctx) || !self.x.back.is_empty() {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(100));
        for i in 0..self.x.checks_bg.len() {
            // the step that runs cannot be paused; the one after it waits
            if self.bg_pause && queued(&self.x.checks_bg[i]) {
                continue;
            }
            let result = match self.x.checks_bg[i].rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => continue,
                Err(mpsc::TryRecvError::Disconnected) => Out::Err(
                    tr(self.de, "Prüfsummenauftrag unerwartet beendet.", "Checksum job ended unexpectedly.").into(),
                ),
                Ok(out) => out,
            };
            if let Some(chain) = self.x.checks_bg.remove(i).chain {
                self.step_behind(*chain, |app| app.busy_done(result));
                break;
            }
            match result {
                Out::Msg(title, text, true) => {
                    self.reload_keep();
                    if !text.is_empty() {
                        self.info(&title, text);
                    }
                }
                Out::Err(e) => {
                    self.reload_keep();
                    self.error(e);
                }
                other => self.busy_done(other),
            }
            break;
        }
    }

    pub fn work_more(&mut self, ctx: &egui::Context) {
        self.queue = false;
        if let Some(b) = &self.busy {
            match b.rx.try_recv() {
                Ok(out) => {
                    self.busy = None;
                    self.busy_done(out);
                }
                Err(mpsc::TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(50)),
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.busy = None;
                    self.reload();
                    let text =
                        tr(self.de, "Der Vorgang wurde unerwartet beendet.", "The operation ended unexpectedly.");
                    self.error(text);
                }
            }
        }
        self.back_behind();
        self.finish_background_check(ctx);
        self.work_bg(ctx);
    }

    /// The jobs in the background: one of the queue at a time, and those that run beside it.
    fn work_bg(&mut self, ctx: &egui::Context) {
        if self.bg.is_empty() {
            return;
        }
        // among them those that came behind the panels in this very frame
        self.conf_jobs();
        if let Some(n) = self.step_jobs(ctx) {
            self.job_done(ctx, n);
        }
    }

    /// Lets the background jobs work a little; the place of the first one that is finished.
    fn step_jobs(&mut self, ctx: &egui::Context) -> Option<usize> {
        let free = matches!(self.dlg, Dlg::None);
        let idle = self.idle(ctx) && self.x.back.is_empty();
        // a step of the queue's work that is no job, or its question, holds the others too
        let mut turn = self.x.behind != Some(false) && !self.x.checks_bg.iter().any(queued);
        for (n, j) in self.bg.iter_mut().enumerate() {
            j.paused = self.bg_pause || !(j.beside || std::mem::take(&mut turn));
            if j.ask.is_some() {
                self.bg_open = true; // the question shows in the transfers window
                continue;
            }
            // a finished copy with errors waits until its message can be shown
            if j.step(Duration::from_millis(8)) {
                let ready = [j.errors.is_empty() || free, idle][usize::from(j.chain.is_some())];
                if ready {
                    return Some(n);
                }
                ctx.request_repaint_after(Duration::from_millis(100));
            } else if !j.paused {
                // at once while there is work, a little later while it waits
                ctx.request_repaint_after(Duration::from_millis(40 * u64::from(j.slow())));
            }
        }
        None
    }

    /// Takes the finished job `n` out of the list and tells what went wrong.
    fn job_done(&mut self, ctx: &egui::Context, n: usize) {
        ctx.request_repaint();
        let mut job = self.bg.remove(n);
        self.job_sound(&job);
        if let Some(chain) = job.chain.take() {
            return self.step_behind(*chain, |app| {
                app.reload();
                app.job_end(job);
            });
        }
        self.reload_keep();
        if !job.errors.is_empty() {
            let text = self.job_report(&job.errors);
            super::admin::report(self, text, job.denied);
        }
    }

    fn busy_done(&mut self, out: Out) {
        match out {
            Out::Msg(title, text, reload) => {
                if reload {
                    self.reload();
                }
                if !text.is_empty() {
                    self.info(&title, text);
                }
            }
            Out::Err(e) => {
                self.reload();
                // the window the work was started from comes back once the message is closed
                if matches!(self.dlg, Dlg::Tool(_)) {
                    self.x.back.push(std::mem::replace(&mut self.dlg, Dlg::None));
                }
                self.error(e);
            }
            Out::Then(f) => f(self),
        }
    }

    /// Reads both panels again and keeps what was marked.
    pub fn reload_keep(&mut self) {
        let marks = self.marks();
        self.reload();
        self.mark_again(&marks);
    }

    /// The names marked in both panels.
    fn marks(&self) -> [HashSet<String>; 2] {
        [0, 1].map(|i| {
            let marked = self.panels[i].entries.iter().filter(|e| e.selected);
            marked.map(|e| e.name.clone()).collect()
        })
    }

    fn mark_again(&mut self, marks: &[HashSet<String>; 2]) {
        for (p, m) in self.panels.iter_mut().zip(marks) {
            for e in &mut p.entries {
                e.selected = m.contains(&e.name);
            }
        }
    }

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

    // ----- answers of the input window -----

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

    // ----- the menu commands -----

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

    fn toggle_tree(&mut self, a: usize) {
        if self.panels[a].tree.is_none() {
            if self.in_zip() {
                return;
            }
            self.tree_set(a);
        } else {
            self.panels[a].tree = None;
        }
        self.rename = None;
        self.reload();
    }

    fn toggle_quick(&mut self, o: usize) {
        self.x.sepq = false;
        self.quick = if self.quick.is_some() { None } else { Some(o) };
        self.qcache = None;
    }

    fn close_other_tabs_cmd(&mut self, a: usize, de: bool) {
        if self.tabs[a].len() < 2 {
            return;
        }
        // locked tabs stay
        let close = move |app: &mut App| close_other_tabs(app, a);
        if self.opts.tab_confirm {
            self.dlg = Dlg::Confirm {
                title: tr(de, "Ordner-Tabs", "Folder tabs").into(),
                text: tr(de, "Alle anderen Tabs schließen?", "Close all other tabs?").into(),
                yes: Some(Box::new(close)),
            };
        } else {
            close(self);
        }
    }

    pub fn close_tab(&mut self, a: usize) {
        let (n, t) = (self.tabs[a].len(), self.tab[a]);
        if n < 2 {
            return;
        }
        let to = if t + 1 < n { t + 1 } else { t - 1 };
        self.tab_switch(a, to);
        self.tabs[a].remove(t);
        if to > t {
            self.tab[a] = to - 1;
        }
        if self.tabs[a].len() < 2 {
            self.tabs[a].clear();
            self.tab[a] = 0;
        }
        self.save_conf();
    }

    fn step_tab(&mut self, a: usize, d: i8) {
        let n = self.tabs[a].len() as i64;
        if n > 1 {
            let k = (self.tab[a] as i64 + d as i64).rem_euclid(n) as usize;
            self.tab_switch(a, k);
        }
    }

    /// The first frame: a window restored onto a screen that is gone moves to the middle of the screen.
    pub fn place_window(&mut self, ctx: &egui::Context) {
        self.x.scale = ctx.pixels_per_point();
        if self.x.placed {
            return;
        }
        let Some(outer) = ctx.input(|i| i.viewport().outer_rect) else { return };
        self.x.placed = true;
        if !sys::on_screen(outer.min.x, outer.min.y, ctx.pixels_per_point()) {
            if let Some(cmd) = egui::ViewportCommand::center_on_screen(ctx) {
                ctx.send_viewport_cmd(cmd);
            }
        }
    }

    fn save_position(&mut self, ctx: &egui::Context, de: bool) {
        let (outer, inner) = ctx.input(|i| (i.viewport().outer_rect, i.viewport().inner_rect));
        let size = inner.map_or(ctx.content_rect().size(), |r| r.size());
        // not every system tells where a window is
        let at = outer.map_or(pos2(f32::NAN, f32::NAN), |r| r.min);
        self.x.maxed = ctx.input(|i| i.viewport().maximized).unwrap_or(false);
        // of a window that fills the screen the size before stays
        if !self.x.maxed {
            self.pos = Some([at.x, at.y, size.x, size.y]);
        }
        self.save_conf();
        let text =
            tr(de, "Position und Größe des Fensters sind gespeichert.", "The window's position and size are saved.");
        self.info(tr(de, "Position speichern", "Save position"), text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A window restored to a place without a screen moves to the middle, once; one on a screen stays.
    #[test]
    fn window_of_a_missing_screen_comes_back() {
        let moves = |x: f32| {
            let mut app = App::new(Some(std::env::temp_dir().join("unused.png")));
            let ctx = egui::Context::default();
            let mut input = egui::RawInput::default();
            let me = input.viewports.entry(egui::ViewportId::ROOT).or_default();
            me.outer_rect = Some(egui::Rect::from_min_size(pos2(x, 10.0), egui::vec2(800.0, 600.0)));
            me.monitor_size = Some(egui::vec2(1920.0, 1080.0));
            let mut sent = 0;
            for _ in 0..2 {
                let mut out = ctx.run_ui(input.clone(), |ui| app.place_window(ui.ctx()));
                out.textures_delta.clear();
                let all = &out.viewport_output[&egui::ViewportId::ROOT].commands;
                sent += all.iter().filter(|c| matches!(c, egui::ViewportCommand::OuterPosition(_))).count();
            }
            sent
        };
        assert_eq!(moves(10.0), 0);
        // elsewhere the system itself places windows
        assert_eq!(moves(-90000.0), usize::from(cfg!(windows)));
    }

    /// Work in front and behind the panels ends while the window is minimized, with the steps that follow it.
    #[test]
    fn work_goes_on_in_a_minimized_window() {
        let names: Vec<String> = (0..200).map(|n| format!("in/{n}.txt")).collect();
        let files: Vec<(&str, &str)> = names.iter().map(|n| (n.as_str(), "x")).chain([("a/", "")]).collect();
        let mut r = crate::e2e::Rig::new("minimized", &files);
        let copy = |r: &crate::e2e::Rig, to: &str| Job::copy("t", vec![(r.p("in"), r.p(to))], false);
        // a thread, then a job of several runs, then what follows the job
        let (from, to, next) = (r.p("in"), r.p("a/one"), copy(&r, "a/two"));
        r.app.x.then = Some(Box::new(|app: &mut App, whole| {
            assert!(whole);
            app.start(next);
        }));
        let first = move |app: &mut App| app.start(Job::copy("t", vec![(from, to)], false));
        r.app.spawn("t", |_, _| Out::Then(Box::new(first)));
        r.app.bg.push(copy(&r, "a/three"));
        r.hidden(|app| app.busy.is_none() && app.job.is_none() && app.bg.is_empty());
        for to in ["a/one", "a/two", "a/three"] {
            assert_eq!(std::fs::read_dir(r.p(to)).unwrap().count(), 200, "{to}");
        }
        assert!(r.calm());
    }

    /// Closing the minimized window does not break off a copy: it comes back and asks.
    #[test]
    fn a_minimized_window_asks_before_it_ends_a_copy() {
        use egui::ViewportCommand as V;
        let mut r = crate::e2e::Rig::new("minimized-end", &[("in/a.txt", "x"), ("a/", "")]);
        let mut input = egui::RawInput::default();
        let me = input.viewports.entry(egui::ViewportId::ROOT).or_default();
        (me.minimized, me.events) = (Some(true), vec![egui::ViewportEvent::Close]);
        assert!(r.hidden_frame(&input).is_empty(), "nothing runs: it may close");
        let mut job = Job::copy("t", vec![(r.p("in"), r.p("a/in"))], false);
        job.paused = true;
        r.app.start(job);
        assert_eq!(r.hidden_frame(&input), [V::CancelClose, V::Minimized(false)]);
        r.settle();
        assert!(r.find(egui::Role::Button, "Weiterarbeiten", 0).is_some());
    }

    #[test]
    fn saved_window_positions() {
        assert_eq!(parse_pos("10,20,1024,768"), Some([10.0, 20.0, 1024.0, 768.0]));
        assert_eq!(parse_pos("10,20,100,768"), None); // too small to use
        assert_eq!(parse_pos("10,20,1024"), None);
        assert_eq!(parse_pos("a,b,c,d"), None);
        let p = parse_pos("NaN,NaN,1024,768").unwrap();
        assert!(p[0].is_nan() && p[1].is_nan() && p[2] == 1024.0);
        assert!(parse_pos("1e9,0,1024,768").unwrap()[0].is_nan());
    }

    #[test]
    fn names_from_a_server_stay_inside_the_folder() {
        for bad in ["", ".", "..", "a/b", "a\nb"] {
            assert!(!ok_name(bad), "{bad:?}");
        }
        assert!(ok_name("a.txt") && ok_name(".profile"));
        if cfg!(windows) {
            for bad in ["..\\x", "c:x", "a*", "nul", "COM1.txt", "end.", "end "] {
                assert!(!ok_name(bad), "{bad:?}");
            }
        }
        assert_eq!(rjoin("/", "a"), "/a");
        assert_eq!(rjoin("/pub/", "a"), "/pub/a");
    }

    /// A `\` is a character like any other in a name on Linux.
    #[test]
    fn the_name_behind_the_folders() {
        assert_eq!(leaf(&Path::new("sub").join("a.txt").text()), "a.txt");
        assert_eq!(leaf("plain"), "plain");
        assert_eq!(leaf("a\\b.txt"), if cfg!(windows) { "b.txt" } else { "a\\b.txt" });
    }

    #[test]
    fn command_lines_refuse_active_characters() {
        assert!(shell_safe("C:\\Users\\me\\My Files") || !cfg!(windows));
        assert!(shell_safe("/home/me/my files"));
        for bad in ["a\"b", "%PATH%", "$HOME", "`id`", "a!b", "a^b", "a\nb"] {
            assert!(!shell_safe(bad), "{bad:?}");
        }
    }

    #[test]
    fn tree_opens_down_to_the_folder() {
        let base = std::env::temp_dir().join(format!("twin-panel-tree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("a").join("b")).unwrap();
        std::fs::create_dir_all(base.join("c")).unwrap();
        let mut t = Tree::new(&base.join("a"), true);
        assert_eq!(t.rows[t.cur].0, base.join("a"));
        assert!(!t.rows[t.cur].2);
        let n = t.rows.len();
        t.toggle(t.cur, true); // open: b appears below
        assert_eq!(t.rows.len(), n + 1);
        assert_eq!(t.rows[t.cur + 1].0, base.join("a").join("b"));
        assert!(t.key(Key::ArrowDown, true) && t.key(Key::ArrowLeft, true)); // from b back up to a
        assert_eq!(t.rows[t.cur].0, base.join("a"));
        t.toggle(t.cur, true); // close
        assert_eq!(t.rows.len(), n);
        assert_eq!(t.rows[t.cur + 1].0, base.join("c"));
        let _ = std::fs::remove_dir_all(&base);
    }
}
