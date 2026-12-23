//! What stands behind the menu entries that main.rs does not handle itself:
//! the folder tree, tabs, saved settings, FTP, and the tools of the Files, Mark, Commands and Net menus.
use super::{
    assoc, attrdlg, bars, cmds, cmpdlg, copydlg, egui, favs, fsops, ftp, ftpdlg, mech, modes, more, mpsc, picks, pos2,
    renamer, startargs, syncdlg, tools, tr, viewer, views, watch, wire, App, Arc, Ask, Busy, Cmd, Dlg, Duration, Entry,
    Instant, Job, Key, Mutex, Ordering, Out, Panel, Path, PathBuf, Tree, TOOLS, VIEW_MAX,
};
use std::collections::HashSet;
use std::io::{self, Read, Write};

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
        // ponytail: the list stays in the temp folder; the printing program still needs it after we return
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
        let p = std::env::temp_dir().join(format!("twin-panel-list-{}-{nanos}.txt", std::process::id()));
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&p)
            .and_then(|mut f| f.write_all(list.as_bytes()))
            .map(|_| p)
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
            self.rows.splice(n + 1..n + 1, kids.into_iter().map(|k| (path.join(k), depth + 1, false)));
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
    // ponytail: a place saved on a screen that is gone stays off-screen; check against the screens if that bites
    if !(x.abs() <= 100000.0 && y.abs() <= 100000.0) {
        (x, y) = (f32::NAN, f32::NAN);
    }
    Some([x, y, w, h])
}

/// A name from an FTP server that is safe to use as a file name here and as one path step there.
fn ok_name(n: &str) -> bool {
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

/// The folder `path` on the server as list entries.
pub fn remote_list(ftp: &mut ftp::Ftp, path: &str) -> io::Result<Vec<Entry>> {
    Ok(ftp
        .list(path)?
        .into_iter()
        .filter(|it| ok_name(&it.name))
        .enumerate()
        .map(|(n, it)| Entry {
            size: if it.is_dir { 0 } else { it.size },
            name: it.name,
            is_dir: it.is_dir,
            mtime: it.mtime,
            date: it.date,
            order: n,
            ..Default::default()
        })
        .collect())
}

pub fn rjoin(dir: &str, name: &str) -> String {
    format!("{}/{name}", dir.trim_end_matches('/'))
}

/// The file name of a list entry (the branch view lists files with their sub-folder).
pub fn leaf(n: &str) -> &str {
    n.rsplit(std::path::MAIN_SEPARATOR).next().unwrap_or(n)
}

fn halted(stop: &tools::Stop) -> io::Result<()> {
    if stop.load(Ordering::Relaxed) {
        Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"))
    } else {
        Ok(())
    }
}

/// Reads and writes that end once "cancel" was pressed.
pub struct Guard<'a, T>(pub T, pub &'a tools::Stop);

impl<T: Read> Read for Guard<'_, T> {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        // not "Interrupted": that kind means "try again" to the transfer loops
        if self.1.load(Ordering::Relaxed) {
            return Err(io::Error::other("cancelled"));
        }
        self.0.read(b)
    }
}

impl<T: Write> Write for Guard<'_, T> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        if self.1.load(Ordering::Relaxed) {
            return Err(io::Error::other("cancelled"));
        }
        self.0.write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl<T: io::Seek> io::Seek for Guard<'_, T> {
    fn seek(&mut self, p: io::SeekFrom) -> io::Result<u64> {
        self.0.seek(p)
    }
}

/// Time and size of a file: what tells that it changed.
fn stamp(p: &Path) -> Option<(std::time::SystemTime, u64)> {
    let m = std::fs::metadata(p).ok()?;
    Some((m.modified().ok()?, m.len()))
}

pub fn say(note: &Mutex<String>, s: impl ToString) {
    if let Ok(mut n) = note.lock() {
        *n = s.to_string();
    }
}

/// Folders nested deeper than this on a server are not followed (a server may answer anything).
const DEPTH: usize = 64;

fn too_deep(depth: usize) -> io::Result<()> {
    if depth > DEPTH {
        return Err(io::Error::other("FTP: folders nested too deeply"));
    }
    Ok(())
}

pub fn download(
    c: &mut ftp::Ftp,
    from: &str,
    is_dir: bool,
    to: &Path,
    stop: &tools::Stop,
    note: &Mutex<String>,
    depth: usize,
) -> io::Result<()> {
    halted(stop)?;
    too_deep(depth)?;
    if is_dir {
        std::fs::create_dir_all(to)?;
        for it in c.list(from)? {
            if ok_name(&it.name) {
                download(c, &rjoin(from, &it.name), it.is_dir, &to.join(&it.name), stop, note, depth + 1)?;
            }
        }
        return Ok(());
    }
    say(note, from);
    // the file gets its name only when it is complete
    let part = PathBuf::from(format!("{}.part", to.display()));
    let res = std::fs::File::create(&part).and_then(|f| {
        let mut w = Guard(io::BufWriter::new(f), stop);
        c.get(from, &mut w, None)?;
        w.flush()
    });
    // what came of a broken download stays: "resume download" goes on behind it
    let res = res.and_then(|_| std::fs::rename(&part, to)).inspect_err(|_| {
        if std::fs::metadata(&part).is_ok_and(|m| m.len() == 0) {
            let _ = std::fs::remove_file(&part);
        }
    });
    wire::log(4, res.is_err() as usize, &format!("FTP download: {from} -> {}", to.display()));
    res
}

fn upload(c: &mut ftp::Ftp, from: &Path, to: &str, stop: &tools::Stop, note: &Mutex<String>) -> io::Result<()> {
    halted(stop)?;
    let meta = std::fs::symlink_metadata(from)?;
    if meta.file_type().is_symlink() {
        return Ok(()); // links are left out: they may point anywhere, also back up
    }
    if meta.is_dir() {
        let _ = c.mkdir(to); // it may exist already; a real failure shows at the first file
        for e in std::fs::read_dir(from)? {
            let e = e?;
            upload(c, &e.path(), &rjoin(to, &e.file_name().to_string_lossy()), stop, note)?;
        }
        return Ok(());
    }
    say(note, from.display());
    let mut r = Guard(std::fs::File::open(from)?, stop);
    let res = c.put(to, &mut r).map(|_| ());
    wire::log(4, res.is_err() as usize, &format!("FTP upload: {} -> {to}", from.display()));
    res
}

fn rdelete(
    c: &mut ftp::Ftp,
    path: &str,
    is_dir: bool,
    stop: &tools::Stop,
    note: &Mutex<String>,
    depth: usize,
) -> io::Result<()> {
    halted(stop)?;
    too_deep(depth)?;
    say(note, path);
    if !is_dir {
        let res = c.delete(path);
        wire::log(4, res.is_err() as usize, &format!("FTP delete: {path}"));
        return res;
    }
    for it in c.list(path)? {
        if ok_name(&it.name) {
            rdelete(c, &rjoin(path, &it.name), it.is_dir, stop, note, depth + 1)?;
        }
    }
    let _ = c.cwd("/"); // listing went into the folder; no server removes the one it stands in
    let res = c.rmdir(path);
    wire::log(4, res.is_err() as usize, &format!("FTP delete: {path}"));
    res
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

    /// Prepares the quick view of the entry under panel `o`'s cursor.
    pub fn quick_fill(&mut self, o: usize) {
        let p = &self.panels[o];
        let Some(e) = p.cur() else {
            self.qcache = None;
            return;
        };
        let key = format!("{}|{}|{}|{}", p.shown(), e.name, e.size, e.mtime);
        if self.qcache.as_ref().is_some_and(|q| q.0 == key) {
            return;
        }
        let size =
            if e.is_dir { "<DIR>".to_string() } else { format!("{} Bytes", mech::thousands(e.size, &self.opts.fmt)) };
        let mut lines = vec![format!("{size}   {}", e.date), String::new()];
        let mut pic = None;
        if !e.is_dir {
            let ext = mech::split_name(&e.name).1.to_lowercase();
            let path = p.dir.join(&e.name);
            let head = 64 << 10;
            let body = match (&p.remote, &p.zip) {
                (Some(_), _) => None, // files on a server are fetched with F3 only
                (None, Some((z, pre))) => fsops::read_head(z, Some(&format!("{pre}{}", e.name)), head).ok(),
                (None, None) if views::PIC_EXT.contains(&ext.as_str()) => {
                    pic = Some((path, e.mtime));
                    None
                }
                (None, None) => fsops::read_head(&path, None, head).ok(),
            };
            if let Some(b) = body {
                let cut = (b.len() as u64) < e.size;
                lines.extend(viewer::plain_lines(&self.set, &e.name, b, cut));
            }
        }
        self.qcache = Some((key, e.name.clone(), lines, pic));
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
        if back && p.x.lock == 2 && p.x.base.is_dir() && p.zip.is_none() && p.remote.is_none() {
            p.dir = p.x.base.clone();
        }
        self.reload();
        self.save_conf();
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
                    put_line(out, &format!("hist{i}"), h.display().to_string());
                }
            }
        }
    }

    /// The settings switches, the free settings and the window position.
    fn conf_settings(&self, out: &mut String) {
        if self.vertical {
            put_line(out, "vertical", "1".into());
        }
        for (k, v) in self.set.lines() {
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
            put_line(out, &format!("tab{i}"), t.dir.display().to_string());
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
            "tab0" | "tab1" | "tabpos0" | "tabpos1" | "tabx0" | "tabx1" | "tabv0" | "tabv1" => {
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
                if Path::new(v).is_absolute() && p.hist.len() < 10000 {
                    p.hist.insert(p.hist.len() - 1, v.into());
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
                if Path::new(v).is_dir() {
                    self.tabs[side].push(Panel { dir: v.into(), hist: vec![v.into()], ..Default::default() });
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
        let (tx, rx) = mpsc::channel();
        let stop = tools::Stop::default();
        let note = Arc::new(Mutex::new(String::new()));
        let (s, n) = (stop.clone(), note.clone());
        std::thread::spawn(move || {
            let _ = tx.send(f(&s, &n));
        });
        self.busy = Some(Busy { can_background: false, title: title.into(), note, stop, rx });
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
            let result = match self.x.checks_bg[i].rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => continue,
                Err(mpsc::TryRecvError::Disconnected) => Out::Err(
                    tr(self.de, "Prüfsummenauftrag unerwartet beendet.", "Checksum job ended unexpectedly.").into(),
                ),
                Ok(out) => out,
            };
            self.x.checks_bg.remove(i);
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
        self.finish_background_check(ctx);
        // the background queue: one copy at a time, in small steps
        let free = matches!(self.dlg, Dlg::None);
        let paused = self.bg_pause;
        let Some(j) = self.bg.first_mut() else { return };
        if j.ask.is_some() {
            self.bg_open = true; // the question shows in the transfers window
            return;
        }
        if paused {
            return;
        }
        ctx.request_repaint();
        // a finished copy with errors waits until its message can be shown
        if j.step(Duration::from_millis(8)) && (j.errors.is_empty() || free) {
            let job = self.bg.remove(0);
            self.job_sound(&job);
            self.reload_keep();
            if !job.errors.is_empty() {
                let more = job.errors.len().saturating_sub(12);
                let mut text = job.errors[..job.errors.len() - more].join("\n");
                if more > 0 {
                    text += &format!("\n... (+{more})");
                }
                self.error(text);
            }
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
                self.error(e);
            }
            Out::Then(f) => f(self),
            Out::Ftp(conn, go, res) => self.ftp_done(conn, go, res),
        }
    }

    /// The end of an FTP job: the connection is kept, and a new place shows in the panel the page names.
    fn ftp_done(&mut self, conn: Option<Box<ftp::Ftp>>, go: Option<String>, res: Result<String, String>) {
        self.ftp = conn.map(|b| *b);
        match res {
            Ok(text) => {
                match go {
                    // a new connection shows in the panel the page "FTP" names
                    Some(path) => {
                        let i = match self.set.num("ftp.neu_in", 0, 3) {
                            1 => 0,
                            2 => 1,
                            3 => 1 - self.active,
                            _ => self.active,
                        };
                        self.goto_remote(i, &path, None)
                    }
                    None => self.reload(),
                }
                if !text.is_empty() {
                    self.info("FTP", text);
                }
            }
            Err(e) => {
                self.reload();
                self.error(e);
            }
        }
    }

    /// Reads both panels again and keeps what was marked.
    pub fn reload_keep(&mut self) {
        let marks: [HashSet<String>; 2] = [0, 1].map(|i| {
            let marked = self.panels[i].entries.iter().filter(|e| e.selected);
            marked.map(|e| e.name.clone()).collect()
        });
        self.reload();
        for (p, m) in self.panels.iter_mut().zip(&marks) {
            for e in &mut p.entries {
                e.selected = m.contains(&e.name);
            }
        }
    }

    /// The plain file under the cursor; none = a message says so.
    pub fn cur_file(&mut self) -> Option<PathBuf> {
        let p = &self.panels[self.active];
        let f = p.cur().filter(|e| !e.is_dir && p.zip.is_none() && p.remote.is_none()).map(|e| p.dir.join(&e.name));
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

    // ----- FTP -----

    /// Hands the connection to a thread for `f` and takes it back when that is done.
    pub fn ftp_run(
        &mut self,
        title: &str,
        f: impl FnOnce(&mut ftp::Ftp, &tools::Stop, &Mutex<String>) -> io::Result<()> + Send + 'static,
    ) {
        let Some(mut conn) = self.ftp.take() else {
            let text = tr(self.de, "Keine Verbindung.", "Not connected.");
            return self.info("FTP", text);
        };
        self.spawn(title, move |stop, note| {
            let res = match f(&mut conn, stop, note) {
                Err(_) if stop.load(Ordering::Relaxed) => Ok(()), // stopped on request: nothing to report
                r => r,
            };
            // an error may have been the end of the connection
            let alive = res.is_ok() || conn.pwd().is_ok();
            let res = res.map(|_| String::new()).map_err(|e| e.to_string());
            Out::Ftp(alive.then(|| Box::new(conn)), None, res)
        });
    }

    pub fn ftp_off(&mut self) {
        if let Some(c) = self.ftp.take() {
            c.quit();
        }
        for p in self.panels.iter_mut().chain(self.tabs.iter_mut().flatten()) {
            p.remote = None;
        }
        self.reload();
    }

    /// The page "FTP" as a connection needs it.
    pub fn ftp_conf(&self, passive: bool) -> ftp::Conf {
        let s = &self.set;
        let port = |k| s.num(k, 1024, 65535) as u16;
        ftp::Conf {
            tries: s.num("ftp.versuche", 1, 999) as u32,
            delay: s.num("ftp.verzoegerung", 0, 3600) as u64,
            mode: s.num("ftp.modus", 0, 2) as u8,
            passive,
            ports: s.on("ftp.port_modus_nur").then(|| (port("ftp.port_von"), port("ftp.port_bis"))),
            external: match s.on("ftp.port_modus_externe") {
                true => s.get("ftp.extern_adresse").trim().to_string(),
                false => String::new(),
            },
            pack: (s.on("ftp.komprimieren_waehrend_des"), s.on("ftp.nicht_im_lan")),
            hidden: s.free("ftp_hidden") == "1",
            resume: s.on("ftp.autom_wiederaufnahme_des").then(|| s.num("ftp.wieder_sek", 1, 3600) as u64),
            log: Some(wire::expand(s.get("ftp.logdatei").trim()))
                .filter(|f| s.on("ftp.erzeuge_eine_logdatei") && !f.is_empty())
                .map(PathBuf::from),
            ..Default::default()
        }
    }

    /// A copy from or to the server: behind the wait window or - when the page "FTP" says so -
    /// beside the window's work, over a second connection to the same server.
    pub fn ftp_transfer(
        &mut self,
        title: &str,
        f: impl FnOnce(&mut ftp::Ftp, &tools::Stop, &Mutex<String>) -> io::Result<()> + Send + 'static,
    ) {
        let second = self.ftp.as_ref().filter(|_| self.set.on("ftp.alle_transfers_im")).map(|c| c.again());
        let Some(second) = second else {
            return self.ftp_run(title, f);
        };
        // the second connection changes the server while the listings kept here stay as they were
        if let Some(c) = &mut self.ftp {
            c.forget();
        }
        let (tx, rx) = mpsc::channel();
        let stop = tools::Stop::default();
        let note = Arc::new(Mutex::new(String::new()));
        let (s, n) = (stop.clone(), note.clone());
        std::thread::spawn(move || {
            let res = second(&s).and_then(|mut c| {
                let res = f(&mut c, &s, &n);
                c.quit();
                res
            });
            let _ = tx.send(match res {
                // stopped on request: nothing to report
                Err(e) if !s.load(Ordering::Relaxed) => Out::Err(e.to_string()),
                _ => Out::Msg(String::new(), String::new(), true),
            });
        });
        self.x.ftp_bg.push(Busy { can_background: false, title: title.into(), note, stop, rx });
        self.bg_open = true;
    }

    /// F4 on a file of the server: a copy in the temp folder goes to the editor; `ftp_frame`
    /// sees when it changes. The copies stay where they are: an editor may still hold one open.
    fn ftp_edit(&mut self, remote: &str, name: &str) {
        self.x.ftp_n += 1;
        let dir =
            std::env::temp_dir().join(format!("twin-panel-ftp-{}", std::process::id())).join(self.x.ftp_n.to_string());
        let local = dir.join(name);
        // ponytail: fetched on the spot like F3; the window waits for the server
        let res = match &mut self.ftp {
            Some(c) => std::fs::create_dir_all(&dir)
                .and_then(|_| std::fs::File::create(&local))
                .and_then(|mut f| c.get(remote, &mut f, None))
                .map(|_| c.endpoint()),
            None => Err(io::Error::other("FTP: not connected")),
        };
        match res {
            Ok(host) => {
                self.x.ftp_edits.push((local.clone(), host, remote.to_string(), stamp(&local)));
                // the test rig starts no programs
                let started = if self.shot.is_none() { fsops::edit(&local, &self.opts.editor) } else { Ok(()) };
                if let Err(e) = started {
                    self.error(e);
                }
            }
            Err(e) => self.error(e),
        }
    }

    /// Once a frame: the transfers beside the window's work that came to an end, and the server
    /// files that changed in an editor.
    pub fn ftp_frame(&mut self, ctx: &egui::Context) {
        if self.x.ftp_bg.is_empty() && self.x.ftp_edits.is_empty() {
            return;
        }
        ctx.request_repaint_after(watch::POLL.min(Duration::from_millis(200)));
        // what there is to say waits until the window is free for it
        if !matches!(self.dlg, Dlg::None) || self.busy.is_some() {
            return;
        }
        let mut n = 0;
        while n < self.x.ftp_bg.len() {
            match self.x.ftp_bg[n].rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => n += 1,
                got => {
                    self.x.ftp_bg.remove(n);
                    self.reload_keep();
                    if let Ok(Out::Err(e)) = got {
                        return self.error(e);
                    }
                }
            }
        }
        let now = Instant::now();
        if self.x.ftp_look.is_some_and(|t| now < t) {
            return;
        }
        self.x.ftp_look = Some(now + watch::POLL);
        let Some(n) = self.x.ftp_edits.iter().position(|e| stamp(&e.0) != e.3) else {
            return;
        };
        let (local, host, remote, _) = self.x.ftp_edits[n].clone();
        // ponytail: a copy caught half written goes up again once the editor is done with it (the next look sees that change)
        self.x.ftp_edits[n].3 = stamp(&local);
        if self.x.ftp_edits[n].3.is_none() {
            self.x.ftp_edits.remove(n); // the copy is gone: nothing to send
            return;
        }
        let de = self.de;
        if !self.ftp.as_ref().is_some_and(|c| c.endpoint().eq_ignore_ascii_case(&host)) {
            self.x.ftp_edits.remove(n);
            let text = tr(
                de,
                "Die Verbindung zum Server besteht nicht mehr. Die geänderte Datei liegt hier:",
                "The connection to the server is gone. The changed file lies here:",
            );
            return self.info("FTP", format!("{text}\n{}", local.display()));
        }
        let ask = tr(
            de,
            "Die Datei wurde geändert. Wieder auf den Server hochladen?",
            "The file was changed. Upload it to the server again?",
        );
        let text = format!("{ask}\n{remote}");
        let go = move |app: &mut App| {
            let title = format!("FTP: {remote}");
            app.ftp_run(&title, move |c, stop, note| upload(c, &local, &remote, stop, note))
        };
        if self.set.on("viewer.plugins_ftp_geaenderte") {
            go(self)
        } else {
            self.dlg = Dlg::Confirm { title: "FTP".into(), text, yes: Some(Box::new(go)) };
        }
    }

    /// Shows the folder `path` of the server in panel `i`.
    pub fn goto_remote(&mut self, i: usize, path: &str, focus: Option<&str>) {
        let Some(host) = self.ftp.as_ref().map(|c| c.endpoint()) else {
            return;
        };
        self.panels[i].tree = None;
        let dir = self.panels[i].dir.clone();
        // ponytail: folders on the server are read on the spot; a slow server pauses the window
        self.goto_to(i, dir, None, Some((host, path.to_string())), focus);
    }

    fn remote_up(&mut self, i: usize, path: &str) {
        let cut = path.trim_end_matches('/');
        if let Some((up, name)) = cut.rsplit_once('/') {
            let up = if up.is_empty() { "/" } else { up };
            self.goto_remote(i, up, Some(name));
        }
    }

    /// One question for everything that exists at the target already, then `go`.
    fn ask_replace(&mut self, exist: Vec<String>, go: Box<dyn FnOnce(&mut App)>) {
        if exist.is_empty() {
            return go(self);
        }
        let de = self.de;
        let mut text = format!(
            "{}\n\n{}",
            tr(
                de,
                "Diese Namen gibt es am Ziel schon. Überschreiben?",
                "These names exist at the target already. Overwrite?"
            ),
            exist[..exist.len().min(12)].join("\n")
        );
        if exist.len() > 12 {
            text += "\n...";
        }
        // ponytail: one question for the whole transfer; files inside a folder that exists are replaced too
        self.dlg = Dlg::Confirm { title: tr(de, "Überschreiben", "Overwrite").into(), text, yes: Some(go) };
    }

    /// F5 from or to the server. False = not an FTP copy, the normal copy goes on.
    pub fn ftp_copy(&mut self, t: &str) -> bool {
        let (a, de) = (self.active, self.de);
        let title = tr(de, "Kopieren", "Copy");
        let secure = t.get(..7).is_some_and(|s| s.eq_ignore_ascii_case("ftps://"));
        let to_ftp = secure || t.get(..6).is_some_and(|s| s.eq_ignore_ascii_case("ftp://"));
        let names = self.panels[a].targets();
        let dir = self.panels[a].dir.clone();
        if let Some((_, from)) = self.panels[a].remote.clone() {
            if to_ftp {
                let text = tr(
                    de,
                    "Vom Server kann nur in einen Ordner dieses Rechners kopiert werden.",
                    "From the server, files can only be copied into a folder of this computer.",
                );
                self.info("FTP", text);
            } else {
                // an absolute path replaces dir
                self.ftp_download(a, &from, names, dir.join(t), title);
            }
            return true;
        }
        if !to_ftp {
            return false;
        }
        if self.panels[a].zip.is_some() {
            let text = tr(
                de,
                "Aus einem Archiv bitte zuerst in einen Ordner entpacken.",
                "Please unpack from an archive into a folder first.",
            );
            self.info("FTP", text);
            return true;
        }
        self.ftp_upload(t, secure, names, dir, title);
        true
    }

    /// Copies the marked files of a server panel (folder `from`) into the folder `dst` of this computer.
    fn ftp_download(&mut self, a: usize, from: &str, names: Vec<String>, dst: PathBuf, title: &'static str) {
        let items: Vec<(String, bool, PathBuf)> = self.panels[a]
            .entries
            .iter()
            .filter(|e| names.contains(&e.name))
            .map(|e| (rjoin(from, &e.name), e.is_dir, dst.join(&e.name)))
            .collect();
        let exist = items.iter().filter(|i| i.2.exists()).map(|i| i.2.display().to_string()).collect();
        let go = move |app: &mut App| {
            app.ftp_transfer(title, move |c, stop, note| {
                std::fs::create_dir_all(&dst)?;
                for (from, is_dir, to) in &items {
                    download(c, from, *is_dir, to, stop, note, 0)?;
                }
                Ok(())
            })
        };
        self.ask_replace(exist, Box::new(go));
    }

    /// Copies the marked files of this computer to the server folder that the address `t` names.
    fn ftp_upload(&mut self, t: &str, secure: bool, names: Vec<String>, dir: PathBuf, title: &'static str) {
        let de = self.de;
        let rest = &t[if secure { 7 } else { 6 }..];
        let (host, path) = match rest.split_once('/') {
            Some((h, p)) => (h, format!("/{p}")),
            None => (rest, "/".to_string()),
        };
        let endpoint = if secure { format!("ftps://{host}") } else { host.to_owned() };
        let listed = match &mut self.ftp {
            Some(c) if c.endpoint().eq_ignore_ascii_case(&endpoint) => c.list(&path),
            _ => Err(io::Error::other(format!("{} {host}", tr(de, "Keine Verbindung zu", "Not connected to")))),
        };
        let there = match listed {
            Ok(v) => v,
            Err(e) => {
                self.error(format!("{t}\n{e}"));
                return;
            }
        };
        let items: Vec<(PathBuf, String)> = names.iter().map(|n| (dir.join(n), rjoin(&path, leaf(n)))).collect();
        let exist =
            names.iter().map(|n| leaf(n).to_string()).filter(|n| there.iter().any(|it| it.name == *n)).collect();
        let go = move |app: &mut App| {
            app.ftp_transfer(title, move |c, stop, note| {
                for (from, to) in &items {
                    upload(c, from, to, stop, note)?;
                }
                Ok(())
            })
        };
        self.ask_replace(exist, Box::new(go));
    }

    pub fn ftp_rename(&mut self, old: &str, new: &str) {
        let (a, de) = (self.active, self.de);
        let Some((_, path)) = self.panels[a].remote.clone() else {
            return;
        };
        if !ok_name(new) {
            return self.error(tr(de, "Ungültiger Name", "Invalid name"));
        }
        if self.panels[a].entries.iter().any(|e| e.name == new) {
            return self.error(tr(de, "Name existiert bereits", "Name already exists"));
        }
        let res = match &mut self.ftp {
            Some(c) => c.rename(&rjoin(&path, old), &rjoin(&path, new)),
            None => Err(io::Error::other("FTP: not connected")),
        };
        match res {
            Ok(()) => {
                self.reload();
                self.panels[a].resort(Some(new));
            }
            Err(e) => self.error(e),
        }
    }

    /// Commands while the active panel shows the server. True = done here.
    pub fn run_remote(&mut self, c: Cmd) -> bool {
        let (a, de) = (self.active, self.de);
        let Some((_, path)) = self.panels[a].remote.clone() else {
            return false;
        };
        let cur = self.panels[a].cur().cloned();
        let names = self.panels[a].targets();
        let what = match names.as_slice() {
            [one] => format!("\"{one}\""),
            many => format!("{} {}", many.len(), tr(de, "Dateien/Verzeichnisse", "files/folders")),
        };
        match c {
            Cmd::Open => self.open_remote(a, &path, cur),
            Cmd::Parent => self.remote_up(a, &path),
            Cmd::Root => self.goto_remote(a, "/", None),
            Cmd::View | Cmd::ViewCur | Cmd::ViewExt => {
                let Some(e) = cur.filter(|e| !e.is_dir) else {
                    return true;
                };
                self.view_remote(&path, e);
            }
            Cmd::Copy => {
                if names.is_empty() {
                    return true;
                }
                copydlg::open_copy(self, copydlg::Kind::Copy);
            }
            Cmd::Edit => {
                if let Some(e) = cur.filter(|e| !e.is_dir) {
                    self.ftp_edit(&rjoin(&path, &e.name), &e.name);
                }
            }
            Cmd::MkDir => self.input(
                Ask::FtpMkDir,
                tr(de, "Neuer Ordner", "New folder"),
                tr(de, "Neues Verzeichnis auf dem Server erstellen:", "Create new directory on the server:").into(),
                String::new(),
            ),
            Cmd::Delete | Cmd::DeleteHard => {
                if names.is_empty() {
                    return true;
                }
                self.delete_remote(a, &path, &names, &what, de);
            }
            Cmd::Rename => {
                if let [one] = names.as_slice() {
                    self.rename = Some((one.clone(), true));
                }
            }
            // these work the same on a server's list, or lead away from it
            Cmd::Reread
            | Cmd::Back
            | Cmd::Forward
            | Cmd::SelGroup
            | Cmd::UnselGroup
            | Cmd::SelAll
            | Cmd::UnselAll
            | Cmd::Invert
            | Cmd::SelExt
            | Cmd::Sort(_)
            | Cmd::Reverse
            | Cmd::Swap
            | Cmd::Hidden
            | Cmd::CopyNames
            | Cmd::Cd
            | Cmd::Desktop
            | Cmd::Exit
            | Cmd::About
            | Cmd::Keys
            | Cmd::Lang
            | Cmd::SelSave
            | Cmd::SelRestore
            | Cmd::CopyDetails
            | Cmd::Mode(_)
            | Cmd::Quick
            | Cmd::Vertical
            | Cmd::NewTab
            | Cmd::CloseTab
            | Cmd::CloseTabs
            | Cmd::Tab(_)
            | Cmd::Options
            | Cmd::EditBar
            | Cmd::SavePos
            | Cmd::EditStart
            | Cmd::Start(_)
            | Cmd::SysInfo
            | Cmd::Hotlist
            | Cmd::Transfers
            | Cmd::NetMap
            | Cmd::NetUnmap
            | Cmd::FtpList
            | Cmd::FtpNew
            | Cmd::FtpOff
            | Cmd::CdTree => return false,
            c if cmds::remote_ok(c) => return false,
            _ => {
                let text = tr(de, "Das geht auf einem FTP-Server nicht.", "This does not work on an FTP server.");
                self.info("FTP", text);
            }
        }
        true
    }

    /// Enters a folder of the server, goes up on "..", or views a file.
    fn open_remote(&mut self, a: usize, path: &str, cur: Option<Entry>) {
        match cur {
            Some(e) if e.name == ".." => self.remote_up(a, path),
            Some(e) if e.is_dir => self.goto_remote(a, &rjoin(path, &e.name), None),
            Some(_) => self.todo.push(Cmd::View),
            None => {}
        }
    }

    /// Views a file of the server, fetched on the spot (at most VIEW_MAX).
    fn view_remote(&mut self, path: &str, e: Entry) {
        // ponytail: fetched on the spot (at most VIEW_MAX); the window waits for the server
        let mut buf = Vec::new();
        let res = match &mut self.ftp {
            Some(c) => c.get(&rjoin(path, &e.name), &mut buf, Some(VIEW_MAX)),
            None => Err(io::Error::other("FTP: not connected")),
        };
        match res {
            Ok(_) => {
                let cut = (buf.len() as u64) < e.size;
                self.view_mem(e.name, buf, cut);
            }
            Err(err) => self.error(err),
        }
    }

    /// Deletes the marked files and folders of a server panel, after a question.
    fn delete_remote(&mut self, a: usize, path: &str, names: &[String], what: &str, de: bool) {
        let items: Vec<(String, bool)> = self.panels[a]
            .entries
            .iter()
            .filter(|e| names.contains(&e.name))
            .map(|e| (rjoin(path, &e.name), e.is_dir))
            .collect();
        let title = tr(de, "Löschen", "Delete");
        let text = format!("{what} {}", tr(de, "endgültig vom Server löschen?", "delete from the server for good?"));
        let go = move |app: &mut App| {
            app.ftp_run(title, move |c, stop, note| {
                for (p, is_dir) in &items {
                    rdelete(c, p, *is_dir, stop, note, 0)?;
                }
                Ok(())
            })
        };
        self.dlg = Dlg::Confirm { title: title.into(), text, yes: Some(Box::new(go)) };
    }

    // ----- answers of the input window -----

    pub fn input_more(&mut self, ask: Ask, text: &str) {
        let (a, de) = (self.active, self.de);
        let dir = self.panels[a].dir.clone();
        match ask {
            Ask::SelToFile => self.selection_file_written(a, &dir, text),
            Ask::SelFromFile => self.selection_file_read(a, &dir, text, de),
            Ask::Net(connect) => self.net_address(connect, text, de),
            Ask::FtpMkDir => self.ftp_mkdir(a, text, de),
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
            .open(dir.join(text))
            .and_then(|mut f| f.write_all((marked.join("\n") + "\n").as_bytes()));
        match made {
            Ok(()) => self.reload_keep(),
            Err(e) => self.error(format!("{text}\n{e}")),
        }
    }

    /// Marks the files of panel `a` whose names the file `text` in the folder `dir` lists.
    fn selection_file_read(&mut self, a: usize, dir: &Path, text: &str, de: bool) {
        let listed = match fsops::read_head(&dir.join(text), None, 4 << 20) {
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

    fn net_address(&mut self, connect: bool, text: &str, de: bool) {
        // the text becomes an argument of a system command: never an option
        if text.is_empty() || text.starts_with('-') {
            return self.error(tr(de, "Ungültige Adresse", "Invalid address"));
        }
        if let Err(e) = fsops::net_drive(connect, text) {
            self.error(e);
        }
    }

    fn ftp_mkdir(&mut self, a: usize, text: &str, de: bool) {
        let Some((_, path)) = self.panels[a].remote.clone() else {
            return;
        };
        if !ok_name(text) {
            return self.error(tr(de, "Ungültiger Name", "Invalid name"));
        }
        let res = match &mut self.ftp {
            Some(c) => c.mkdir(&rjoin(&path, text)),
            None => Err(io::Error::other("FTP: not connected")),
        };
        wire::log(4, res.is_err() as usize, &format!("FTP NewDir: {}", rjoin(&path, text)));
        match res {
            Ok(()) => {
                self.reload();
                self.panels[a].resort(Some(text));
            }
            Err(e) => self.error(e),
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
            Cmd::Diff => self.start_diff(),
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
                for e in &mut p.entries {
                    e.selected = p.saved.contains(&e.name);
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
            Cmd::NetMap => self.net_drive(de, true),
            Cmd::NetUnmap => self.net_drive(de, false),
            Cmd::Share => self.share_folder(s, true),
            Cmd::Unshare => self.share_folder(s, false),
            Cmd::FtpList => self.ftp_list_window(None),
            Cmd::FtpNew => self.ftp_quick_window(),
            Cmd::FtpOff => self.ftp_off_cmd(de),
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
        if s.names.is_empty() || self.in_zip() {
            return;
        }
        attrdlg::open_attr(self, s.names.iter().map(|n| s.dir.join(n)).collect(), &arg);
    }

    fn test_zip(&mut self, s: Scope) {
        let conf = self.pack_conf();
        let mut zips: Vec<PathBuf> = match &self.panels[s.a].zip {
            Some((z, _)) => vec![z.clone()],
            None => s.names.iter().filter(|n| conf.kind(n).is_some()).map(|n| s.dir.join(n)).collect(),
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

    fn start_diff(&mut self) {
        if self.in_zip() {
            return;
        }
        cmpdlg::start(self);
    }

    fn open_with_cmd(&mut self) {
        let Some(f) = self.cur_file() else { return };
        let dir = f.parent().map(|p| p.to_path_buf()).unwrap_or_default();
        let name = f.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if !assoc::open_with(self, &dir, &name) {
            assoc::system_open_with(self, &f);
        }
    }

    fn multi_rename(&mut self, s: Scope) {
        let arg = self.x.arg.take().unwrap_or_default();
        if s.names.is_empty() || self.in_zip() || self.panels[s.a].remote.is_some() {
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
        let file = s.cur.as_ref().map(|n| s.dir.join(n)).filter(|f| f.is_file());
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
        if s.names.is_empty() || self.in_zip() {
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
        let name = s.cur.filter(|n| s.dir.join(n).is_file()).unwrap_or(tr(s.de, "auswahl.txt", "selection.txt").into());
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
        if on && (self.panels[a].tree.is_some() || self.in_zip()) {
            return;
        }
        self.panels[a].branch = on;
        self.panels[a].x.branch_of.clear();
        self.panels[a].x.feed.clear();
        self.panels[a].top = 0;
        self.rename = None;
        self.reload();
    }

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
        let path = s.cur.map(|n| s.dir.join(n)).filter(|f| f.is_dir()).unwrap_or(s.dir);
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

    fn ftp_off_cmd(&mut self, de: bool) {
        if self.ftp.is_none() {
            return self.info("FTP", tr(de, "Keine Verbindung.", "Not connected."));
        }
        self.ftp_off();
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
            let hidden = self.hidden;
            let p = &mut self.panels[a];
            p.branch = false;
            p.tree = Some(Tree::new(&p.dir, hidden));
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
