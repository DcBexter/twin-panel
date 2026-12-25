//! The windows for copying, moving, linking, unpacking and deleting, and the background transfers.
use super::{
    conf, egui, form, fsops, mech, more, names, overask,
    params::{sw, sw_on},
    preselect, sys, tr, watch, work, App, Dlg, Out, Path, PathBuf,
};
use crate::more::Tip as _;
use crate::raw::{At, Raw};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};

/// The entries kept at the top of the target list (F7) and of the type list (F8); the history lists follow.
const KEEP_TO: &str = "copy.keep";
const KEEP_TYPE: &str = "copy.keep_type";
const HIST_TO: &str = "copy.to";
const HIST_TYPE: &str = "copy.type";

/// The nine answers to a target that exists, in the order of the drop-down list (the index is `Plan::over`).
const OVER_DE: [&str; 9] = [
    "Jedes Mal fragen",
    "Immer ersetzen",
    "Immer auslassen",
    "Ersetzen, wenn das Ziel älter ist",
    "Die neue Datei anders nennen",
    "Die vorhandene Datei anders nennen",
    "Ersetzen, wenn das Ziel kleiner ist",
    "Ersetzen, wenn das Ziel größer ist",
    "Älteres Ziel anders nennen, sonst auslassen",
];
const OVER_EN: [&str; 9] = [
    "Ask each time",
    "Always replace",
    "Always leave out",
    "Replace if the target is older",
    "Give the new file another name",
    "Give the existing file another name",
    "Replace if the target is smaller",
    "Replace if the target is bigger",
    "Give an older target another name, else leave out",
];

/// The code pages of the unpack window: the label and the code page (None = the names as the archive has them).
pub const ENC: &[(&str, Option<u32>)] = &[
    ("Auto-Erkennung", None),
    ("UTF-8", Some(65001)),
    ("ANSI dieses Systems", Some(0)),
    ("DOS dieses Systems", Some(1)),
    ("MacOS (2)", Some(2)),
    ("1250 Osteuropa", Some(1250)),
    ("    OEM/DOS (852)", Some(852)),
    ("1251 Kyrillisch", Some(1251)),
    ("    OEM/DOS (866)", Some(866)),
    ("1252 Westeuropa", Some(1252)),
    ("    OEM/DOS (850)", Some(850)),
    ("1253 Griechisch", Some(1253)),
    ("    OEM/DOS (737)", Some(737)),
    ("1254 Türkisch", Some(1254)),
    ("    OEM/DOS (857)", Some(857)),
    ("1255 Hebräisch", Some(1255)),
    ("    OEM/DOS (862)", Some(862)),
    ("1256 Arabisch", Some(1256)),
    ("    OEM/DOS (864)", Some(864)),
    ("1257 Baltisch", Some(1257)),
    ("    OEM/DOS (775)", Some(775)),
    ("1258 Vietnamesisch", Some(1258)),
    ("936 Chinesisch, Kurzzeichen", Some(936)),
    ("950 Chinesisch, Langzeichen", Some(950)),
    ("932 Japanisch", Some(932)),
    ("949 Koreanisch", Some(949)),
    ("874 Thai", Some(874)),
    ("437 DOS, USA", Some(437)),
    ("850 DOS, Westeuropa", Some(850)),
    ("20866 Kyrillisch, KOI8-R", Some(20866)),
];

/// The speed limit of the background transfers in kB/s; 0 = none.
pub fn rate(set: &conf::Settings) -> u32 {
    if set.free("transfer.limit") == "1" {
        set.free("transfer.kbs").trim().parse::<u32>().unwrap_or(0).max(1)
    } else {
        0
    }
}

/// What the window does with the marked names.
#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Copy,
    Move,
    Link,
}

/// Files and folders counted in the background: (bytes, files, folders) once the count is in.
type Count = Arc<Mutex<Option<(u64, u64, u64)>>>;

/// Counts the things in the background, so that the window opens at once.
fn count_bg(paths: Vec<PathBuf>) -> Count {
    let slot: Count = Arc::new(Mutex::new(None));
    let s = slot.clone();
    std::thread::spawn(move || {
        let mut sum = (0u64, 0u64, 0u64);
        for p in &paths {
            let (files, dirs, bytes) = fsops::count(p);
            sum = (sum.0 + bytes, sum.1 + files, sum.2 + dirs);
        }
        if let Ok(mut g) = s.lock() {
            *g = Some(sum);
        }
    });
    slot
}

/// Linux links have no suffix; the name is taken as it is.
#[cfg(not(windows))]
fn lnk(p: PathBuf) -> PathBuf {
    p
}

/// Appends ".lnk" unless the name has it already.
#[cfg(windows)]
fn lnk(p: PathBuf) -> PathBuf {
    if p.to_string_lossy().to_lowercase().ends_with(".lnk") {
        p
    } else {
        let mut s = p.into_os_string();
        s.push(".lnk");
        PathBuf::from(s)
    }
}

/// Puts `v` among the kept entries of `name`, or takes it out when it is there.
fn keep_toggle(set: &mut conf::Settings, name: &str, v: &str) {
    let mut list = form::history(set, name);
    match list.iter().position(|x| x == v) {
        Some(i) => {
            list.remove(i);
        }
        None => list.insert(0, v.replace(['\t', '\n', '\r'], " ")),
    }
    set.set_free(&format!("hist.{name}"), &list.join("\t"));
}

/// Kept entries first, then the rest, each text once.
fn merged(lists: &[&[String]]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for v in lists.iter().flat_map(|l| l.iter()) {
        if !out.contains(v) {
            out.push(v.clone());
        }
    }
    out
}

/// The type text as the filter sees it: empty when everything is meant.
fn only_of(text: &str) -> String {
    let t = text.trim();
    if matches!(t, "" | "*" | "*.*") {
        String::new()
    } else {
        t.to_string()
    }
}

/// The copy, move and link window: the marked names, the target, the type filter and the options.
pub struct CopyWin {
    kind: Kind,
    /// the folder the names are in (the active panel)
    from: PathBuf,
    names: Vec<String>,
    /// the folder on the other side, its folders, and the folders marked there
    to: PathBuf,
    subs: Vec<String>,
    marked: Vec<PathBuf>,
    /// the target field; the type filter
    target: String,
    only: String,
    /// the other side is a server: the copy goes there through the FTP code
    remote: bool,
    /// the branch view: the names carry their sub folder
    branch: bool,
    /// the one name is a folder
    single_dir: bool,
    fresh: bool,
    count: Count,
    open: bool,
    /// index into OVER_DE / OVER_EN
    over: usize,
    skip_unread: bool,
    hidsys: bool,
    ntfs: bool,
    verify: bool,
    relative: bool,
    all: bool,
    /// the files come from another program, not from the active panel
    outside: bool,
    /// index into `LINKS`
    #[cfg(not(windows))]
    how: usize,
    pick: form::Pick,
}

/// The mask in a target whose last name has wildcards ("*.bak", "new?.*"): the folder part and the mask.
fn target_mask(t: &str) -> Option<(&str, &str)> {
    let i = t.rfind(std::path::is_separator).map_or(0, |i| i + 1);
    t[i..].contains(['*', '?']).then(|| t.split_at(i))
}

/// The new name of a copy under a mask. Name and extension are filled on their own: a letter takes the place of
/// the one in the name, `?` keeps that one, `*` the rest. `**` puts the whole name behind the letters before it,
/// `*?` starts again at the first letter ("x_*?ab*" makes "x_abme" of "name"). Without a dot the extension stays.
pub fn apply_mask(mask: &str, name: &str) -> String {
    let (ms, mx) = mask.rsplit_once('.').map_or((mask, None), |(s, x)| (s, Some(x)));
    let (ns, nx) = name.rsplit_once('.').filter(|(s, _)| !s.is_empty()).map_or((name, ""), |(s, x)| (s, x));
    let stem = fill_part(ms, ns);
    match mx.map_or_else(|| nx.to_string(), |x| fill_part(x, nx)) {
        x if x.is_empty() => stem,
        x => format!("{stem}.{x}"),
    }
}

/// One part of a mask filled from the same part of the name.
fn fill_part(mask: &str, src: &str) -> String {
    let mut out = String::new();
    let (mut m, mut rest) = (mask.chars().peekable(), src.chars());
    while let Some(c) = m.next() {
        match (c, m.peek()) {
            ('*', Some('*')) => {
                m.next();
                out.push_str(src);
                rest = "".chars();
            }
            ('*', Some('?')) => {
                m.next();
                rest = src.chars();
            }
            ('*', _) => out.extend(rest.by_ref()),
            ('?', _) => out.extend(rest.next()),
            (c, _) => {
                rest.next();
                out.push(c);
            }
        }
    }
    out
}
/// The kinds of links outside Windows, in the order of `sys::link`.
#[cfg(not(windows))]
const LINKS: [(&str, &str); 3] = [
    ("Symbolisch, mit vollem Pfad", "Symbolic, with the full path"),
    ("Symbolisch, mit Pfad ab dem Link", "Symbolic, with the path from the link"),
    ("Hardlink (derselbe Datenträger, keine Ordner)", "Hard link (same drive, no folders)"),
];

impl CopyWin {
    pub fn heading(&self, de: bool) -> String {
        let one = self.names.len() == 1;
        let n = self.names.len();
        let name = self.names.first().map(|s| names::leaf(s)).unwrap_or_default();
        match (self.kind, one) {
            (Kind::Copy, true) => format!("{} \"{name}\" {}", tr(de, "Kopieren von", "Copy"), tr(de, "nach", "to")),
            (Kind::Copy, false) => format!(
                "{} {n} {} {}",
                tr(de, "Kopieren von", "Copy"),
                tr(de, "Datei(en)/Verzeichnis(sen)", "file(s)/folder(s)"),
                tr(de, "nach", "to")
            ),
            (Kind::Move, true) => format!("{} \"{name}\" {}", tr(de, "Bewegen von", "Move"), tr(de, "nach", "to")),
            (Kind::Move, false) => format!(
                "{} {n} {} {}",
                tr(de, "Bewegen von", "Move"),
                tr(de, "Datei(en)/Verzeichnis(sen)", "file(s)/folder(s)"),
                tr(de, "nach", "to")
            ),
            (Kind::Link, true) => format!(
                "{} \"{name}\" {}",
                tr(de, "Erzeuge Verknüpfung von", "Create shortcut to"),
                tr(de, "als", "as")
            ),
            (Kind::Link, false) => format!(
                "{} {n} {} {}",
                tr(de, "Erzeuge Verknüpfungen von", "Create shortcuts to"),
                tr(de, "Datei(en)/Verzeichnis(sen)", "file(s)/folder(s)"),
                tr(de, "als", "as")
            ),
        }
    }

    /// The target the window proposes: the name on the other side, or its folder for several names.
    fn own_target(&self) -> String {
        let one = self.names.len() == 1;
        let to = if one && self.kind == Kind::Link {
            lnk(self.to.at(names::leaf(&self.names[0])))
        } else if one && !self.single_dir {
            self.to.at(names::leaf(&self.names[0]))
        } else {
            self.to.join("*.*")
        };
        to.text()
    }

    /// The drop-down of the target field: kept entries, the full target, its parent, the folders, the history.
    fn targets(&self, set: &conf::Settings) -> Vec<String> {
        let sep = std::path::MAIN_SEPARATOR;
        let mut own = vec![self.own_target(), format!("{}{sep}", self.to.join("..").display())];
        own.extend(self.subs.iter().map(|s| format!("{}{sep}", self.to.at(s).display())));
        let kept = form::history(set, KEEP_TO);
        let hist = form::history(set, HIST_TO);
        merged(&[&kept, &own, &hist])
    }
}

/// Whether the other side cannot take what this window makes.
fn nowhere(app: &App, kind: Kind, server: bool) -> bool {
    let (a, o) = (app.active, 1 - app.active);
    let archive = app.panels[a].zip.is_some() || app.panels[o].zip.is_some();
    (kind == Kind::Link && (server || archive)) || (kind != Kind::Link && app.panels[o].zip.is_some())
}

/// A move out of an archive: only an archive that can be written to gives files away.
fn archive_lets_go(app: &mut App, kind: Kind, server: bool) -> bool {
    let (Kind::Move, Some((zip, _))) = (kind, app.panels[app.active].zip.clone()) else { return true };
    if server {
        let text = tr(
            app.de,
            "Aus einem Archiv auf einen Server geht nur Kopieren (F5).",
            "From an archive to a server, only copying (F5) works.",
        );
        app.info("FTP", text);
        return false;
    }
    !app.arc_closed(&zip)
}

/// Opens the copy, move or link window for the marked names of the active panel. Nothing happens
/// when nothing is marked or the other side cannot take the copy.
pub fn open_copy(app: &mut App, kind: Kind) {
    let (a, o) = (app.active, 1 - app.active);
    let names = app.panels[a].targets();
    let server = app.panels[a].remote.is_some() || app.panels[o].remote.is_some();
    if names.is_empty() || nowhere(app, kind, server) || !archive_lets_go(app, kind, server) {
        return;
    }
    let from = app.panels[a].dir.clone();
    let single_dir = names.len() == 1 && app.panels[a].entries.iter().any(|e| e.name == names[0] && e.is_dir);
    let remote = app.panels[o].remote.clone();
    let to = app.panels[o].dir.clone();
    let mut win = CopyWin {
        kind,
        from: from.clone(),
        names: names.clone(),
        to: to.clone(),
        subs: app.panels[o].entries.iter().filter(|e| e.is_dir && e.name != "..").map(|e| e.name.clone()).collect(),
        marked: app.panels[o]
            .entries
            .iter()
            .filter(|e| e.selected && e.is_dir && e.name != "..")
            .map(|e| to.at(&e.name))
            .collect(),
        target: String::new(),
        only: String::new(),
        remote: remote.is_some(),
        branch: app.panels[a].branch,
        single_dir,
        fresh: true,
        count: count_bg(names.iter().map(|n| from.at(n)).collect()),
        open: false,
        over: if app.opts.ask_overwrite { 0 } else { 1 },
        skip_unread: app.set.free("copy.skip_unread") == "1",
        hidsys: app.set.free("copy.hidsys") == "1",
        ntfs: app.set.free("copy.ntfs") == "1",
        verify: app.opts.verify || app.set.free("copy.verify") == "1",
        relative: false,
        all: false,
        outside: false,
        #[cfg(not(windows))]
        how: app.set.free("link.how").parse().map_or(0, |n: usize| n.min(LINKS.len() - 1)),
        pick: form::Pick::default(),
    };
    // the choice pinned for the next copy of this session, then the saved one
    if let Some(v) = app.set.free("copy.over").parse::<usize>().ok().filter(|v| *v < 9) {
        win.over = v;
    }
    win.target = initial_target(app, &win, a, remote);
    app.tool(win);
}

/// The copy window for files another program dropped on side `o`.
pub fn open_dropped(app: &mut App, paths: Vec<PathBuf>, o: usize) {
    let de = app.de;
    if app.panels[o].zip.is_some() || app.panels[o].remote.is_some() {
        let text = tr(
            de,
            "Dateien aus anderen Programmen gehen nur in einen Ordner, nicht in ein Archiv oder auf einen Server.",
            "Files from other programs only go into a folder, not into an archive or onto a server.",
        );
        return app.info(tr(de, "Kopieren", "Copy"), text);
    }
    let paths: Vec<PathBuf> = paths.into_iter().filter(|p| p.file_name().is_some()).collect();
    let Some(from) = paths.first().and_then(|p| p.parent()).map(Path::to_path_buf) else { return };
    // names below that folder; what comes from elsewhere keeps its whole path
    let name = |p: &PathBuf| p.strip_prefix(&from).unwrap_or(p).text();
    let names: Vec<String> = paths.iter().map(name).collect();
    let single_dir = paths.len() == 1 && paths[0].is_dir();
    let to = app.panels[o].dir.clone();
    let mut win = CopyWin {
        kind: Kind::Copy,
        from,
        names,
        to,
        subs: app.panels[o].entries.iter().filter(|e| e.is_dir && e.name != "..").map(|e| e.name.clone()).collect(),
        marked: vec![],
        target: String::new(),
        only: String::new(),
        remote: false,
        branch: false,
        single_dir,
        fresh: true,
        count: count_bg(paths),
        open: false,
        over: if app.opts.ask_overwrite { 0 } else { 1 },
        skip_unread: false,
        hidsys: false,
        ntfs: false,
        verify: app.opts.verify,
        relative: false,
        all: false,
        outside: true,
        #[cfg(not(windows))]
        how: 0,
        pick: form::Pick::default(),
    };
    win.target = win.own_target();
    app.active = o;
    app.tool(win);
}

/// The target field as the window opens: the server folder, the new name of a shortcut or copy, or the folder.
fn initial_target(app: &App, win: &CopyWin, a: usize, remote: Option<(String, String)>) -> String {
    // from an archive or a server the target is a folder: the entries are unpacked or sent into it
    let folder_only = app.panels[a].zip.is_some() || app.panels[a].remote.is_some();
    match remote {
        Some((host, path)) => {
            format!("{}{host}{}/", if host.starts_with("ftps://") { "" } else { "ftp://" }, path.trim_end_matches('/'))
        }
        None if win.kind == Kind::Link => win.targets(&app.set).first().cloned().unwrap_or_default(),
        None if win.names.len() == 1 && !win.single_dir && !folder_only => win.to.at(names::leaf(&win.names[0])).text(),
        // a download from a server: the folder itself, as it always was
        None if app.panels[a].remote.is_some() => format!("{}{}", win.to.display(), std::path::MAIN_SEPARATOR),
        None => win.to.join("*.*").text(),
    }
}

impl CopyWin {
    /// OK / F2: the names go to the target. Returns true when the window stays open (a message came up).
    fn go(&mut self, app: &mut App, queue: bool) -> bool {
        let text = self.target.trim().to_string();
        let t = text.strip_suffix("*.*").unwrap_or(&text).to_string();
        let (t, mask) = self.split_mask(t);
        form::remember(&mut app.set, HIST_TO, &super::ftpget::clean(&text));
        if !self.only.trim().is_empty() {
            form::remember(&mut app.set, HIST_TYPE, self.only.trim());
        }
        // to or from a server it goes through the FTP code
        let mv = self.kind == Kind::Move;
        if self.kind != Kind::Link && !self.outside && app.ftp_copy(&t, self.over, &only_of(&self.only), mv) {
            app.save_conf();
            return false;
        }
        let a = app.active;
        if let Some((zip, pre)) = app.panels[a].zip.clone().filter(|_| !self.outside) {
            self.copy_out_of_archive(app, queue, &t, &zip, &pre);
            return false;
        }
        let dst = self.from.at(&t);
        let into = self.goes_into(&t, &dst, mask.is_some());
        let items = self.items_for(into, &dst, mask.as_deref());
        if self.kind == Kind::Link {
            self.create_shortcuts(app, items);
            return false;
        }
        // a folder cannot go into its own subfolder
        if let Some((s, d)) = items.iter().find(|(s, d)| d.starts_with(s) && d != s && s.is_dir()) {
            let text = into_itself_text(app.de, s, d);
            app.info(tr(app.de, "Kopieren", "Copy"), &text);
            return true;
        }
        let plan = fsops::Plan {
            over: self.over as u8,
            only: only_of(&self.only),
            hidsys: self.hidsys,
            skip_unread: self.skip_unread,
            ntfs: self.ntfs,
            verify: self.verify,
            ..Default::default()
        };
        let title = if mv { tr(app.de, "Bewegen", "Move") } else { tr(app.de, "Kopieren", "Copy") };
        // a moved name that is renamed lands under the new name (the cursor follows it)
        app.land = dst.file_name().filter(|_| mv && !into).map(|n| n.text());
        app.queue = queue;
        app.start(fsops::Job::copy_plan(title, items, mv, plan));
        app.save_conf();
        false
    }

    /// A mask in the last name ("*.bak") renames each copy; its folder part is the target. The name itself is
    /// no mask, whatever letters it has.
    fn split_mask(&self, t: String) -> (String, Option<String>) {
        let own = self.names.len() == 1 && Path::new(&t).ends_with(names::leaf(&self.names[0]));
        match target_mask(&t).filter(|_| !own) {
            Some((base, m)) => (base.to_string(), Some(m.to_string())),
            None => (t, None),
        }
    }

    /// Whether the names go into the target: one name and a target that is no folder = a copy under a new name.
    fn goes_into(&self, t: &str, dst: &Path, masked: bool) -> bool {
        t.is_empty()
            || t.ends_with(std::path::is_separator)
            || (dst.is_dir() && !(self.names.len() == 1 && fsops::case_only(&self.from.at(&self.names[0]), dst)))
            || self.names.len() > 1
            || masked
            || (self.all && !self.marked.is_empty())
    }

    /// The (source, target) pairs of the copy: one per name and folder, or the one target when the copy goes under a new name.
    fn items_for(&self, into: bool, dst: &Path, mask: Option<&str>) -> Vec<(PathBuf, PathBuf)> {
        if !into {
            return vec![(self.from.at(&self.names[0]), dst.to_path_buf())];
        }
        let relative = self.relative && self.branch && mask.is_none();
        let folders: Vec<PathBuf> =
            if self.all && !self.marked.is_empty() { self.marked.clone() } else { vec![dst.to_path_buf()] };
        let mut items = Vec::new();
        for f in &folders {
            for n in &self.names {
                let leaf = names::leaf(n);
                let name = mask.map_or_else(|| leaf.to_string(), |m| apply_mask(m, leaf));
                let to = f.at(if relative { n.as_str() } else { name.as_str() });
                items.push((self.from.at(n), to));
            }
        }
        items
    }

    /// Copies out of an open archive: the entries are unpacked into the target folder.
    fn copy_out_of_archive(&self, app: &mut App, queue: bool, t: &str, zip: &Path, pre: &str) {
        let dst = self.from.at(t);
        // the folders of the archive come along, as they always did; files of a branch view arrive side by side
        let paths = !self.branch || self.relative;
        let plan = fsops::Plan { over: self.over as u8, only: only_of(&self.only), paths, ..Default::default() };
        let title = tr(app.de, "Kopieren", "Copy");
        let was = watch::stamp(zip);
        match fsops::Job::unpack_plan(title, zip, pre, Some(self.names.as_slice()), &dst, plan) {
            Ok(j) if self.kind == Kind::Move => {
                // what came out whole leaves the archive
                app.job = Some(j);
                let gone = (zip.to_path_buf(), pre.to_string(), self.names.clone(), was);
                app.x.then = Some(Box::new(move |app: &mut App, whole| match whole {
                    true => app.arc_leave(gone),
                    false => app.arc_half(),
                }));
                app.x.free = true;
                if queue {
                    app.go_behind(false, app.bg.len());
                }
            }
            Ok(j) => {
                app.queue = queue;
                app.start(j);
            }
            Err(e) => app.error(e),
        }
        app.save_conf();
    }

    /// Creates a shortcut for each pair, in the background.
    fn create_shortcuts(&self, app: &mut App, items: Vec<(PathBuf, PathBuf)>) {
        let jobs: Vec<(PathBuf, PathBuf)> = items.into_iter().map(|(s, d)| (s, lnk(d))).collect();
        #[cfg(not(windows))]
        let how = self.how;
        #[cfg(not(windows))]
        app.set.set_free("link.how", &how.to_string());
        app.save_conf();
        app.spawn(tr(app.de, "Verknüpfung erstellen", "Create shortcut"), move |stop, _| {
            let mut errs = Vec::new();
            for (s, d) in jobs.iter().take_while(|_| !stop.load(Relaxed)) {
                #[cfg(windows)]
                let made = sys::shortcut(s, d);
                #[cfg(not(windows))]
                let made = sys::link(s, d, how);
                if let Err(e) = made {
                    errs.push(format!("{}: {e}", s.display()));
                }
            }
            if errs.is_empty() {
                Out::Msg(String::new(), String::new(), true)
            } else {
                Out::Err(errs.join("\n"))
            }
        });
    }
}

/// The message for a folder that is to be copied into its own subfolder.
fn into_itself_text(de: bool, s: &Path, d: &Path) -> String {
    if de {
        format!(
            "Sie können ein Verzeichnis [hier: {}] nicht in sein eigenes Unterverzeichnis [{}] kopieren !!!",
            s.display(),
            d.display()
        )
    } else {
        format!("A folder cannot be copied into its own subfolder: [here: {}] [{}] !!!", s.display(), d.display())
    }
}

/// What the copy window reads for one frame: the keys, the state of the source, the lists for the fields.
struct CopyView {
    de: bool,
    f2: bool,
    f7: bool,
    f8: bool,
    fresh: bool,
    remote: bool,
    link: bool,
    any_marked: bool,
    /// the count of the source, as the window shows it
    count_text: String,
    list: Vec<String>,
    types: Vec<String>,
    labels: &'static [&'static str],
}

/// The buttons and check boxes the copy window reported for this frame.
#[derive(Default)]
struct CopyClicks {
    ok: bool,
    queue: bool,
    cancel: bool,
    pick: bool,
    pin: bool,
    save: bool,
    keep_to: bool,
    keep_type: bool,
}

impl form::Tool for CopyWin {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        let de = app.de;
        let (f2, f7, f8) =
            ctx.input(|i| (i.key_pressed(egui::Key::F2), i.key_pressed(egui::Key::F7), i.key_pressed(egui::Key::F8)));
        let pick_open = self.pick.is_open();
        let fresh = std::mem::take(&mut self.fresh);
        let list = self.targets(&app.set);
        let kept_types = form::history(&app.set, KEEP_TYPE);
        let types = merged(&[&kept_types, &form::history(&app.set, HIST_TYPE)]);
        let count = self.count.lock().ok().and_then(|g| *g);
        let count_text = match count {
            Some((bytes, files, dirs)) => format!(
                "{} Bytes   {files} {}   {dirs} {}",
                mech::thousands(bytes, &app.opts.fmt),
                tr(de, "Datei(en)", "file(s)"),
                tr(de, "Ordner", "folder(s)")
            ),
            None => tr(de, "wird gezählt...", "counting...").into(),
        };
        let view = CopyView {
            de,
            f2,
            f7,
            f8,
            fresh,
            remote: self.remote,
            link: self.kind == Kind::Link,
            any_marked: !self.marked.is_empty(),
            count_text,
            list,
            types,
            labels: if de { &OVER_DE[..] } else { &OVER_EN[..] },
        };
        let title = self.heading(de);
        let mut clicks = CopyClicks::default();
        let closed = form::window(ctx, "copy", &title, 540.0, |ui| self.fields(ui, &view, &mut clicks));
        self.remember_choices(app, ctx, fresh, &clicks);
        if clicks.pick {
            self.pick.open(app, &self.to);
        }
        if let Some(dir) = self.pick.show(app, ctx, enter) {
            self.target = dir.join("*.*").text();
        }
        if closed || clicks.cancel {
            return false;
        }
        if (clicks.ok || (enter && !pick_open)) && !self.pick.is_open() {
            return self.go(app, false);
        }
        if clicks.queue {
            return self.go(app, true);
        }
        true
    }
}

impl CopyWin {
    /// The fields and buttons of the window, in the order they are drawn.
    fn fields(&mut self, ui: &mut egui::Ui, view: &CopyView, c: &mut CopyClicks) {
        let (de, remote, link) = (view.de, view.remote, view.link);
        self.target_row(ui, view, c);
        if view.f7 && !remote && !link {
            c.keep_to = true;
        }
        if !link {
            self.type_rows(ui, view, c);
        }
        #[cfg(not(windows))]
        if link {
            for (n, (g, e)) in LINKS.iter().enumerate() {
                ui.radio_value(&mut self.how, n, tr(de, g, e));
            }
        }
        ui.horizontal(|ui| {
            ui.add_enabled(!remote && !link, egui::Checkbox::new(&mut self.verify, tr(de, "Verifizieren", "Verify")));
            if self.branch && !link {
                ui.checkbox(
                    &mut self.relative,
                    tr(
                        de,
                        "Ordner ab dem aktuellen Ordner am Ziel anlegen",
                        "Create the folders below the current one at the target",
                    ),
                );
            }
        });
        self.button_row(ui, view, c);
        if self.open {
            self.advanced_rows(ui, view, c);
        }
    }

    /// The target field with its "keep at the top" button.
    fn target_row(&mut self, ui: &mut egui::Ui, view: &CopyView, c: &mut CopyClicks) {
        let de = view.de;
        ui.horizontal(|ui| {
            let te = form::field(ui, "copy.to", tr(de, "Ziel", "Target"), &mut self.target, &view.list, 470.0);
            if view.fresh {
                te.request_focus();
                preselect(ui.ctx(), te.id, self.target.chars().count());
            }
            // a shortcut has no copy, so no keep lists and no type filter for it
            c.keep_to |= !view.link
                && ui
                    .add_enabled(!view.remote, egui::Button::new("+ F7"))
                    .tip(tr(
                        de,
                        "Ziel dauerhaft oben in der Liste halten (nochmal: entfernen)",
                        "Keep the target at the top of the list (again: remove)",
                    ))
                    .clicked();
        });
    }

    /// The type filter with its count of the source, the keep button and the NTFS check box.
    fn type_rows(&mut self, ui: &mut egui::Ui, view: &CopyView, c: &mut CopyClicks) {
        let de = view.de;
        ui.horizontal(|ui| {
            ui.label(tr(de, "Nur Dateien dieses Typs:", "Only files of this type:")).tip(tr(
                de,
                "Zum Beispiel: *.txt *.doc\nOhne bestimmte Dateien und Ordner: *.* | *.bak temp\\\nOhne leere Ordner: *.* | **\\",
                "For example: *.txt *.doc\nWithout some files and folders: *.* | *.bak temp\\\nWithout empty folders: *.* | **\\",
            ));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.label(view.count_text.as_str()));
        });
        ui.horizontal(|ui| {
            form::field(
                ui,
                "copy.type",
                tr(de, "Nur diese Dateien", "Only these files"),
                &mut self.only,
                &view.types,
                470.0,
            );
            c.keep_type |= ui
                .button("+ F8")
                .tip(tr(
                    de,
                    "Typ dauerhaft oben in der Liste halten (nochmal: entfernen)",
                    "Keep the type at the top of the list (again: remove)",
                ))
                .clicked();
        });
        if view.f8 {
            c.keep_type = true;
        }
        ui.horizontal(|ui| {
            ui.add_enabled(
                !view.remote,
                egui::Checkbox::new(
                    &mut self.ntfs,
                    if cfg!(windows) {
                        tr(
                            de,
                            "Zugriffsrechte übernehmen (NTFS, eventuell nur als Administrator)",
                            "Take over access rights (NTFS, perhaps as administrator only)",
                        )
                    } else {
                        tr(
                            de,
                            "Alle Rechte, Besitzer und Attribute übernehmen",
                            "Take over all rights, the owner and attributes",
                        )
                    },
                ),
            );
        });
    }

    /// OK, queue, directory tree, cancel and the options toggle.
    fn button_row(&mut self, ui: &mut egui::Ui, view: &CopyView, c: &mut CopyClicks) {
        let (de, remote, link) = (view.de, view.remote, view.link);
        more::buttons(ui, |ui| {
            c.ok |= more::push(ui, "OK");
            if !link && ui.add_enabled(!remote, egui::Button::new(tr(de, "F2 Einreihen", "F2 Queue"))).clicked() {
                c.queue = true;
            }
            if view.f2 && !link && !remote {
                c.queue = true;
            }
            c.pick |= more::push(ui, tr(de, "Verzeichnisbaum", "Folder tree"));
            c.cancel |= more::push(ui, tr(de, "Abbrechen", "Cancel"));
            if ui.button(tr(de, "Optionen >>", "Options >>")).clicked() {
                self.open = !self.open;
            }
        });
    }

    /// The advanced options: the overwrite mode with its pin and save buttons, and the check boxes.
    fn advanced_rows(&mut self, ui: &mut egui::Ui, view: &CopyView, c: &mut CopyClicks) {
        let (de, remote, link) = (view.de, view.remote, view.link);
        ui.separator();
        ui.strong(tr(de, "Mehr Möglichkeiten", "More choices"));
        ui.horizontal(|ui| {
            form::combo(ui, "copy.over", &mut self.over, view.labels, 400.0);
            c.pin |= ui
                .button("📌")
                .tip(tr(
                    de,
                    "Diese Wahl als Vorgabe für den nächsten Kopiervorgang merken",
                    "Keep this choice as the default for the next copy",
                ))
                .clicked();
            c.save |= ui
                .button("💾")
                .tip(tr(de, "Die Optionen als Vorgabe speichern", "Save the options as the default"))
                .clicked();
        });
        ui.add_enabled(
            !link && !remote,
            egui::Checkbox::new(
                &mut self.skip_unread,
                tr(de, "Auslassen, was sich nicht lesen lässt", "Leave out what cannot be read"),
            ),
        );
        ui.add_enabled(
            !link && !remote,
            egui::Checkbox::new(
                &mut self.hidsys,
                tr(
                    de,
                    "Schreibgeschützte, versteckte und Systemdateien ohne Rückfrage ersetzen",
                    "Replace read-only, hidden and system files without asking",
                ),
            ),
        );
        ui.add_enabled(
            view.any_marked && !remote,
            egui::Checkbox::new(
                &mut self.all,
                tr(
                    de,
                    "In jeden Ordner kopieren, der drüben markiert ist",
                    "Copy into every folder marked on the other side",
                ),
            ),
        );
    }

    /// Takes the pinned overwrite mode when the window opens, and stores what the keep, pin and save buttons asked for.
    fn remember_choices(&mut self, app: &mut App, ctx: &egui::Context, fresh: bool, c: &CopyClicks) {
        if fresh {
            if let Some(v) = ctx.data(|d| d.get_temp::<usize>(egui::Id::NULL.with("copy.pin"))) {
                if v < 9 {
                    self.over = v;
                }
            }
        }
        if c.keep_to {
            keep_toggle(&mut app.set, KEEP_TO, self.target.trim());
            app.save_conf();
        }
        if c.keep_type {
            keep_toggle(&mut app.set, KEEP_TYPE, self.only.trim());
            app.save_conf();
        }
        if c.pin {
            ctx.data_mut(|d| d.insert_temp(egui::Id::NULL.with("copy.pin"), self.over));
        }
        if c.save {
            self.save_defaults(app);
        }
    }

    /// Saves the overwrite mode and the check boxes as the defaults for the next copy.
    fn save_defaults(&self, app: &mut App) {
        app.set.set_free("copy.over", &self.over.to_string());
        for (k, v) in [
            ("copy.skip_unread", self.skip_unread),
            ("copy.hidsys", self.hidsys),
            ("copy.ntfs", self.ntfs),
            ("copy.verify", self.verify),
        ] {
            app.set.set_free(k, if v { "1" } else { "" });
        }
        app.save_conf();
    }
}

/// A key pressed on a copy window that is not on screen (a drop with the question switched off): the copy runs as it is.
pub fn quick(app: &mut App, t: Box<dyn form::Tool>) {
    let mut d = Dlg::Tool(t);
    let kept = if let Some(w) = form::state::<CopyWin>(&mut d) {
        Some(w.go(app, false))
    } else if let Some(w) = form::state::<DelWin>(&mut d) {
        w.yes(app);
        Some(false)
    } else {
        None
    };
    match kept {
        Some(true) => app.x.back.push(d),
        Some(false) => {}
        None => app.dlg = d,
    }
}

/// The switches behind cm_Copy, cm_RenMov, cm_CreateShortcut and cm_UnpackFiles, put into the window that has just
/// opened: V1 or V0 for a box, O the answer for files that exist, T the target, W the file types, G starts at once.
pub fn preset(app: &mut App, s: &[(char, String)]) {
    let mut d = std::mem::replace(&mut app.dlg, Dlg::None);
    let start = sw(s, 'G').is_some();
    let over = sw(s, 'O').and_then(|o| o.parse::<usize>().ok()).filter(|o| *o < OVER_DE.len());
    if let Some(w) = form::state::<CopyWin>(&mut d) {
        w.over = over.unwrap_or(w.over);
        w.target = sw(s, 'T').map_or(std::mem::take(&mut w.target), Into::into);
        w.only = sw(s, 'W').unwrap_or_default().into();
        for (k, v) in [
            ('P', &mut w.ntfs),
            ('V', &mut w.verify),
            ('R', &mut w.relative),
            ('S', &mut w.skip_unread),
            ('H', &mut w.hidsys),
            ('A', &mut w.all),
        ] {
            sw_on(s, k, v);
        }
        if start && !w.go(app, matches!(sw(s, 'B'), Some("2"))) {
            return;
        }
    } else if let Some(w) = form::state::<UnpackWin>(&mut d) {
        w.over = over.unwrap_or(w.over);
        w.to = sw(s, 'T').map_or(std::mem::take(&mut w.to), Into::into);
        w.only = sw(s, 'W').filter(|o| !o.is_empty()).unwrap_or("*.*").into();
        sw_on(s, 'D', &mut w.paths);
        sw_on(s, 'S', &mut w.each);
        if start {
            return w.unpack_now(app, false);
        }
    }
    // a message the start brought up stays in front, the window waits behind it
    if matches!(app.dlg, Dlg::None) {
        app.dlg = d;
    } else {
        app.x.back.push(d);
    }
}

/// The copy window in front, if it is one (the tests look at it).
#[cfg(test)]
pub fn copy_of(d: &Dlg) -> Option<&CopyWin> {
    match d {
        Dlg::Tool(t) => (t.as_ref() as &dyn std::any::Any).downcast_ref::<CopyWin>(),
        _ => None,
    }
}

/// The text of the target field of the copy or unpack window in front (the tests read it).
#[cfg(test)]
pub fn target_of(d: &Dlg) -> Option<&str> {
    match d {
        Dlg::Tool(t) => {
            let a = t.as_ref() as &dyn std::any::Any;
            a.downcast_ref::<CopyWin>()
                .map(|w| w.target.as_str())
                .or_else(|| a.downcast_ref::<UnpackWin>().map(|w| w.to.as_str()))
        }
        _ => None,
    }
}

/// Whether the unpack window is in front (the tests look at it).
#[cfg(test)]
pub fn unpack_open(d: &Dlg) -> bool {
    matches!(d, Dlg::Tool(t) if (t.as_ref() as &dyn std::any::Any).is::<UnpackWin>())
}

/// The delete question in front: its text, whether it goes to the recycle bin, and the paths (the tests look at it).
#[cfg(test)]
pub fn delete_of(d: &Dlg) -> Option<(&str, bool, &[PathBuf])> {
    match d {
        Dlg::Tool(t) => (t.as_ref() as &dyn std::any::Any)
            .downcast_ref::<DelWin>()
            .map(|w| (w.text.as_str(), w.trash, w.paths.as_slice())),
        _ => None,
    }
}

/// The window that unpacks the marked archives of the active panel.
pub struct UnpackWin {
    /// the archives, and the folder they lie in (the target is relative to it)
    arcs: Vec<PathBuf>,
    base: PathBuf,
    to: String,
    only: String,
    enc: usize,
    paths: bool,
    /// index into OVER_DE / OVER_EN
    over: usize,
    each: bool,
    fresh: bool,
    pick: form::Pick,
}

/// Opens the unpack window for the archives `arcs`; `other` is the folder the other panel shows.
pub fn open_unpack(app: &mut App, arcs: Vec<PathBuf>, other: PathBuf) {
    let to = other.text();
    let base = arcs.first().and_then(|a| a.parent()).map(Path::to_path_buf).unwrap_or_default();
    // several archives side by side would mix their files
    let each = arcs.len() > 1;
    app.tool(UnpackWin {
        arcs,
        base,
        to,
        only: "*.*".into(),
        enc: 0,
        paths: true,
        over: usize::from(!app.opts.ask_overwrite),
        each,
        fresh: true,
        pick: form::Pick::default(),
    });
}

impl form::Tool for UnpackWin {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        let de = app.de;
        let pick_open = self.pick.is_open();
        let fresh = std::mem::take(&mut self.fresh);
        let to_hist = form::history(&app.set, "unpack.to");
        let only_hist = form::history(&app.set, "unpack.only");
        let mut c = UnpackClicks::default();
        let closed = form::window(ctx, "unpack", tr(de, "Dateien entpacken", "Unpack files"), 480.0, |ui| {
            self.fields(ui, de, &to_hist, &only_hist, fresh, &mut c)
        });
        if c.pick {
            self.pick.open(app, &self.base);
        }
        if let Some(dir) = self.pick.show(app, ctx, enter) {
            self.to = format!("{}{}", dir.display(), std::path::MAIN_SEPARATOR);
        }
        if closed || c.cancel {
            return false;
        }
        c.queue |= ctx.input(|i| i.key_pressed(egui::Key::F2));
        if (c.ok || c.queue || (enter && !pick_open)) && !self.pick.is_open() {
            self.unpack_now(app, c.queue);
            return false;
        }
        true
    }
}

/// The buttons of the unpack window as they were pressed this frame.
#[derive(Default)]
struct UnpackClicks {
    ok: bool,
    queue: bool,
    cancel: bool,
    pick: bool,
}

impl UnpackWin {
    /// The fields and buttons of the window, in the order they are drawn.
    fn fields(
        &mut self,
        ui: &mut egui::Ui,
        de: bool,
        to_hist: &[String],
        only_hist: &[String],
        fresh: bool,
        c: &mut UnpackClicks,
    ) {
        let what = match self.arcs.as_slice() {
            [one] => format!("\"{}\"", one.file_name().unwrap_or_default().to_string_lossy()),
            all => format!("{} {}", all.len(), tr(de, "Archive", "archives")),
        };
        ui.label(format!("{what} {}", tr(de, "entpacken nach:", "unpack to:")));
        ui.horizontal(|ui| {
            let te = form::field(ui, "unpack.to", tr(de, "Entpacken nach", "Unpack to"), &mut self.to, to_hist, 440.0);
            if fresh {
                te.request_focus();
                preselect(ui.ctx(), te.id, self.to.chars().count());
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(de, "Zu entpackende Dateien:", "Files to unpack:"));
            form::field(
                ui,
                "unpack.only",
                tr(de, "Zu entpackende Dateien", "Files to unpack"),
                &mut self.only,
                only_hist,
                300.0,
            );
        });
        let labels: Vec<&str> = ENC.iter().map(|e| e.0).collect();
        ui.horizontal(|ui| {
            ui.label(tr(de, "Kodierung der Namen:", "Name encoding:"));
            form::combo(ui, "unpack.enc", &mut self.enc, &labels, 300.0);
        });
        ui.checkbox(&mut self.paths, tr(de, "Ordner aus dem Archiv anlegen", "Create the folders of the archive"));
        ui.horizontal(|ui| {
            ui.label(tr(de, "Vorhandene Dateien:", "Files that exist:"));
            form::combo(ui, "unpack.over", &mut self.over, if de { &OVER_DE } else { &OVER_EN }, 300.0);
        });
        ui.checkbox(
            &mut self.each,
            tr(
                de,
                "Je Archiv einen Ordner mit dessen Namen anlegen",
                "Create a folder for each archive, named after it",
            ),
        );
        more::buttons(ui, |ui| {
            c.ok |= more::push(ui, "OK");
            c.queue |= more::push(ui, tr(de, "F2 Einreihen", "F2 Queue"));
            c.pick |= more::push(ui, tr(de, "Verzeichnisbaum", "Folder tree"));
            c.cancel |= more::push(ui, tr(de, "Abbrechen", "Cancel"));
        });
    }

    /// Remembers the entries and unpacks the archives one after the other, into the target folder (or one for each).
    /// `queue`: they wait for their turn in the background.
    fn unpack_now(&mut self, app: &mut App, queue: bool) {
        form::remember(&mut app.set, "unpack.to", &self.to);
        form::remember(&mut app.set, "unpack.only", &self.only);
        app.save_conf();
        let to = self.to.trim();
        let dst = self.base.at(to.strip_suffix("*.*").unwrap_or(to));
        let plan = fsops::Plan {
            over: self.over as u8,
            only: only_of(&self.only),
            paths: self.paths,
            cp: ENC[self.enc].1,
            ..Default::default()
        };
        let mut arcs = std::mem::take(&mut self.arcs);
        arcs.reverse();
        let each = self.each;
        if !queue {
            return app.unpack_next(arcs, dst, each, plan);
        }
        let what = arcs.last().map(|a| a.display().to_string()).unwrap_or_default();
        app.line_up(tr(app.de, "Entpacken", "Unpack"), what, move |app| app.unpack_next(arcs, dst, each, plan));
    }
}

impl App {
    /// Unpacks the last of `arcs` into `dst`, then the others.
    fn unpack_next(&mut self, mut arcs: Vec<PathBuf>, dst: PathBuf, each: bool, plan: fsops::Plan) {
        let Some(arc) = arcs.pop() else { return };
        self.x.free = true;
        self.arc_then(arc.clone(), move |app: &mut App| {
            let name = arc.file_name().unwrap_or_default().to_string_lossy();
            let to = if each { dst.join(crate::arch::stem_of(&name)) } else { dst.clone() };
            let title = tr(app.de, "Entpacken", "Unpack");
            match fsops::Job::unpack_plan(title, &arc, "", None, &to, plan.clone()) {
                Ok(j) => {
                    app.job = Some(j);
                    // the next one starts whatever became of this one: its errors are on the screen and stay
                    app.x.then = Some(Box::new(move |app: &mut App, _| {
                        let said = std::mem::replace(&mut app.dlg, Dlg::None);
                        app.unpack_next(arcs, dst, each, plan);
                        app.front(said);
                    }));
                }
                Err(e) => app.error(e),
            }
        });
    }

    /// Shows a message now, or behind the window that is in front.
    pub fn front(&mut self, d: Dlg) {
        match self.dlg {
            Dlg::None => self.dlg = d,
            _ if matches!(d, Dlg::None) => {}
            _ => self.x.back.push(d),
        }
    }
}

/// The question whether marked names go to the recycle bin or are deleted for good.
pub struct DelWin {
    paths: Vec<PathBuf>,
    trash: bool,
    text: String,
}

/// Opens the delete question for `paths`.
pub fn open_delete(app: &mut App, paths: Vec<PathBuf>, trash: bool) {
    let de = app.de;
    let text = match (paths.len(), paths.first()) {
        (1, Some(p)) => {
            let name = p.file_name().map(|n| n.text()).unwrap_or_default();
            let what = if p.is_dir() {
                tr(de, "das markierte Verzeichnis", "the marked folder")
            } else {
                tr(de, "die markierte Datei", "the marked file")
            };
            if trash {
                format!(
                    "{} {what} {name} {}",
                    tr(de, "Soll", "Move"),
                    tr(de, "in den Papierkorb?", "to the recycle bin?")
                )
            } else {
                format!(
                    "{} {what} {name} {}",
                    tr(de, "Soll", "Delete"),
                    tr(de, "wirklich endgültig gelöscht werden?", "for good?")
                )
            }
        }
        (n, _) => {
            let what = tr(de, "Dateien/Verzeichnisse", "files/folders");
            if trash {
                format!(
                    "{} {n} {} {what} {}",
                    tr(de, "Sollen die", "Move the"),
                    tr(de, "markierten", "marked"),
                    tr(de, "in den Papierkorb?", "to the recycle bin?")
                )
            } else {
                format!(
                    "{} {n} {} {what} {}",
                    tr(de, "Sollen die", "Delete the"),
                    tr(de, "markierten", "marked"),
                    tr(de, "wirklich endgültig gelöscht werden?", "for good?")
                )
            }
        }
    };
    app.tool(DelWin { paths, trash, text });
}

impl DelWin {
    /// Deletes what was asked about.
    fn yes(&mut self, app: &mut App) {
        let title = tr(app.de, "Löschen", "Delete");
        app.job = Some(fsops::Job::delete(title, std::mem::take(&mut self.paths), self.trash));
    }
}

impl form::Tool for DelWin {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        let de = app.de;
        let (mut yes, mut no) = (false, false);
        let closed = form::window(ctx, "delete", tr(de, "Löschen", "Delete"), 420.0, |ui| {
            ui.label(self.text.as_str());
            more::buttons(ui, |ui| {
                yes |= more::push(ui, tr(de, "Ja", "Yes"));
                no |= more::push(ui, tr(de, "Nein", "No"));
                no |= more::push(ui, tr(de, "Abbrechen", "Cancel"));
            });
        });
        if yes || enter {
            self.yes(app);
            return false;
        }
        !(closed || no)
    }
}

/// The queues the transfers window shows: the background jobs, the pause flag, and the FTP and check workers.
struct Queues<'a> {
    bg: &'a mut Vec<super::Job>,
    pause: &'a mut bool,
    ftp: &'a [super::Busy],
    checks: &'a [super::Busy],
}

impl Queues<'_> {
    fn workers(&self) -> usize {
        self.ftp.len() + self.checks.len()
    }
}

/// The selection and the requests the transfers window makes in one frame.
struct Pick {
    sel: usize,
    drop: Option<usize>,
    move_to: Option<i32>,
    limit: (bool, u32),
}

/// The speed limit of all copies: whether it is on, and its kB/s.
pub fn limit(set: &conf::Settings) -> (bool, u32) {
    let kbs = set.free("transfer.kbs").trim().parse::<u32>().ok().filter(|v| *v >= 1).unwrap_or(5);
    (set.free("transfer.limit") == "1", kbs)
}

/// Keeps the limit when a window changed it.
pub fn set_limit(app: &mut App, was: (bool, u32), now: (bool, u32)) {
    if now != was {
        app.set.set_free("transfer.limit", if now.0 { "1" } else { "" });
        app.set.set_free("transfer.kbs", &now.1.to_string());
        app.save_conf();
    }
}

/// The background transfers: the running one, the queue and the speed limit.
pub fn transfers(app: &mut App, ctx: &egui::Context) {
    if !app.bg_open {
        return;
    }
    let de = app.de;
    let mut open = true;
    let sel_id = egui::Id::NULL.with("transfers.sel");
    let saved = limit(&app.set);
    let mut pick = Pick { sel: ctx.data(|d| d.get_temp(sel_id)).unwrap_or(0), drop: None, move_to: None, limit: saved };
    let (th, fmt, asks) = (&app.opts.th, &app.opts.fmt, app.bg.iter().any(|j| j.ask.is_some()));
    let mut q = Queues { bg: &mut app.bg, pause: &mut app.bg_pause, ftp: &app.x.ftp_bg, checks: &app.x.checks_bg };
    pick.sel = pick.sel.min((q.bg.len() + q.workers()).saturating_sub(1));
    // drawn smaller when it does not fit, like the dialogs of `more::modal`, but it stays in its corner
    let id = egui::Id::NULL.with("transfers");
    let screen = ctx.content_rect();
    let edge = egui::Vec2::splat(12.0);
    let size = ctx.memory(|m| m.area_rect(id)).map_or(egui::Vec2::ZERO, |r| r.size()) + 2.0 * edge;
    let k = (screen.size() / size).min_elem().min(1.0);
    let layer = egui::LayerId::new(egui::Order::Middle, id);
    ctx.set_transform_layer(layer, egui::emath::TSTransform::new(screen.max.to_vec2() * (1.0 - k), k));
    egui::Window::new(tr(de, "Hintergrund-Transfers", "Background transfers"))
        .id(id)
        .constrain_to(egui::Rect::from_min_max(screen.max - screen.size().max(size), screen.max))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::RIGHT_BOTTOM, -edge)
        .title_bar(false)
        .frame(more::paper(ctx))
        .show(ctx, |ui| {
            ui.set_width(if asks { 640.0 } else { 360.0 });
            more::title(ui, tr(de, "Hintergrund-Transfers", "Background transfers"));
            open = !ui.should_close();
            let left = q.bg.len() + q.workers();
            transfer_header(ui, &q, left);
            transfer_list(ui, de, &q, &mut pick, left);
            if let Some(job) = q.bg.iter_mut().find(|j| j.ask.is_some()) {
                overask::show(ui, de, job, th, fmt);
            }
            transfer_controls(ui, de, &mut q, &mut pick, left);
            speed_row(ui, de, &mut pick.limit);
        });
    if let (Some(d), true) = (pick.move_to, pick.sel < app.bg.len()) {
        let to = (pick.sel as i32 + d).clamp(0, app.bg.len() as i32 - 1) as usize;
        app.bg.swap(pick.sel, to);
        pick.sel = to;
    }
    if let Some(n) = pick.drop {
        app.bg.remove(n);
        pick.sel = 0;
        app.reload_keep();
    }
    ctx.data_mut(|d| d.insert_temp(sel_id, pick.sel));
    set_limit(app, saved, pick.limit);
    if !open {
        app.bg_open = false;
    }
}

/// The current job and the progress of all queued work, with the number of transfers left.
fn transfer_header(ui: &mut egui::Ui, q: &Queues, left: usize) {
    let now = q.bg.first().map(|j| (j.current.clone(), j.progress())).unwrap_or_else(|| ("-".into(), 0.0));
    ui.add(egui::Label::new(now.0).truncate());
    ui.add(egui::ProgressBar::new(now.1).show_percentage().corner_radius(3.0));
    let (done, all) = q.bg.iter().fold((0usize, 0usize), |a, j| (a.0 + j.done(), a.1 + j.total));
    ui.add(
        egui::ProgressBar::new(if all > 0 { done as f32 / all as f32 } else { 0.0 })
            .text(format!("{left}"))
            .corner_radius(3.0),
    );
}

/// The list of all transfers; a click selects one.
fn transfer_list(ui: &mut egui::Ui, de: bool, q: &Queues, pick: &mut Pick, left: usize) {
    more::sheet(ui, |ui| {
        egui::ScrollArea::vertical().max_height(100.0).auto_shrink(false).show(ui, |ui| {
            if left == 0 {
                ui.label(tr(de, "Keine Transfers in der Warteschlange.", "No transfers in the queue."));
            }
            for (n, job) in q.bg.iter().enumerate() {
                let beside = if job.beside { tr(de, " (nebenher)", " (beside the queue)") } else { "" };
                let text = format!("{}{beside}  {}", job.title, job.current);
                if ui.selectable_label(pick.sel == n, text).clicked() {
                    pick.sel = n;
                }
            }
            worker_rows(ui, q, pick);
        })
    });
}

/// The FTP and check workers after the background jobs in the list; a click selects one.
fn worker_rows(ui: &mut egui::Ui, q: &Queues, pick: &mut Pick) {
    for (k, b) in q.ftp.iter().chain(q.checks).enumerate() {
        let note = b.note.lock().map(|n| n.clone()).unwrap_or_default();
        if ui.selectable_label(pick.sel == q.bg.len() + k, format!("{}  {note}", b.title)).clicked() {
            pick.sel = q.bg.len() + k;
        }
    }
}

/// The buttons for moving, pausing and cancelling the selected transfer.
fn transfer_controls(ui: &mut egui::Ui, de: bool, q: &mut Queues, pick: &mut Pick, left: usize) {
    ui.horizontal(|ui| {
        // A vacant queue can be paused before the first copy is added.
        let queue_controls = left == 0 || pick.sel < q.bg.len();
        if ui
            .add_enabled(queue_controls, egui::Button::new("+"))
            .tip(tr(de, "Den gewählten Transfer nach vorn", "Move the selected transfer up"))
            .clicked()
        {
            pick.move_to = Some(-1i32);
        }
        if ui
            .add_enabled(queue_controls, egui::Button::new("-"))
            .tip(tr(de, "Den gewählten Transfer nach hinten", "Move the selected transfer down"))
            .clicked()
        {
            pick.move_to = Some(1);
        }
        let label = if *q.pause { tr(de, "Fortsetzen", "Resume") } else { tr(de, "Pause", "Pause") };
        let pausable = queue_controls || q.checks.iter().any(work::queued);
        if ui.add_enabled(pausable, egui::Button::new(label)).clicked() {
            *q.pause ^= true;
        }
        if pick.sel < q.bg.len() && more::push(ui, tr(de, "Abbrechen", "Cancel")) {
            pick.drop = Some(pick.sel);
        }
        cancel_worker(ui, de, q, pick.sel);
    });
}

/// The cancel button for a worker that is selected.
fn cancel_worker(ui: &mut egui::Ui, de: bool, q: &Queues, sel: usize) {
    if let Some(worker) = sel.checked_sub(q.bg.len()).and_then(|i| q.ftp.iter().chain(q.checks).nth(i)) {
        if more::push(ui, tr(de, "Abbrechen", "Cancel")) {
            worker.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

/// The speed limit: the check box and the kB/s value.
pub fn speed_row(ui: &mut egui::Ui, de: bool, limit: &mut (bool, u32)) {
    ui.horizontal(|ui| {
        ui.checkbox(&mut limit.0, tr(de, "Max.Geschwind.", "Max. speed"));
        ui.add_enabled(limit.0, egui::DragValue::new(&mut limit.1).range(1..=1 << 20).speed(1.0).fixed_decimals(1));
        ui.label("kB/s");
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::e2e::{Rig, NONE};
    use crate::fsops::Job;
    use egui::{Key, Role};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant, SystemTime};

    fn dir(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("twin-panel-copydlg-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    /// Runs a job to its end; every question is answered with `yes` (for all files of that kind).
    fn finish(mut j: fsops::Job, yes: bool) -> fsops::Job {
        let t = Instant::now();
        while !j.step(Duration::from_millis(50)) {
            if j.ask.is_some() {
                j.answer(yes, true);
            }
            assert!(t.elapsed() < Duration::from_secs(30), "the job did not finish");
        }
        j
    }

    /// The names and texts of the files directly in `d`, sorted.
    fn listing(d: &Path) -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> = fs::read_dir(d)
            .unwrap()
            .map(|e| {
                let e = e.unwrap();
                (e.file_name().to_string_lossy().into_owned(), fs::read_to_string(e.path()).unwrap_or_default())
            })
            .collect();
        v.sort();
        v
    }

    /// `src/a.txt` = "new content" and `dst/a.txt` = "old"; the target is older or newer than the source.
    fn pair(name: &str, target_older: bool) -> PathBuf {
        let base = dir(name);
        fs::create_dir_all(base.join("src")).unwrap();
        fs::create_dir_all(base.join("dst")).unwrap();
        fs::write(base.join("src/a.txt"), "new content").unwrap();
        fs::write(base.join("dst/a.txt"), "old").unwrap();
        let day = Duration::from_secs(2 * 86_400);
        let when = if target_older { SystemTime::now() - day } else { SystemTime::now() + day };
        fs::File::options().write(true).open(base.join("dst/a.txt")).unwrap().set_modified(when).unwrap();
        base
    }

    fn one_file_copy(base: &Path, plan: fsops::Plan) -> fsops::Job {
        Job::copy_plan("c", vec![(base.join("src/a.txt"), base.join("dst/a.txt"))], false, plan)
    }

    #[test]
    fn overwrite_modes_1_to_8() {
        // (mode, target older than the source, text of a.txt afterwards, files in the folder)
        let cases: &[(u8, bool, &str, usize)] = &[
            (1, true, "new content", 1),
            (1, false, "new content", 1),
            (2, true, "old", 1),
            (3, true, "new content", 1),
            (3, false, "old", 1),
            (4, true, "old", 2),         // the copy gets a new name
            (5, true, "new content", 2), // the old target gets a new name
            (6, true, "new content", 1), // the copy is larger than the target
            (7, true, "old", 1),         // the copy is not smaller
            (8, true, "new content", 2), // the older target is renamed
            (8, false, "old", 1),        // the newer target is left alone
        ];
        for &(mode, older, text, n) in cases {
            let base = pair(&format!("over{mode}-{}", older as u8), older);
            let j = finish(one_file_copy(&base, fsops::Plan { over: mode, ..Default::default() }), false);
            assert!(j.errors.is_empty(), "mode {mode}: {:?}", j.errors);
            let got = listing(&base.join("dst"));
            let a = got.iter().find(|(name, _)| name == "a.txt").map(|(_, c)| c.as_str());
            assert_eq!(a, Some(text), "mode {mode}, older {older}: {got:?}");
            assert_eq!(got.len(), n, "mode {mode}, older {older}: {got:?}");
            if n == 2 {
                assert!(
                    got.iter().any(|(_, c)| c == "old") && got.iter().any(|(_, c)| c == "new content"),
                    "mode {mode}: {got:?}"
                );
            }
            let _ = fs::remove_dir_all(&base);
        }
    }

    #[test]
    fn overwrite_mode_0_asks_and_obeys_the_answer() {
        for yes in [false, true] {
            let base = pair(&format!("over0-{yes}"), true);
            let mut j = one_file_copy(&base, fsops::Plan::default());
            let mut asked = 0;
            while !j.step(Duration::from_millis(50)) {
                if let Some(p) = j.ask.clone() {
                    asked += 1;
                    assert_eq!(p.file_name().and_then(|n| n.to_str()), Some("a.txt"));
                    j.answer(yes, false);
                }
            }
            assert_eq!(asked, 1);
            let want = if yes { "new content" } else { "old" };
            assert_eq!(fs::read_to_string(base.join("dst/a.txt")).unwrap(), want);
            let _ = fs::remove_dir_all(&base);
        }
    }

    #[test]
    fn masks_name_the_copies() {
        for (mask, name, want) in [
            ("*.bak", "a.txt", "a.bak"),
            ("*.bak", "noext", "noext.bak"),
            ("*", "keep.me", "keep.me"),
            ("*.*", "noext", "noext"),
            ("*_rest.*", "name.ext", "name_rest.ext"),
            ("start_**_rest.*", "name.ext", "start_name_rest.ext"),
            ("start_*?do*_rest.*", "name.ext", "start_dome_rest.ext"),
            ("??-*.t?t", "abcd.doc", "ab-d.tot"),
            ("x*.*", "abc.tar.gz", "xbc.tar.gz"),
            ("*.bak", ".profile", ".profile.bak"),
        ] {
            assert_eq!(apply_mask(mask, name), want, "{mask} {name}");
        }
        assert_eq!(target_mask("dir/*.bak"), Some(("dir/", "*.bak")));
        assert_eq!(target_mask("d*r/plain"), None);
    }

    #[test]
    fn type_filter_copies_only_matching_files() {
        let base = dir("filter");
        fs::create_dir_all(base.join("src/sub")).unwrap();
        fs::write(base.join("src/a.txt"), "a").unwrap();
        fs::write(base.join("src/b.bin"), "b").unwrap();
        fs::write(base.join("src/sub/c.txt"), "c").unwrap();
        let plan = fsops::Plan { only: only_of("*.txt"), ..Default::default() };
        let j = finish(Job::copy_plan("c", vec![(base.join("src"), base.join("dst"))], false, plan), false);
        assert!(j.errors.is_empty(), "{:?}", j.errors);
        assert!(base.join("dst/a.txt").exists() && base.join("dst/sub/c.txt").exists());
        assert!(!base.join("dst/b.bin").exists());
        assert_eq!(only_of(" *.* "), "");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn verify_compares_the_copy_with_the_original() {
        let base = dir("verify");
        fs::write(base.join("a.bin"), vec![3u8; 300_000]).unwrap();
        let plan = fsops::Plan { verify: true, ..Default::default() };
        let j = finish(Job::copy_plan("c", vec![(base.join("a.bin"), base.join("b.bin"))], false, plan), false);
        assert!(j.errors.is_empty(), "{:?}", j.errors);
        assert_eq!(fs::read(base.join("b.bin")).unwrap(), vec![3u8; 300_000]);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn speed_limit_slows_a_streamed_copy() {
        let base = dir("rate");
        fs::write(base.join("src.bin"), vec![1u8; 4096]).unwrap();
        let mut j =
            Job::copy_plan("c", vec![(base.join("src.bin"), base.join("dst.bin"))], false, fsops::Plan::default());
        j.conf.rate = 2; // kB/s: 4 kB need about two seconds
        let t = Instant::now();
        let j = finish(j, false);
        assert!(j.errors.is_empty(), "{:?}", j.errors);
        assert!(t.elapsed() >= Duration::from_millis(1500), "{:?}", t.elapsed());
        assert_eq!(fs::metadata(base.join("dst.bin")).unwrap().len(), 4096);
        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(windows)]
    #[test]
    fn skip_unread_leaves_locked_files_out() {
        use std::os::windows::fs::OpenOptionsExt;
        let base = dir("unread");
        fs::create_dir_all(base.join("src")).unwrap();
        fs::write(base.join("src/ok.txt"), "ok").unwrap();
        fs::write(base.join("src/locked.txt"), "locked").unwrap();
        // share mode 0: no other handle may open the file while this one is open
        let lock = fs::OpenOptions::new().read(true).share_mode(0).open(base.join("src/locked.txt")).unwrap();
        let plan = fsops::Plan { skip_unread: true, ..Default::default() };
        let j = finish(Job::copy_plan("c", vec![(base.join("src"), base.join("skip"))], false, plan), false);
        assert!(j.errors.is_empty(), "{:?}", j.errors);
        assert!(base.join("skip/ok.txt").exists() && !base.join("skip/locked.txt").exists());
        let j = finish(
            Job::copy_plan("c", vec![(base.join("src"), base.join("fail"))], false, fsops::Plan::default()),
            false,
        );
        assert!(!j.errors.is_empty(), "without the option the locked file is an error");
        drop(lock);
        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(windows)]
    #[test]
    fn hidden_targets_are_replaced_without_a_question_when_asked() {
        for hidsys in [false, true] {
            let base = pair(&format!("hidsys-{hidsys}"), true);
            fsops::set_attrs(&base.join("dst/a.txt"), [None, None, Some(true), None]).unwrap();
            let mut j = one_file_copy(&base, fsops::Plan { hidsys, ..Default::default() });
            let mut asked = false;
            while !j.step(Duration::from_millis(50)) {
                if j.ask.is_some() {
                    asked = true;
                    j.answer(false, false);
                }
            }
            assert_eq!(asked, !hidsys);
            let want = if hidsys { "new content" } else { "old" };
            assert_eq!(fs::read_to_string(base.join("dst/a.txt")).unwrap(), want);
            let _ = fs::remove_dir_all(&base);
        }
    }

    #[cfg(windows)]
    #[test]
    fn ntfs_permissions_copy_runs_clean() {
        let base = pair("ntfs", true);
        let plan = fsops::Plan { ntfs: true, over: 1, ..Default::default() };
        let j = finish(one_file_copy(&base, plan), false);
        assert!(j.errors.is_empty(), "{:?}", j.errors);
        assert_eq!(fs::read_to_string(base.join("dst/a.txt")).unwrap(), "new content");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn unpack_options_work_as_the_window_sets_them() {
        let base = dir("unpack-opts");
        fs::create_dir_all(base.join("copy/sub")).unwrap();
        fs::write(base.join("copy/top.txt"), "top").unwrap();
        fs::write(base.join("copy/sub/b.bin"), "bin").unwrap();
        let zip = base.join("x.zip");
        fsops::zip_up(&[base.join("copy")], &zip, 6);
        let unpack = |dst: &Path, plan: fsops::Plan| {
            let j = finish(fsops::Job::unpack_plan("u", &zip, "", None, dst, plan).unwrap(), false);
            assert!(j.errors.is_empty(), "{:?}", j.errors);
        };
        // paths off: every file lands in the target folder itself
        let flat = base.join("flat");
        unpack(&flat, fsops::Plan { paths: false, ..Default::default() });
        assert!(flat.join("top.txt").exists() && flat.join("b.bin").exists() && !flat.join("copy").exists());
        // paths on: the folders come along
        let deep = base.join("deep");
        unpack(&deep, fsops::Plan { paths: true, ..Default::default() });
        assert!(deep.join("copy/sub/b.bin").exists());
        // an existing file: left alone (2) or overwritten (1)
        fs::write(deep.join("copy/top.txt"), "keep").unwrap();
        unpack(&deep, fsops::Plan { paths: true, over: 2, ..Default::default() });
        assert_eq!(fs::read_to_string(deep.join("copy/top.txt")).unwrap(), "keep");
        unpack(&deep, fsops::Plan { paths: true, over: 1, ..Default::default() });
        assert_eq!(fs::read_to_string(deep.join("copy/top.txt")).unwrap(), "top");
        // the wildcard: only the matching files
        let only = base.join("only");
        unpack(&only, fsops::Plan { paths: true, only: "*.bin".into(), ..Default::default() });
        assert!(only.join("copy/sub/b.bin").exists() && !only.join("copy/top.txt").exists());
        // the names with a code page: UTF-8 as the archive has them
        let utf = base.join("utf");
        unpack(&utf, fsops::Plan { paths: true, cp: Some(65001), ..Default::default() });
        assert!(utf.join("copy/top.txt").exists());
        let _ = fs::remove_dir_all(&base);
    }

    fn win(r: &Rig, kind: Kind, names: &[&str], target: &str) -> CopyWin {
        CopyWin {
            kind,
            from: r.base.clone(),
            names: names.iter().map(|n| n.to_string()).collect(),
            to: r.base.clone(),
            subs: vec![],
            marked: vec![],
            target: target.into(),
            only: String::new(),
            remote: false,
            branch: true,
            single_dir: false,
            fresh: false,
            count: count_bg(vec![]),
            open: false,
            over: 1,
            skip_unread: false,
            hidsys: false,
            ntfs: false,
            verify: false,
            relative: false,
            all: false,
            outside: false,
            #[cfg(not(windows))]
            how: 0,
            pick: form::Pick::default(),
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn links_of_every_kind() {
        let mut r = Rig::new("copydlg-links", &[("sub/a.txt", "a"), ("to/", "")]);
        r.go(0, "sub");
        r.go(1, "to");
        r.on("a.txt");
        for (how, name) in ["voll", "kurz", "hart"].iter().enumerate() {
            open_copy(&mut r.app, Kind::Link);
            let w = form::state::<CopyWin>(&mut r.app.dlg).unwrap();
            // the name is taken as it is, without an ending
            assert_eq!(w.target, r.base.join("to/a.txt").display().to_string());
            (w.how, w.target) = (how, r.base.join("to").join(name).display().to_string());
            // Enter counts once the window has been drawn
            r.settle();
            r.key(egui::Key::Enter, NONE);
            r.wait();
            assert_eq!(r.read(&format!("to/{name}")), "a");
        }
        let leads = |n: &str| fs::read_link(r.p(n)).ok();
        assert_eq!(leads("to/voll"), Some(r.p("sub/a.txt")));
        assert_eq!(leads("to/kurz"), Some("../sub/a.txt".into()));
        assert_eq!(leads("to/hart"), None);
        // a link in the list is marked and says where it leads
        let e = r.app.panels[1].entries.iter().find(|e| e.name == "kurz").unwrap();
        assert_eq!((e.link.as_str(), e.size), ("../sub/a.txt", 1));
    }

    #[test]
    fn copy_keeps_relative_paths_when_asked() {
        // a name in the branch view carries its folder
        let sep = std::path::MAIN_SEPARATOR;
        let name = format!("sub{sep}x.txt");
        let mut r = Rig::new("copydlg-relative", &[("sub/x.txt", "x"), ("to/", "")]);
        let mut w = win(&r, Kind::Copy, &[name.as_str()], "to");
        w.relative = true;
        assert!(!w.go(&mut r.app, false));
        r.wait();
        assert!(r.has("to/sub/x.txt") && !r.has("to/x.txt"));
        let mut w = win(&r, Kind::Copy, &[name.as_str()], "to");
        assert!(!w.go(&mut r.app, false));
        r.wait();
        assert!(r.has("to/x.txt"));
    }

    #[test]
    fn folder_into_itself_is_refused_with_a_message() {
        let mut r = Rig::new("copydlg-itself", &[("sub/x.txt", "x")]);
        let sep = std::path::MAIN_SEPARATOR;
        let mut w = win(&r, Kind::Copy, &["sub"], &format!("sub{sep}inner"));
        w.single_dir = true;
        assert!(w.go(&mut r.app, false), "the window stays open");
        let (_, text) = r.info();
        assert_eq!(
            text,
            format!(
                "Sie können ein Verzeichnis [hier: {}] nicht in sein eigenes Unterverzeichnis [{}] kopieren !!!",
                r.p("sub").display(),
                r.p("sub/inner").display()
            )
        );
        assert!(!r.has("sub/inner"));
    }

    #[cfg(windows)]
    #[test]
    fn shortcut_is_written_under_the_target_name() {
        let mut r = Rig::new("copydlg-link", &[("a.txt", "a"), ("to/", "")]);
        let mut w = win(&r, Kind::Link, &["a.txt"], "to/a");
        assert!(!w.go(&mut r.app, false));
        r.wait();
        assert!(r.has("to/a.lnk"));
    }

    #[test]
    fn copy_goes_into_all_marked_folders() {
        let mut r = Rig::new("copydlg-marked", &[("a.txt", "alpha"), ("b/", ""), ("c/", ""), ("d/", "")]);
        r.app.active = 1;
        r.mark(&["b", "c"]);
        r.app.active = 0;
        r.on("a.txt");
        r.key(Key::F5, NONE);
        r.click(Role::Button, "Optionen >>", 0);
        r.click(Role::CheckBox, "In jeden Ordner kopieren, der drüben markiert ist", 0);
        r.key(Key::Enter, NONE);
        r.wait();
        assert_eq!((r.read("b/a.txt"), r.read("c/a.txt")), ("alpha".to_string(), "alpha".to_string()));
        assert!(!r.has("d/a.txt"));
    }

    #[test]
    fn copy_window_keys_keep_target_and_type() {
        let mut r = Rig::new("copydlg-keys", &[("a.txt", "alpha"), ("to/", "")]);
        r.go(1, "to");
        r.on("a.txt");
        r.key(Key::F5, NONE);
        let target = copy_of(&r.app.dlg).unwrap().target.clone();
        r.key(Key::F7, NONE);
        assert!(form::history(&r.app.set, KEEP_TO).contains(&target));
        r.fill(1, "*.txt");
        r.key(Key::F8, NONE);
        assert_eq!(form::history(&r.app.set, KEEP_TYPE), ["*.txt"]);
        r.key(Key::Escape, NONE);
        assert!(r.calm());
    }

    #[test]
    fn type_field_filters_the_copy() {
        let mut r = Rig::new("copydlg-type", &[("a.txt", "alpha"), ("b.bin", "bin"), ("to/", "")]);
        r.go(1, "to");
        r.mark(&["a.txt", "b.bin"]);
        r.key(Key::F5, NONE);
        r.fill(1, "*.txt");
        r.key(Key::Enter, NONE);
        r.wait();
        assert!(r.has("to/a.txt") && !r.has("to/b.bin"));
    }

    #[test]
    fn f2_queues_the_copy_and_pause_holds_it() {
        let mut r = Rig::new("copydlg-queue", &[("a.txt", "alpha"), ("to/", "")]);
        r.go(1, "to");
        r.on("a.txt");
        r.app.bg_open = true;
        r.settle();
        r.click(Role::Button, "Pause", 0);
        assert!(r.app.bg_pause);
        r.key(Key::F5, NONE);
        r.key(Key::F2, NONE);
        assert!(copy_of(&r.app.dlg).is_none(), "the window closes");
        assert_eq!(r.app.bg.len(), 1, "the copy waits in the background queue");
        r.settle();
        assert!(!r.has("to/a.txt"), "paused: nothing is copied");
        r.click(Role::Button, "Fortsetzen", 0);
        assert!(!r.app.bg_pause);
        r.wait();
        assert_eq!(r.read("to/a.txt"), "alpha");
    }

    #[test]
    fn transfers_buttons_and_speed_setting() {
        let mut r = Rig::new("copydlg-transfers", &[]);
        assert_eq!(rate(&r.app.set), 0);
        r.app.set.set_free("transfer.limit", "1");
        r.app.set.set_free("transfer.kbs", "7");
        assert_eq!(rate(&r.app.set), 7);
        r.app.set.set_free("transfer.kbs", "0");
        assert_eq!(rate(&r.app.set), 1);
        r.app.set.set_free("transfer.limit", "");
        assert_eq!(rate(&r.app.set), 0);
        // the window on an empty queue: the arrows do nothing and do not panic
        r.app.bg_open = true;
        r.settle();
        r.click(Role::Button, "+", 0);
        r.click(Role::Button, "-", 0);
        assert!(r.app.bg.is_empty());
        r.click(Role::CheckBox, "Max.Geschwind.", 0);
        assert_eq!(r.app.set.free("transfer.limit"), "1");
        r.click(Role::CheckBox, "Max.Geschwind.", 0);
        assert_eq!(r.app.set.free("transfer.limit"), "");
    }

    #[test]
    fn delete_question_texts_and_answers() {
        let mut r = Rig::new("copydlg-delete", &[("a.txt", "a"), ("sub/", ""), ("b.txt", "b")]);
        let (a, b, sub) = (r.p("a.txt"), r.p("b.txt"), r.p("sub"));
        open_delete(&mut r.app, vec![a.clone()], true);
        r.settle();
        assert_eq!(delete_of(&r.app.dlg).unwrap().0, "Soll die markierte Datei a.txt in den Papierkorb?");
        r.click(Role::Button, "Nein", 0);
        assert!(r.calm() && r.has("a.txt"));
        open_delete(&mut r.app, vec![sub], false);
        r.settle();
        assert_eq!(
            delete_of(&r.app.dlg).unwrap().0,
            "Soll das markierte Verzeichnis sub wirklich endgültig gelöscht werden?"
        );
        r.click(Role::Button, "Abbrechen", 0);
        assert!(r.calm() && r.has("sub"));
        open_delete(&mut r.app, vec![a, b], false);
        r.settle();
        assert_eq!(
            delete_of(&r.app.dlg).unwrap().0,
            "Sollen die 2 markierten Dateien/Verzeichnisse wirklich endgültig gelöscht werden?"
        );
        r.click(Role::Button, "Ja", 0);
        r.wait();
        assert!(!r.has("a.txt") && !r.has("b.txt"));
    }

    #[test]
    fn unpack_window_options_reach_the_job() {
        let mut r = Rig::new("copydlg-unpack-ui", &[("copy/top.txt", "top"), ("copy/sub/b.bin", "bin")]);
        fsops::zip_up(&[r.p("copy")], &r.p("x.zip"), 6);
        r.go(0, "");
        r.on("x.zip");
        r.menu("Dateien", "Entpacken...");
        assert!(unpack_open(&r.app.dlg));
        let out = r.p("out");
        r.fill(0, &format!("{}{}", out.display(), std::path::MAIN_SEPARATOR));
        r.click(Role::CheckBox, "Ordner aus dem Archiv anlegen", 0);
        r.click(Role::CheckBox, "Je Archiv einen Ordner mit dessen Namen anlegen", 0);
        r.click(Role::Button, "OK", 0);
        r.wait();
        assert!(r.has("out/x/top.txt") && r.has("out/x/b.bin") && !r.has("out/x/copy"));
    }

    #[test]
    fn kept_entries_come_first_once() {
        let a = vec!["x".to_string(), "y".to_string()];
        let b = vec!["y".to_string(), "z".to_string()];
        assert_eq!(merged(&[&a, &b]), ["x", "y", "z"]);
        assert_eq!(only_of(" *.* "), "");
        assert_eq!(only_of(" *.txt "), "*.txt");
    }

    /// The question of a transfer makes the window high; the cross at its top stays to be reached.
    #[test]
    fn the_transfers_fit_into_the_window_with_a_big_font() {
        let mut r = Rig::plain("copydlg-transfers-font", &[("src/a.txt", "new"), ("dst/a.txt", "old")]);
        r.go(0, "src");
        r.go(1, "dst");
        r.on("a.txt");
        r.key(Key::F5, NONE);
        r.click(Role::Button, "F2 Einreihen", 0);
        r.queue_asks();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, r.size);
        for dpi in ["96", "154", "192"] {
            r.dpi(dpi);
            let id = egui::Id::NULL.with("transfers");
            let layer = egui::LayerId::new(egui::Order::Middle, id);
            let at = r.ctx.memory(|m| m.area_rect(id)).unwrap();
            let drawn = r.ctx.layer_transform_to_global(layer).map_or(at, |t| t * at);
            assert!(screen.contains_rect(drawn), "{dpi} dpi: {drawn:?}");
        }
    }
}
