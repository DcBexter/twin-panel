//! The programs installed on Linux and the file types they open: desktop entries, the shared MIME database and
//! mimeapps.list (the specs of freedesktop.org), and the window that chooses a program for a file.
//! Everything is read directly, so no helper program has to be installed.
#![cfg(all(unix, not(target_os = "macos")))]

use super::{clip, egui, form, lnx, mech, more, tr, App, Cmd};
use crate::more::Tip as _;
use crate::raw::{At, Raw};
use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

/// An installed program: one desktop entry.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Program {
    pub id: String,
    pub name: String,
    pub exec: String,
    icon: String,
    /// it needs a terminal window
    pub terminal: bool,
    mimes: Vec<String>,
    /// it wants to be in no menu
    quiet: bool,
    pub file: PathBuf,
}

/// The folders all this is read from; the user's own come first.
#[derive(Clone)]
pub struct Env {
    pub config: Vec<PathBuf>,
    pub data: Vec<PathBuf>,
}

/// The paths of a variable such as XDG_DATA_DIRS, or the usual ones.
fn dirs_of(var: &str, usual: &str) -> Vec<PathBuf> {
    let v = std::env::var_os(var).filter(|v| !v.is_empty()).unwrap_or_else(|| usual.into());
    std::env::split_paths(&v).filter(|p| p.is_absolute()).collect()
}

#[cfg(test)]
thread_local! {
    /// The made-up folders of a test; without them it sees no programs at all.
    pub static FAKE: std::cell::RefCell<Option<Env>> = const { std::cell::RefCell::new(None) };
    /// what $XDG_CURRENT_DESKTOP says to a test
    pub static DESKTOP: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

#[cfg(test)]
impl Env {
    /// Folders below `base`: "config", "own" (the user's data) and "sys" (that of the system).
    pub fn below(base: &Path) -> Env {
        Env { config: vec![base.join("config"), base.join("etc")], data: vec![base.join("own"), base.join("sys")] }
    }
}

impl Env {
    #[cfg(test)]
    pub fn system() -> Env {
        FAKE.with(|f| f.borrow().clone())
            .unwrap_or(Env { config: vec!["/nonexistent".into()], data: vec!["/nonexistent".into()] })
    }

    #[cfg(not(test))]
    pub fn system() -> Env {
        Env::from_vars()
    }

    #[cfg_attr(test, allow(dead_code))]
    fn from_vars() -> Env {
        let home = super::fsops::home().unwrap_or_default();
        let own = |var: &str, dir: &str| dirs_of(var, "").into_iter().next().unwrap_or_else(|| home.join(dir));
        let mut config = vec![own("XDG_CONFIG_HOME", ".config")];
        config.extend(dirs_of("XDG_CONFIG_DIRS", "/etc/xdg"));
        let mut data = vec![own("XDG_DATA_HOME", ".local/share")];
        data.extend(dirs_of("XDG_DATA_DIRS", "/usr/local/share:/usr/share"));
        // programs from Flatpak and Snap, where the session does not name their folders itself
        let more = [data[0].join("flatpak/exports/share"), "/var/lib/flatpak/exports/share".into()];
        for d in more.into_iter().chain(["/var/lib/snapd/desktop".into()]) {
            if !data.contains(&d) {
                data.push(d);
            }
        }
        Env { config, data }
    }

    /// The desktop entry with this id; the first folder that has it wins, and it may say that there is none.
    pub fn program(&self, id: &str, de: bool) -> Option<Program> {
        // the id is a file name: a path in it would lead out of the folders
        if id.contains('/') || !id.ends_with(".desktop") {
            return None;
        }
        // a "-" can stand for a sub-folder
        let names = [id.to_string(), id.replacen('-', "/", 1)];
        self.data.iter().flat_map(|d| names.iter().map(|n| d.join("applications").join(n))).find_map(|f| {
            let text = std::fs::read_to_string(&f).ok()?;
            Some(read_entry(&text, id, de).map(|p| Program { file: f, ..p }))
        })?
    }

    /// Every installed program, by name.
    pub fn programs(&self, de: bool) -> Vec<Program> {
        let mut seen: BTreeMap<String, Option<Program>> = BTreeMap::new();
        for d in &self.data {
            let base = d.join("applications");
            let subs = files(&base).into_iter().filter(|p| p.is_dir()).collect::<Vec<_>>();
            for f in files(&base).into_iter().chain(subs.iter().flat_map(|s| files(s))) {
                let id = f.strip_prefix(&base).unwrap_or(&f).to_string_lossy().replace('/', "-");
                if !id.ends_with(".desktop") || seen.contains_key(&id) {
                    continue;
                }
                if let Ok(text) = std::fs::read_to_string(&f) {
                    let p = read_entry(&text, &id, de).map(|p| Program { file: f, ..p });
                    seen.insert(id, p);
                }
            }
        }
        let mut v: Vec<Program> = seen.into_values().flatten().collect();
        v.sort_by_key(|p| p.name.to_lowercase());
        v
    }

    /// The program that makes small pictures of a type, as words with %i, %u, %o and %s to fill in.
    pub fn thumbnailer(&self, mime: &str) -> Option<Vec<String>> {
        self.data.iter().flat_map(|d| files(&d.join("thumbnailers"))).find_map(|f| {
            let text = std::fs::read_to_string(f).ok()?;
            let get =
                |k: &str| text.lines().find_map(|l| l.strip_prefix(k)?.trim_start().strip_prefix('=')).map(str::trim);
            get("MimeType")?.split(';').any(|m| m == mime).then_some(())?;
            let words = words(get("Exec")?);
            resolve(get("TryExec").unwrap_or(words.first()?))?;
            Some(words)
        })
    }

    /// What the desktop calls itself, in small letters, the most exact name first.
    pub fn desktops(&self) -> Vec<String> {
        #[cfg(test)]
        let desks = DESKTOP.with(|d| d.borrow().clone());
        #[cfg(not(test))]
        let desks = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
        desks.to_lowercase().split(':').filter(|d| !d.is_empty() && !d.contains('/')).map(str::to_string).collect()
    }

    /// The type a name tells, if it tells one.
    pub fn mime_of_name(&self, name: &str) -> Option<String> {
        by_name(&self.db().globs, name).map(str::to_string)
    }

    /// The texts of all mimeapps.list files, the strongest first.
    fn lists(&self) -> Vec<String> {
        let own = self.desktops().into_iter().map(|d| format!("{d}-mimeapps.list"));
        let names: Vec<String> = own.chain(["mimeapps.list".to_string()]).collect();
        let dirs = self.config.iter().cloned().chain(self.data.iter().map(|d| d.join("applications")));
        let files = dirs.flat_map(|d| names.iter().map(move |n| d.join(n)).collect::<Vec<_>>());
        files.filter_map(|f| std::fs::read_to_string(f).ok()).collect()
    }

    /// The type itself, then the more general ones it belongs to.
    pub fn family(&self, mime: &str) -> Vec<String> {
        let db = self.db();
        let mut out = vec![mime.to_string()];
        let mut at = 0;
        while at < out.len() {
            let m = out[at].clone();
            let mut up: Vec<String> = db.above.iter().filter(|l| l.0 == m).map(|l| l.1.clone()).collect();
            if m.starts_with("text/") {
                up.push("text/plain".into());
            }
            // everything is a row of bytes: that says nothing about the program to use
            up.retain(|u| !out.contains(u) && u != "application/octet-stream");
            out.extend(up);
            at += 1;
        }
        out
    }

    /// The programs for a type, the one that opens it first.
    pub fn for_mime(&self, mime: &str, all: &[Program]) -> Vec<Program> {
        self.for_mime_in(&self.lists(), mime, all)
    }

    /// The same with lists that were read before, for many types at once.
    fn for_mime_in(&self, lists: &[String], mime: &str, all: &[Program]) -> Vec<Program> {
        let mut out: Vec<Program> = Vec::new();
        for m in self.family(mime) {
            let (named, gone) = named(lists, &m);
            let known = all.iter().filter(|p| p.mimes.contains(&m) && !gone.contains(&p.id)).map(|p| p.id.clone());
            for id in named.into_iter().chain(known) {
                if let Some(p) = all.iter().find(|p| p.id == id).filter(|p| !out.contains(p)) {
                    out.push(p.clone());
                }
            }
        }
        out
    }

    /// The program that opens a type; looks through all programs only when no list names one.
    pub fn default_for(&self, mime: &str, de: bool) -> Option<Program> {
        let lists = self.lists();
        named(&lists, mime).0.iter().find_map(|id| self.program(id, de)).or_else(|| {
            let all = self.programs(de);
            self.for_mime_in(&lists, mime, &all).into_iter().next()
        })
    }

    /// Every ending with the program that opens it ("" = none), and all programs.
    pub fn endings(&self, de: bool) -> (Vec<(String, String)>, Vec<Program>) {
        let (lists, all) = (self.lists(), self.programs(de));
        let mut known: BTreeMap<String, String> = BTreeMap::new();
        let of = |m: &str| self.for_mime_in(&lists, m, &all).into_iter().next().map(|p| p.id).unwrap_or_default();
        let ends = extensions(&self.db().globs).into_iter();
        let ends = ends.map(|(e, m)| (e, known.entry(m).or_insert_with_key(|m| of(m)).clone())).collect();
        (ends, all)
    }

    /// The type of an ending such as ".txt".
    pub fn mime_of_ending(&self, ext: &str) -> Option<String> {
        extensions(&self.db().globs).into_iter().find(|(e, _)| e == ext).map(|(_, m)| m)
    }

    /// Makes `id` the program of a type, in the user's own list; None takes the program away that opens it now.
    pub fn set_default(&self, mime: &str, id: Option<&str>) -> io::Result<()> {
        let list = self.config[0].join("mimeapps.list");
        // a list that is a link into a folder of settings stays one
        let list = std::fs::canonicalize(&list).unwrap_or(list);
        let mut text = match std::fs::read_to_string(&list) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
            other => other?,
        };
        let ids = |text: &str, section: &str| list_ids(text, section, mime);
        let joined = |v: &[String]| v.iter().map(|s| format!("{s};")).collect::<String>();
        match id {
            Some(id) => {
                let mut removed = ids(&text, "Removed Associations");
                removed.retain(|r| r != id);
                text = edit_list(&text, "Removed Associations", mime, &joined(&removed));
                text = edit_list(&text, "Default Applications", mime, &format!("{id};"));
                let mut added = ids(&text, "Added Associations");
                added.retain(|a| a != id);
                added.insert(0, id.to_string());
                text = edit_list(&text, "Added Associations", mime, &joined(&added));
            }
            None => {
                let mut removed = ids(&text, "Removed Associations");
                removed.extend(self.default_for(mime, false).map(|p| p.id).filter(|p| !removed.contains(p)));
                let mut added = ids(&text, "Added Associations");
                added.retain(|a| !removed.contains(a));
                text = edit_list(&text, "Default Applications", mime, "");
                text = edit_list(&text, "Added Associations", mime, &joined(&added));
                text = edit_list(&text, "Removed Associations", mime, &joined(&removed));
            }
        }
        write_new(&list, &text)
    }

    /// Writes a desktop entry of the user's own: the one of the program with its name and command, or a new one.
    pub fn save_program(&self, p: &Program) -> io::Result<()> {
        let (id, exec) = (p.id.as_str(), p.exec.replace('\\', "\\\\"));
        if id.contains('/') || !id.ends_with(".desktop") || [&p.name, &exec].iter().any(|s| s.contains(['\n', '\r'])) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, id.to_string()));
        }
        let old = if p.file.as_os_str().is_empty() {
            "[Desktop Entry]\nType=Application\nNoDisplay=true\n".into()
        } else {
            std::fs::read_to_string(&p.file)?
        };
        let terminal = p.terminal.to_string();
        let text = entry_with(&old, &[("Name", &p.name), ("Exec", &exec), ("Terminal", &terminal)]);
        write_new(&self.data[0].join("applications").join(id), &text)
    }
}

/// The programs the lists name for a type, and those they take away. What a stronger list says about a program counts.
fn named(lists: &[String], mime: &str) -> (Vec<String>, Vec<String>) {
    let (mut ids, mut gone): (Vec<String>, Vec<String>) = Default::default();
    for section in ["Default Applications", "Added Associations"] {
        gone.clear();
        for text in lists {
            for id in list_ids(text, section, mime) {
                if !gone.contains(&id) && !ids.contains(&id) {
                    ids.push(id);
                }
            }
            gone.extend(list_ids(text, "Removed Associations", mime));
        }
    }
    (ids, gone)
}

fn files(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect()
}

/// Writes a file whole or not at all.
fn write_new(path: &Path, text: &str) -> io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("/"));
    std::fs::create_dir_all(dir)?;
    let mut f = tempfile::NamedTempFile::new_in(dir)?;
    f.write_all(text.as_bytes())?;
    // readable for other programs of the user, as such files are
    use std::os::unix::fs::PermissionsExt;
    f.as_file().set_permissions(std::fs::Permissions::from_mode(0o644))?;
    f.persist(path).map(|_| ()).map_err(|e| e.error)
}

/// The ids behind `mime` in a section of a mimeapps.list.
fn list_ids(text: &str, section: &str, mime: &str) -> Vec<String> {
    let mut here = false;
    let mut out = Vec::new();
    for l in text.lines().map(str::trim) {
        if let Some(s) = l.strip_prefix('[') {
            here = s.strip_suffix(']') == Some(section);
        } else if let Some((_, v)) = l.split_once('=').filter(|(k, _)| here && k.trim() == mime) {
            out.extend(v.split(';').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string));
        }
    }
    out
}

/// The text of a mimeapps.list with another value behind `mime` in a section; an empty value drops the line.
fn edit_list(text: &str, section: &str, mime: &str, value: &str) -> String {
    let head = format!("[{section}]");
    let mut lines: Vec<String> = Vec::new();
    let (mut here, mut done) = (false, value.is_empty());
    for l in text.lines() {
        if l.trim_start().starts_with('[') {
            here = l.trim() == head;
        } else if here && l.split_once('=').is_some_and(|(k, _)| k.trim() == mime) {
            continue;
        }
        lines.push(l.to_string());
        if here && !done && l.trim() == head {
            lines.push(format!("{mime}={value}"));
            done = true;
        }
    }
    if !done {
        lines.extend([head, format!("{mime}={value}")]);
    }
    lines.join("\n") + "\n"
}

/// A desktop entry with other values for some keys of its main group; translations of these keys go.
fn entry_with(text: &str, keys: &[(&str, &str)]) -> String {
    let mut out = Vec::new();
    let mut here = false;
    for l in text.lines() {
        if l.starts_with('[') {
            here = l.trim() == "[Desktop Entry]";
            out.push(l.to_string());
            if here {
                out.extend(keys.iter().map(|(k, v)| format!("{k}={v}")));
            }
            continue;
        }
        let key = l.split_once('=').map_or("", |(k, _)| k.trim().split('[').next().unwrap_or(""));
        // the program is started from its Exec line, not over the bus, once that line is another one
        if !(here && (keys.iter().any(|k| k.0 == key) || key == "DBusActivatable")) {
            out.push(l.to_string());
        }
    }
    out.join("\n") + "\n"
}

/// Reads a desktop entry; None when it is no program or says that it is not there.
fn read_entry(text: &str, id: &str, de: bool) -> Option<Program> {
    let mut p = Program { id: id.into(), ..Default::default() };
    let (mut here, mut bus, mut kind, mut local) = (false, false, String::new(), String::new());
    for l in text.lines() {
        if l.starts_with('[') {
            here = l.trim() == "[Desktop Entry]";
            continue;
        }
        let Some((k, v)) = l.split_once('=').filter(|_| here) else { continue };
        let v = unescape(v.trim());
        match k.trim() {
            "Type" => kind = v,
            "Name" => p.name = v,
            "Name[de]" | "Name[de_DE]" if de => local = v,
            "DBusActivatable" => bus = v == "true",
            "Exec" => p.exec = v,
            "Icon" => p.icon = v,
            "Terminal" => p.terminal = v == "true",
            "NoDisplay" => p.quiet = v == "true",
            "Hidden" if v == "true" => return None,
            "TryExec" if resolve(&v).is_none() => return None,
            "MimeType" => p.mimes = v.split(';').filter(|m| !m.is_empty()).map(str::to_string).collect(),
            _ => {}
        }
    }
    if !local.is_empty() {
        p.name = local;
    }
    // a program that is only started over the bus has no command of its own
    if p.exec.is_empty() && bus {
        p.exec = format!("gapplication launch {} %U", id.trim_end_matches(".desktop"));
    }
    (kind == "Application" && !p.exec.is_empty()).then_some(p)
}

/// The escapes of a value in a desktop entry.
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        match (c, if c == '\\' { it.next() } else { None }) {
            ('\\', Some('s')) => out.push(' '),
            ('\\', Some('n')) => out.push('\n'),
            ('\\', Some('t')) => out.push('\t'),
            ('\\', Some('r')) => out.push('\r'),
            ('\\', Some('\\')) => out.push('\\'),
            ('\\', Some(other)) => out.extend(['\\', other]),
            _ => out.push(c),
        }
    }
    out
}

/// A program by its path, or by its name on PATH.
pub fn resolve(name: &str) -> Option<PathBuf> {
    if name.contains('/') {
        return Some(PathBuf::from(name)).filter(|p| p.is_file());
    }
    lnx::on_path(name)
}

/// The words of an Exec line; quotes keep blanks together.
pub fn words(exec: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let (mut word, mut open, mut quote) = (String::new(), false, false);
    let mut it = exec.chars();
    while let Some(c) = it.next() {
        match c {
            '"' => (quote, open) = (!quote, true),
            '\\' if quote => word.extend(it.next()),
            c if c.is_whitespace() && !quote => {
                if std::mem::take(&mut open) {
                    out.push(std::mem::take(&mut word));
                }
            }
            c => {
                word.push(c);
                open = true;
            }
        }
    }
    if open {
        out.push(word);
    }
    out
}

impl Program {
    /// One start opens several files.
    fn takes_many(&self) -> bool {
        words(&self.exec).iter().any(|w| w == "%F" || w == "%U")
    }

    /// The commands that open the files: one for all of them, or one per file when the program takes only one.
    pub fn commands(&self, files: &[PathBuf]) -> Vec<Vec<OsString>> {
        let mut w = words(&self.exec);
        let has = |w: &[String], codes: &[&str]| w.iter().any(|t| codes.iter().any(|c| t.contains(c)));
        if !has(&w, &["%f", "%F", "%u", "%U"]) {
            w.push("%f".into());
        }
        if has(&w, &["%f", "%u"]) && !files.is_empty() {
            files.iter().map(|f| self.command(&w, std::slice::from_ref(f))).collect()
        } else {
            vec![self.command(&w, files)]
        }
    }

    fn command(&self, words: &[String], files: &[PathBuf]) -> Vec<OsString> {
        let mut out: Vec<OsString> = Vec::new();
        for w in words {
            match w.as_str() {
                "%f" | "%F" => out.extend(files.iter().map(|f| f.clone().into_os_string())),
                "%u" | "%U" => out.extend(files.iter().map(|f| clip::uri(f).into())),
                "%i" if !self.icon.is_empty() => out.extend(["--icon".into(), self.icon.clone().into()]),
                "%i" => {}
                w => out.push(self.fill(w, files.first())),
            }
        }
        out
    }

    /// One word with its field codes filled in.
    fn fill(&self, w: &str, file: Option<&PathBuf>) -> OsString {
        let mut out: Vec<u8> = Vec::new();
        let mut it = w.chars();
        while let Some(c) = it.next() {
            if c != '%' {
                out.extend(c.encode_utf8(&mut [0; 4]).as_bytes());
                continue;
            }
            match it.next() {
                Some('%') => out.push(b'%'),
                Some('f' | 'F') => out.extend(file.map_or(&b""[..], |f| f.as_os_str().as_bytes())),
                Some('u' | 'U') => out.extend(file.map(|f| clip::uri(f)).unwrap_or_default().as_bytes()),
                Some('c') => out.extend(self.name.as_bytes()),
                Some('k') => out.extend(self.file.as_os_str().as_bytes()),
                _ => {}
            }
        }
        OsString::from_vec(out)
    }

    /// The entry puts file names into a line for a shell, and the shell would take this name for more than a name.
    fn shell_reads(&self, file: &Path) -> bool {
        let words = words(&self.exec);
        let shell = |w: &String| matches!(w.rsplit('/').next(), Some("sh" | "bash" | "dash" | "zsh" | "ksh" | "fish"));
        let inside = |w: &String| w.len() > 2 && ["%f", "%F", "%u", "%U"].iter().any(|c| w.contains(c));
        let plain = |c: char| c.is_alphanumeric() || " /._-+,=@:%".contains(c);
        words.iter().any(shell) && words.iter().any(inside) && !file.to_string_lossy().chars().all(plain)
    }

    /// Opens the files with this program; `dir` is where it starts.
    pub fn open(&self, files: &[PathBuf], dir: &Path) -> io::Result<()> {
        if let Some(f) = files.iter().find(|f| self.shell_reads(f)) {
            let text = format!(
                "{}: {}\nDieses Programm liest Dateinamen als Befehl. Bitte die Datei vorher umbenennen.\n\
                 This program reads file names as a command. Please rename the file first.",
                self.name,
                f.display()
            );
            return Err(io::Error::new(io::ErrorKind::InvalidInput, text));
        }
        for argv in self.commands(files) {
            let mut c = if self.terminal { lnx::in_terminal(&argv)? } else { command_of(&argv) };
            lnx::start(c.current_dir(dir)).map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", self.name)))?;
        }
        Ok(())
    }
}

fn command_of(argv: &[OsString]) -> Command {
    let mut c = Command::new(argv.first().map_or(std::ffi::OsStr::new(""), |a| a.as_os_str()));
    c.args(&argv[1.min(argv.len())..]);
    c
}

/// Opens a file in the program `line` of the settings, or in the one for plain text (F4), not in that of its own type:
/// a web page would open in the browser.
pub fn edit(path: &Path, line: &str) -> io::Result<()> {
    let p = if line.trim().is_empty() {
        Env::system().default_for("text/plain", false).ok_or_else(|| {
            let text =
                "Kein Texteditor gefunden. Einer lässt sich in den Einstellungen unter \"Anzeigen und Bearbeiten\" \
                        eintragen.\nNo text editor found. One can be set in the settings, page \"View and edit\".";
            io::Error::new(io::ErrorKind::NotFound, text)
        })?
    } else {
        own_program(line.trim(), false)?
    };
    p.open(&[path.to_path_buf()], path.parent().unwrap_or(Path::new("/")))
}

/// Whether the name of a program is known to open a window (Some(true)) or to need a terminal (Some(false)).
pub fn window_program(name: &str) -> Option<bool> {
    let leaf = |s: &str| s.rsplit('/').next().unwrap_or(s).to_string();
    let name = leaf(name);
    let mut hits = Env::system().programs(false).into_iter().filter(|p| {
        // "env VAR=x program" and the like: the first word that is no variable and not env itself
        words(&p.exec).iter().find(|w| !w.contains('=') && leaf(w) != "env").is_some_and(|w| leaf(w) == name)
    });
    let first = hits.next()?;
    Some(!first.terminal && !hits.any(|p| p.terminal))
}

// ----- the shared MIME database -----

struct Glob {
    weight: u32,
    mime: String,
    pat: String,
    /// upper and lower case differ
    cased: bool,
}

/// One line of the content rules: these bytes stand somewhere from `at` on.
struct Look {
    depth: usize,
    at: usize,
    range: usize,
    value: Vec<u8>,
    mask: Option<Vec<u8>>,
}

/// The shared MIME database: by name, and by content (with their priority, the highest first).
#[derive(Default)]
struct Db {
    /// a type and a more general one it belongs to
    above: Vec<(String, String)>,
    globs: Vec<Glob>,
    magic: Vec<(u32, String, Vec<Look>)>,
}

fn read_globs(text: &str) -> Vec<Glob> {
    let line = |l: &str| {
        let mut p = l.splitn(4, ':');
        let (weight, mime, pat) = (p.next()?.parse().ok()?, p.next()?.to_string(), p.next()?.to_string());
        Some(Glob { weight, mime, pat, cased: p.next().is_some_and(|f| f.split(':').any(|x| x == "cs")) })
    };
    text.lines().filter_map(line).collect()
}

/// The leading number of `b`; `b` goes on behind it.
fn number(b: &mut &[u8]) -> Option<usize> {
    let n = b.iter().take_while(|c| c.is_ascii_digit()).count();
    let v = std::str::from_utf8(&b[..n]).ok()?.parse().ok();
    *b = &b[n..];
    v
}

/// Reads one line `[depth]>at=value[&mask][~word][+range]` of a "magic" file: two bytes of length, then the value.
fn read_look(b: &mut &[u8]) -> Option<Look> {
    let depth = if b.first()?.is_ascii_digit() { number(b)? } else { 0 };
    *b = b.strip_prefix(b">")?;
    let at = number(b)?;
    *b = b.strip_prefix(b"=")?;
    let len = u16::from_be_bytes([*b.first()?, *b.get(1)?]) as usize;
    let mut value = b.get(2..2 + len)?.to_vec();
    *b = &b[2 + len..];
    let (mut mask, mut range) = (None, 1);
    loop {
        let sign = *b.first()?;
        *b = &b[1..];
        match sign {
            b'&' => {
                mask = Some(b.get(..len)?.to_vec());
                *b = &b[len..];
            }
            b'~' => {
                // numbers in the order of this computer: the file has them with the big end first
                let word = number(b)?;
                if word > 1 && cfg!(target_endian = "little") {
                    value
                        .chunks_mut(word)
                        .chain(mask.iter_mut().flat_map(|m| m.chunks_mut(word)))
                        .for_each(<[u8]>::reverse);
                }
            }
            b'+' => range = number(b)?.max(1),
            b'\n' => return Some(Look { depth, at, range, value, mask }),
            // a newer kind of rule: the line is left out
            _ => return None,
        }
    }
}

/// Reads a "magic" file: sections "[priority:type]", each with its lines.
fn read_magic(data: &[u8]) -> Vec<(u32, String, Vec<Look>)> {
    let mut b = data.strip_prefix(b"MIME-Magic\0\n").unwrap_or_default();
    let mut out: Vec<(u32, String, Vec<Look>)> = Vec::new();
    while !b.is_empty() {
        if b[0] == b'[' {
            let end = b.iter().position(|c| *c == b'\n').unwrap_or(b.len());
            let head = String::from_utf8_lossy(&b[1..end]).trim_end_matches(']').to_string();
            b = &b[(end + 1).min(b.len())..];
            let (prio, mime) = head.split_once(':').unwrap_or(("0", ""));
            out.push((prio.parse().unwrap_or(0), mime.into(), vec![]));
            continue;
        }
        match (read_look(&mut b), out.last_mut()) {
            (Some(l), Some(section)) => section.2.push(l),
            // damaged: what was read so far stands
            _ => break,
        }
    }
    out
}

impl Look {
    fn fits(&self, b: &[u8]) -> bool {
        let same = |w: &[u8]| match &self.mask {
            None => w == self.value,
            Some(m) => w.iter().zip(&self.value).zip(m).all(|((a, v), m)| a & m == v & m),
        };
        let from = b.get(self.at..).unwrap_or_default();
        !self.value.is_empty() && from.windows(self.value.len()).take(self.range).any(same)
    }
}

/// One line that fits is enough, together with one of the lines below it that are set further in.
fn looks_fit(rules: &[Look], b: &[u8]) -> bool {
    let mut i = 0;
    while i < rules.len() {
        let end = i + 1 + rules[i + 1..].iter().take_while(|r| r.depth > rules[i].depth).count();
        if rules[i].fits(b) && (end == i + 1 || looks_fit(&rules[i + 1..end], b)) {
            return true;
        }
        i = end;
    }
    false
}

/// The rules of these folders, read once.
type Known = Vec<(Vec<PathBuf>, Arc<Db>)>;

impl Env {
    fn db(&self) -> Arc<Db> {
        static READ: Mutex<Known> = Mutex::new(Vec::new());
        let mut read = READ.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, db)) = read.iter().find(|r| r.0 == self.data) {
            return db.clone();
        }
        let mut db = Db::default();
        for d in &self.data {
            let above = std::fs::read_to_string(d.join("mime/subclasses")).unwrap_or_default();
            db.above.extend(above.lines().filter_map(|l| l.split_once(' ')).map(|(m, up)| (m.into(), up.into())));
            db.globs.extend(read_globs(&std::fs::read_to_string(d.join("mime/globs2")).unwrap_or_default()));
            db.magic.extend(read_magic(&std::fs::read(d.join("mime/magic")).unwrap_or_default()));
        }
        db.magic.sort_by_key(|m| std::cmp::Reverse(m.0));
        let db = Arc::new(db);
        read.push((self.data.clone(), db.clone()));
        db
    }
}

/// The type of a name: the pattern with the most weight, then the longest one.
fn by_name<'a>(all: &'a [Glob], name: &str) -> Option<&'a str> {
    let low = name.to_lowercase();
    let fits = |g: &&Glob| {
        let (pat, name) = if g.cased { (g.pat.clone(), name) } else { (g.pat.to_lowercase(), low.as_str()) };
        match pat.strip_prefix('*') {
            Some(end) if !end.contains(['*', '?', '[']) => name.ends_with(end),
            _ if pat.contains(['*', '?', '[']) => mech::wild_one(&pat, name),
            _ => pat == name,
        }
    };
    // of equals the first one counts, and max_by_key takes the last
    all.iter().rev().filter(|g| fits(g)).max_by_key(|g| (g.weight, g.pat.len(), g.cased)).map(|g| g.mime.as_str())
}

/// Every plain ending (".txt") with its type.
fn extensions(globs: &[Glob]) -> Vec<(String, String)> {
    let mut map: BTreeMap<String, (u32, &str)> = BTreeMap::new();
    for g in globs.iter().filter(|g| !g.cased) {
        let Some(e) = g.pat.strip_prefix("*.").filter(|e| !e.contains(['*', '?', '['])) else { continue };
        let at = map.entry(format!(".{}", e.to_lowercase())).or_insert((g.weight, &g.mime));
        if g.weight > at.0 {
            *at = (g.weight, &g.mime);
        }
    }
    map.into_iter().map(|(e, (_, m))| (e, m.to_string())).collect()
}

/// The MIME type of a file: by its name, for a name that says nothing by its content.
pub fn mime_of(path: &Path) -> String {
    if path.is_dir() {
        return "inode/directory".into();
    }
    let db = Env::system().db();
    if let Some(m) = by_name(&db.globs, &path.file_name().unwrap_or_default().to_string_lossy()) {
        return m.into();
    }
    let mut head = Vec::new();
    // a pipe or a device is not read: it could wait for ever
    if std::fs::metadata(path).is_ok_and(|m| m.is_file()) {
        let _ = std::fs::File::open(path).and_then(|f| f.take(64 << 10).read_to_end(&mut head));
    }
    let known = db.magic.iter().find(|m| looks_fit(&m.2, &head)).map(|m| m.1.as_str());
    let plain = || if head.contains(&0) { "application/octet-stream" } else { "text/plain" };
    known.unwrap_or_else(plain).into()
}

/// What a type is called in the person's language ("PNG-Bild").
pub fn mime_name(mime: &str, de: bool) -> Option<String> {
    if mime.contains("..") {
        return None;
    }
    let xml = Env::system()
        .data
        .iter()
        .find_map(|d| std::fs::read_to_string(d.join("mime").join(format!("{mime}.xml"))).ok())?;
    let after = |tag: &str| {
        let s = xml.split_once(tag)?.1.split('<').next()?;
        Some(s.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&"))
    };
    after("<comment xml:lang=\"de\">").filter(|_| de).or_else(|| after("<comment>"))
}

// ----- opening, and the window to choose a program -----

/// Opens files with the program of their type; without one the window asks for a program and says why.
pub fn open(app: &mut App, paths: Vec<PathBuf>) {
    let Some(first) = paths.first() else { return };
    let dir = first.parent().unwrap_or(Path::new("/")).to_path_buf();
    match Env::system().default_for(&mime_of(first), app.de) {
        Some(p) => {
            if let Err(e) = p.open(&paths, &dir) {
                app.error(e);
            }
        }
        None => choose(app, paths, true),
    }
}

/// The program a desktop entry starts. A file from anywhere else is only a text until somebody allows it to run.
pub fn launcher(path: &Path, de: bool) -> Option<Program> {
    let name = path.file_name()?.to_str().filter(|n| n.ends_with(".desktop"))?;
    use std::os::unix::fs::PermissionsExt;
    let allowed = std::fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o111 != 0);
    let known = Env::system().data.iter().any(|d| path.starts_with(d.join("applications")));
    let text = std::fs::read_to_string(path).ok().filter(|_| allowed || known)?;
    read_entry(&text, name, de).map(|p| Program { file: path.into(), ..p })
}

/// A file of the active panel, and when it is marked the other marked ones of its type.
pub fn marked_with(app: &App, path: &Path) -> Vec<PathBuf> {
    let p = &app.panels[app.active];
    let mut all = vec![path.to_path_buf()];
    if p.cur().is_some_and(|e| e.selected) && p.remote.is_none() && p.zip.is_none() {
        let mime = mime_of(path);
        let marked = p.entries.iter().filter(|e| e.selected && !e.is_dir).map(|e| p.dir.at(&e.name));
        all.extend(marked.filter(|f| f != path && mime_of(f) == mime));
    }
    all
}

/// Enter on a file of the active panel: marked files go together to a program that opens several at once.
pub fn enter(app: &mut App, path: &Path) {
    let mut all = marked_with(app, path);
    if all.len() > 1 && !Env::system().default_for(&mime_of(path), false).is_some_and(|p| p.takes_many()) {
        all.truncate(1);
    }
    open(app, all);
}

/// The outside viewer without one in the settings: the program of the type. False = there is none.
pub fn view(app: &mut App, path: &Path) -> bool {
    let known = Env::system().default_for(&mime_of(path), false).is_some();
    if known {
        open(app, vec![path.to_path_buf()]);
    }
    known
}

/// The programs offered for a file right in its menu.
pub fn offers(path: &Path, de: bool) -> Vec<Program> {
    let env = Env::system();
    let mut v = env.for_mime(&mime_of(path), &env.programs(de));
    v.truncate(4);
    v
}

/// The program's own menu for files, folders and the panel: the usual commands with the programs of the type and what
/// else people look for in such a menu.
pub fn context(app: &mut App, paths: Vec<PathBuf>) {
    enum Do {
        Run(Cmd),
        With(Box<Program>),
    }
    use crate::cmds::X;
    let de = app.de;
    let dir = paths.first().is_some_and(|p| p.is_dir());
    let mut items: Vec<(String, Do)> =
        crate::cmds::CONTEXT.iter().map(|c| (tr(de, c.0, c.1).to_string(), Do::Run(c.2))).collect();
    let with = |p: Program| (format!("{} {}", tr(de, "Öffnen mit", "Open with"), p.name), Do::With(Box::new(p)));
    let own = paths.first().map(|p| offers(p, de)).unwrap_or_default();
    items.splice(1..1, own.into_iter().map(with));
    let mut add = |de_en: (&str, &str), c: Cmd| items.push((tr(de, de_en.0, de_en.1).to_string(), Do::Run(c)));
    if dir {
        add(("In neuem Tab öffnen", "Open in new tab"), Cmd::X(X::Go(13)));
    }
    add(("Rechte und Besitzer...", "Rights and owner..."), Cmd::Attr);
    add(("Pfad kopieren", "Copy path"), Cmd::CopyPaths);
    add(("Terminal hier öffnen", "Open terminal here"), Cmd::Shell);
    let labels = items.iter().map(|i| i.0.clone()).collect();
    app.choose(tr(de, "Datei", "File"), labels, move |app, n| match items.into_iter().nth(n).map(|i| i.1) {
        Some(Do::Run(c)) => app.todo.push(c),
        Some(Do::With(p)) => {
            let at = paths[0].parent().unwrap_or(Path::new("/"));
            if let Err(e) = p.open(&paths, at) {
                app.error(e);
            }
        }
        None => {}
    });
}

/// "Open with": the programs for these files.
pub struct With {
    paths: Vec<PathBuf>,
    mime: String,
    kind: String,
    /// the programs made for the type come first, `fit` of them
    list: Vec<Program>,
    fit: usize,
    sel: Option<usize>,
    find: String,
    line: String,
    always: bool,
    /// Enter found no program for the type
    none: bool,
    /// the system's window that looks for a program file
    pick: Option<Picked>,
}

type Picked = std::sync::mpsc::Receiver<io::Result<Option<PathBuf>>>;

pub fn choose(app: &mut App, paths: Vec<PathBuf>, none: bool) {
    let Some(first) = paths.first() else { return };
    let (env, mime) = (Env::system(), mime_of(first));
    let all = env.programs(app.de);
    let mut list = env.for_mime(&mime, &all);
    let fit = list.len();
    let known: HashSet<String> = list.iter().map(|p| p.id.clone()).collect();
    list.extend(all.into_iter().filter(|p| !p.quiet && !known.contains(&p.id)));
    let kind = mime_name(&mime, app.de).unwrap_or_else(|| mime.clone());
    let (sel, find, line) = ((fit > 0).then_some(0), String::new(), String::new());
    app.tool(With { paths, mime, kind, list, fit, sel, find, line, always: false, none, pick: None });
}

impl With {
    fn list_ui(&mut self, ui: &mut egui::Ui, de: bool) -> bool {
        let mut open = false;
        more::sheet(ui, |ui| {
            egui::ScrollArea::vertical()
                .max_height(300.0)
                .auto_shrink([false, false])
                .show(ui, |ui| open = self.list_rows(ui, de))
        });
        open
    }

    /// The programs that fit the search; true when one was double-clicked.
    fn list_rows(&mut self, ui: &mut egui::Ui, de: bool) -> bool {
        let find = self.find.to_lowercase();
        let mut open = false;
        for (n, p) in self.list.iter().enumerate() {
            if !find.is_empty() && !p.name.to_lowercase().contains(&find) {
                continue;
            }
            self.group_head(ui, n, de);
            let first = n == 0 && self.fit > 0;
            let usual = if first { tr(de, "  (Standard)", "  (default)") } else { "" };
            let r = ui.selectable_label(self.sel == Some(n), format!("{}{usual}", p.name)).tip(&p.exec);
            if r.clicked() {
                self.sel = Some(n);
                self.line.clear();
            }
            open |= r.double_clicked();
        }
        open
    }

    /// The heading above row `n`, where a group begins.
    fn group_head(&self, ui: &mut egui::Ui, n: usize, de: bool) {
        if n == 0 && self.fit > 0 {
            ui.weak(tr(de, "Für diesen Dateityp", "For this file type"));
        } else if n == self.fit {
            ui.weak(tr(de, "Alle Programme", "All programs"));
        }
    }

    /// Takes over what the system's window found, or keeps looking while it is open.
    fn take_pick(&mut self, app: &mut App, ctx: &egui::Context) {
        if let Some(got) = self.pick.as_ref().and_then(|p| p.try_recv().ok()) {
            self.pick = None;
            match got {
                Ok(Some(p)) => self.line = p.text(),
                Ok(None) => {}
                Err(e) => app.error(e),
            }
        } else if self.pick.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    /// Starts what was chosen, and keeps it for the type when that is wanted.
    fn go(&self, de: bool) -> io::Result<()> {
        let env = Env::system();
        let line = self.line.trim();
        let p = match self.sel.and_then(|n| self.list.get(n)).filter(|_| line.is_empty()) {
            Some(p) => p.clone(),
            None => own_program(line, de)?,
        };
        if self.always {
            if !line.is_empty() {
                env.save_program(&p)?;
            }
            env.set_default(&self.mime, Some(&p.id))?;
        }
        p.open(&self.paths, self.paths[0].parent().unwrap_or(Path::new("/")))
    }
}

/// A path as one word of an Exec line.
fn quoted(path: &str) -> String {
    format!("\"{}\"", path.replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%"))
}

/// A typed command line as a program; its first word must be there.
pub fn own_program(line: &str, de: bool) -> io::Result<Program> {
    // the path of a program may have blanks and need no quotes then
    let exec = if Path::new(line).is_file() { quoted(line) } else { line.to_string() };
    let first = words(&exec).into_iter().next().unwrap_or_default();
    let Some(prog) = resolve(&first) else {
        let text = tr(de, "Das Programm gibt es nicht:", "There is no such program:");
        return Err(io::Error::new(io::ErrorKind::NotFound, format!("{text} {first}")));
    };
    let name = prog.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let safe: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let terminal = !lnx::graphical(&prog);
    Ok(Program { id: format!("twin-panel-{safe}.desktop"), name, exec, terminal, ..Default::default() })
}

impl form::Tool for With {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        let de = app.de;
        let title = match self.paths.as_slice() {
            [one] => one.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            many => format!("{} {}", many.len(), tr(de, "Dateien", "files")),
        };
        self.take_pick(app, ctx);
        let (mut ok, mut cancel) = (enter, false);
        let closed = form::window(ctx, "openwith", tr(de, "Öffnen mit", "Open with"), 440.0, |ui| {
            ui.label(format!("{title}  ({})", self.kind));
            if self.none {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    tr(
                        de,
                        "Für diesen Dateityp ist kein Programm eingerichtet. Bitte eines wählen:",
                        "No program is set up for this file type. Please choose one:",
                    ),
                );
            }
            let hint = tr(de, "Programm suchen", "Find a program");
            ui.add(egui::TextEdit::singleline(&mut self.find).hint_text(hint).desired_width(f32::INFINITY));
            ok |= self.list_ui(ui, de);
            ui.horizontal(|ui| {
                ui.label(tr(de, "Anderes Programm:", "Other program:"));
                ui.add(egui::TextEdit::singleline(&mut self.line).desired_width(200.0));
                if more::push_if(ui, self.pick.is_none(), tr(de, "Suchen...", "Browse...")) {
                    self.pick = Some(super::assoc::spawn_pick(tr(de, "Programm suchen", "Find a program")));
                }
            });
            let text = tr(de, "Diesen Dateityp immer damit öffnen", "Always open this file type with it");
            ui.checkbox(&mut self.always, text);
            more::buttons(ui, |ui| {
                let ready = self.sel.is_some() || !self.line.trim().is_empty();
                ok = (ok && ready) | more::push_if(ui, ready, "OK");
                cancel = more::push(ui, tr(de, "Abbrechen", "Cancel"));
            });
        });
        if closed || cancel {
            return false;
        }
        if !ok {
            return true;
        }
        // stays open when the program could not be started
        self.go(de).map_err(|e| app.error(e)).is_err()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env() -> (tempfile::TempDir, Env) {
        let t = tempfile::tempdir().unwrap();
        let (config, data) = (vec![t.path().join("config")], vec![t.path().join("own"), t.path().join("sys")]);
        std::fs::create_dir_all(data[1].join("applications/kde")).unwrap();
        std::fs::create_dir_all(data[1].join("mime")).unwrap();
        let entry = |name: &str, text: &str| {
            let text = format!("[Desktop Entry]\nType=Application\n{text}\n[Desktop Action x]\nExec=wrong\n");
            std::fs::write(data[1].join("applications").join(name), text).unwrap();
        };
        entry("edit.desktop", "Name=Edit\nName[de]=Bearbeiten\nExec=edit %U\nMimeType=text/plain;");
        entry("vim.desktop", "Name=Vim\nExec=vim %F\nTerminal=true\nMimeType=text/plain;");
        entry("kde/view.desktop", "Name=View\nExec=\"/opt/a b/view\" --title %c --file=%f\nMimeType=image/png;");
        entry("gone.desktop", "Name=Gone\nExec=gone\nHidden=true\nMimeType=image/png;");
        std::fs::write(data[1].join("mime/subclasses"), "application/x-shellscript text/plain\n").unwrap();
        (t, Env { config, data })
    }

    #[test]
    fn programs_of_a_type_and_the_lists_that_change_them() {
        let (_t, env) = env();
        let all = env.programs(true);
        let names: Vec<&str> = all.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Bearbeiten", "View", "Vim"]);
        let first = |m: &str| env.default_for(m, false).map(|p| p.id);
        // a script is text, a picture has its own program in a sub-folder, a video has none
        assert_eq!(first("application/x-shellscript").as_deref(), Some("edit.desktop"));
        assert_eq!(first("image/png").as_deref(), Some("kde-view.desktop"));
        assert_eq!(first("video/mp4"), None);
        env.set_default("text/plain", Some("vim.desktop")).unwrap();
        assert_eq!(first("text/x-python").as_deref(), Some("vim.desktop"));
        env.set_default("text/plain", None).unwrap();
        assert_eq!(first("text/plain").as_deref(), Some("edit.desktop"));
        env.set_default("text/plain", Some("vim.desktop")).unwrap();
        assert_eq!(first("text/plain").as_deref(), Some("vim.desktop"));
        // an entry of the user's own wins over the one of the system
        let sys = env.program("edit.desktop", false).unwrap();
        env.save_program(&Program { name: "Mine".into(), exec: "mine \"%f\"".into(), ..sys }).unwrap();
        let own = env.program("edit.desktop", true).unwrap();
        assert_eq!((own.name.as_str(), own.exec.as_str(), own.mimes.len()), ("Mine", "mine \"%f\"", 1));
        assert!(env.program("../x.desktop", false).is_none());
    }

    #[test]
    fn lists_keep_what_they_do_not_know() {
        let old = "# note\n[Default Applications]\nimage/png=a.desktop\ntext/plain=b.desktop\n\n[Other]\nx=1\n";
        let new = edit_list(old, "Default Applications", "text/plain", "c.desktop;");
        assert_eq!(new, "# note\n[Default Applications]\ntext/plain=c.desktop;\nimage/png=a.desktop\n\n[Other]\nx=1\n");
        assert_eq!(edit_list("", "A", "m", "v;"), "[A]\nm=v;\n");
        assert_eq!(edit_list("[A]\nm=v;\n", "A", "m", ""), "[A]\n");
    }

    #[test]
    fn a_shell_never_gets_a_name_it_would_run() {
        let p = |exec: &str| Program { name: "x".into(), exec: exec.into(), ..Default::default() };
        let (bad, good) = (PathBuf::from("/x/a$(touch y).png"), PathBuf::from("/x/Übung 1.png"));
        for exec in ["sh -c \"view %f\"", "env A=1 /bin/bash -c \"view '%u'\""] {
            assert!(p(exec).open(std::slice::from_ref(&bad), Path::new("/")).is_err());
            assert!(!p(exec).shell_reads(&good));
        }
        // a name that is a word of its own is never read by the shell
        assert!(!p("sh -c \"view \\\"$1\\\"\" x %f").shell_reads(&bad) && !p("view --file=%f").shell_reads(&bad));
    }

    #[test]
    fn exec_lines_never_split_a_file_name() {
        let (_t, env) = env();
        let f = [PathBuf::from("/x/a b;$(rm).png"), PathBuf::from("/x/ü.png")];
        let view = env.program("kde-view.desktop", false).unwrap().commands(&f);
        assert_eq!(view.len(), 2);
        assert_eq!(view[0], ["/opt/a b/view", "--title", "View", "--file=/x/a b;$(rm).png"]);
        let edit = env.program("edit.desktop", false).unwrap().commands(&f);
        assert_eq!(edit, [["edit", "file:///x/a%20b%3B%24%28rm%29.png", "file:///x/%C3%BC.png"]]);
        // no place for the file: it goes to the end
        let bare = Program { exec: "foo -n".into(), ..Default::default() };
        assert_eq!(bare.commands(&f[1..]), [["foo", "-n", "/x/ü.png"]]);
    }

    #[test]
    fn types_by_name_and_content() {
        let g = read_globs("50:application/gzip:*.gz\n50:application/x-tar-gz:*.tar.gz\n50:text/x-c++src:*.C:cs\n50:text/x-csrc:*.c\n50:text/x-makefile:makefile\n50:a/first:*.two\n50:a/second:*.two\n");
        let m = |n: &str| by_name(&g, n);
        assert_eq!(m("a.TAR.gz"), Some("application/x-tar-gz"));
        assert_eq!((m("a.C"), m("a.c")), (Some("text/x-c++src"), Some("text/x-csrc")));
        assert_eq!((m("Makefile"), m("a.nix")), (Some("text/x-makefile"), None));
        assert_eq!(m("x.two"), Some("a/first"));
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("README-no-ending");
        std::fs::write(&f, b"a\0b").unwrap();
        assert_eq!(mime_of(&f), "application/octet-stream");
        std::fs::write(&f, "text").unwrap();
        assert_eq!(mime_of(&f), "text/plain");
        assert_eq!(mime_of(t.path()), "inode/directory");
    }
}
