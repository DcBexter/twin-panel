//! Arguments the program takes when it starts: what the panels show, how, in which copy, and other settings files.
//! The switches are those people know from Total Commander, with `/` or `--` in front, in any letter case.
//! A copy that runs already gets them over a small file beside the settings, see `only_copy`.
use super::{cmds, cmpdlg, conf_path, egui, folder, syncdlg, viewer, App, Cmd, Dlg, Path, PathBuf};
use crate::raw::{self, At, Raw};
use std::fs;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// The settings file named by `/I=` and the one for connections named by `/F=`; set once at the start.
pub static SETTINGS: OnceLock<PathBuf> = OnceLock::new();
pub static SERVERS: OnceLock<PathBuf> = OnceLock::new();

/// What other copies asked this one to do.
static MAIL: Mutex<Vec<Start>> = Mutex::new(Vec::new());

#[derive(Debug, Default, PartialEq)]
pub struct Start {
    /// what the left and the right panel show: a folder, archive, file, tab file, address or `FTPOPEN:name`
    pub to: [Option<String>; 2],
    /// `/S`: they are for the source and the target instead
    pub by_focus: bool,
    /// `/P=`: the panel that is active then
    pub active: Option<usize>,
    /// `/P` alone: the parent folder opens, the cursor on the last part
    pub parent: bool,
    /// `/A`: an archive is a file like any other
    pub closed: bool,
    /// `/T` in new tabs, `/B` in tabs behind the open one
    pub tab: Option<bool>,
    /// `/N`: a new window even when the settings want only one
    pub new_copy: bool,
    /// `/O`: a copy that runs already takes the folders; false = and without one nothing starts
    pub old_copy: Option<bool>,
    pub settings: Option<PathBuf>,
    pub servers: Option<PathBuf>,
    /// `/M=`: 0 light, 1 as the system, 2 dark
    pub dark: Option<u8>,
    /// `/D=`: seconds to wait first
    pub wait: u64,
    /// `/S=L:T3`, `C`, `F`, `S`: one window alone, and what stands behind the letter
    pub alone: Option<(char, String)>,
}

/// The program's own switches with a value in the next argument: their value is not a folder.
const OWN: [&str; 5] = ["--search", "--screenshot", "--settings", "--set", "--run"];

/// The value of one of the program's own switches.
pub fn value<'a>(args: &'a [String], switch: &str) -> Option<&'a String> {
    args.iter().position(|a| a == switch).and_then(|i| args.get(i + 1))
}

/// What the arguments ask for, from the folder `cwd`. Arguments the program does not know are skipped.
pub fn parse(args: &[String], cwd: &Path) -> Start {
    let mut s = Start::default();
    let mut skip = false;
    for a in args.iter().skip(1) {
        if std::mem::take(&mut skip) {
            continue;
        }
        if OWN.contains(&a.as_str()) {
            skip = true;
            continue;
        }
        // "/x" is a switch only when it is one: "/home/me" is a folder
        let switch = a.strip_prefix("--").or_else(|| a.strip_prefix('/')).is_some_and(|x| s.switch(x, cwd));
        if !switch && !a.starts_with("--") {
            if let Some(free) = s.to.iter_mut().find(|t| t.is_none()) {
                *free = Some(whole(a, cwd));
            }
        }
    }
    s
}

/// A path from the folder the program was started in; addresses and names of connections stay as they are.
fn whole(v: &str, cwd: &Path) -> String {
    let v = v.trim().trim_matches('"');
    if let Some(list) = v.get(..9).filter(|p| p.eq_ignore_ascii_case("LOADLIST:")) {
        return format!("{list}{}", cwd.at(&v[9..]).text());
    }
    // what the desktop hands over
    if let Some(p) = super::clip::from_uri(v) {
        return p.components().collect::<PathBuf>().text();
    }
    let named = v.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("FTPOPEN:"));
    if v.is_empty() || named || v.contains("://") {
        return v.to_string();
    }
    cwd.at(v).text()
}

/// A settings file: from the folder of the start, and a bare name that is not there beside the usual settings.
fn conf_file(v: &str, cwd: &Path) -> PathBuf {
    let v = v.trim().trim_matches('"');
    let p = cwd.at(v);
    match folder::beside(v) {
        Some(b) if !p.exists() && !v.contains(['/', '\\']) => b,
        _ => p,
    }
}

impl Start {
    /// Takes one switch, without what stands in front of it. False: it is none.
    fn switch(&mut self, x: &str, cwd: &Path) -> bool {
        let (k, v) = x.split_once('=').map_or((x, None), |(k, v)| (k, Some(v)));
        let up = k.to_ascii_uppercase();
        match (up.as_str(), v) {
            ("L", Some(v)) => self.to[0] = Some(whole(v, cwd)),
            ("R", Some(v)) => self.to[1] = Some(whole(v, cwd)),
            ("I", Some(v)) => self.settings = Some(conf_file(v, cwd)),
            ("F", Some(v)) => self.servers = Some(conf_file(v, cwd)),
            ("P", Some(v)) => self.active = Some(usize::from(v.eq_ignore_ascii_case("R"))),
            ("M", Some(v)) => self.dark = v.parse().ok().filter(|m| *m < 3),
            ("D", Some(v)) => self.wait = v.parse().unwrap_or(0).min(600),
            ("S", Some(v)) => {
                let kind = v.chars().next().map(|c| c.to_ascii_uppercase()).filter(|c| "LCFS".contains(*c));
                self.alone = kind.map(|c| (c, v[1..].trim_start_matches(':').to_string()));
            }
            ("P", None) => self.parent = true,
            ("A", None) => self.closed = true,
            ("N", None) => self.new_copy = true,
            ("S", None) => self.by_focus = true,
            ("T", None) => self.tab = Some(true),
            ("B", None) => self.tab = Some(false),
            // a number says how the settings would put it; only 0 differs: no new copy at all
            (o, None) if o.strip_prefix('O').is_some_and(|n| n.is_empty() || n == "-" || n.parse::<i32>().is_ok()) => {
                self.old_copy = Some(o != "O0");
            }
            _ => return false,
        }
        true
    }
}

/// Answers `--help` and `--version`: where the program was called from, or in a window when it was started from a
/// shortcut. False = neither is among the arguments.
pub fn answered(args: &[String]) -> bool {
    let de = !conf_path().is_some_and(|p| folder::peek(&p).lines().any(|l| l == "lang=en"));
    let Some(text) = answer(args, de) else { return false };
    if !print(&text, false) {
        #[cfg(windows)]
        super::sys::message("Twin Panel", &text, false);
    }
    true
}

/// What `--help` or `--version` asks for; None = neither is among the arguments.
fn answer(args: &[String], de: bool) -> Option<String> {
    let asked = |a: &str| args.iter().skip(1).any(|x| x == a);
    let version = concat!("Twin Panel ", env!("CARGO_PKG_VERSION"));
    if asked("--help") || asked("-h") || (cfg!(windows) && asked("/?")) {
        let all = if de { super::CMDS_DE } else { super::CMDS_EN };
        // the last part of the help on the commands, without its heading
        let start = all.find("\ntwin-panel ").map_or("", |at| &all[at..]);
        return Some(format!("{version}\n{}", start.trim_end()));
    }
    asked("--version").then(|| version.to_string())
}

/// Writes a text to where the program was called from: its output or, on Windows, the console of the caller, which a
/// program with a window has to ask for. False = there is nobody to read it.
pub fn print(text: &str, error: bool) -> bool {
    use std::io::Write;
    #[cfg(windows)]
    if !piped(error) {
        return console(text);
    }
    match error {
        true => writeln!(std::io::stderr(), "{text}").is_ok(),
        false => writeln!(std::io::stdout(), "{text}").is_ok(),
    }
}

/// The output goes to a file or another program.
#[cfg(windows)]
fn piped(error: bool) -> bool {
    use std::os::windows::io::AsRawHandle;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetFileType(file: *mut std::ffi::c_void) -> u32;
    }
    const DISK: u32 = 1;
    const PIPE: u32 = 3;
    let to = if error { std::io::stderr().as_raw_handle() } else { std::io::stdout().as_raw_handle() };
    // SAFETY: only asks what kind of handle this is; none at all is "unknown"
    matches!(unsafe { GetFileType(to) }, DISK | PIPE)
}

#[cfg(windows)]
fn console(text: &str) -> bool {
    use std::os::windows::io::AsRawHandle;
    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(process: u32) -> i32;
        fn WriteConsoleW(
            to: *mut std::ffi::c_void,
            text: *const u16,
            len: u32,
            done: *mut u32,
            none: *mut std::ffi::c_void,
        ) -> i32;
    }
    const PARENT: u32 = u32::MAX;
    // SAFETY: takes a number only. It fails where the caller has no console: then the next line fails, too
    unsafe { AttachConsole(PARENT) };
    let Ok(out) = std::fs::File::options().read(true).write(true).open("CONOUT$") else { return false };
    // the prompt of the shell stands there already
    let text: Vec<u16> = format!("\n{text}\n").replace('\n', "\r\n").encode_utf16().collect();
    let mut done = 0;
    // SAFETY: the text lives through the call and its length is right
    unsafe {
        WriteConsoleW(out.as_raw_handle(), text.as_ptr(), text.len() as u32, &mut done, std::ptr::null_mut()) != 0
    }
}

/// Shows what the arguments ask for.
pub fn apply(app: &mut App, s: &Start) {
    if let Some(m) = s.dark {
        app.set.set("farben.dunkel", ["0", "2", "1"][m as usize]);
        app.opts_changed();
    }
    let first = if s.by_focus { app.active } else { 0 };
    if s.alone.as_ref().is_some_and(|(k, _)| "LC".contains(*k)) {
        // these are files, not places for the panels
        return alone(app, s);
    }
    for (k, to) in s.to.iter().enumerate() {
        if let Some(to) = to {
            show(app, s, (first + k) % 2, to);
        }
    }
    if let Some(a) = s.active {
        app.active = a;
    }
    alone(app, s);
}

/// One panel shows `to`.
fn show(app: &mut App, s: &Start, i: usize, to: &str) {
    let path = &raw::path(to);
    let starts = |p: &str| to.get(..p.len()).is_some_and(|t| t.eq_ignore_ascii_case(p));
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("tab")) && path.is_file() {
        if let Err(e) = app.tabs_open(path, i, false) {
            app.error(e);
        }
        return;
    }
    if let Some(front) = s.tab {
        if !new_tab(app, i, path, front) {
            return;
        }
    }
    let after = |n: usize| to.get(n..).unwrap_or_default().to_string();
    if starts("FTPOPEN:") {
        app.on_side(i, |app| app.ftp_open_named(&after(8)));
    } else if starts("LOADLIST:") {
        app.on_side(i, |app| app.command(&format!("LOADLIST0 {}", after(9))));
    } else {
        show_path(app, s, i, to);
    }
}

/// A new tab for `path`. False: it stays behind, so there is nothing more to show.
fn new_tab(app: &mut App, i: usize, path: &Path, front: bool) -> bool {
    let p = app.tab_for(i, if path.is_dir() { path.into() } else { app.panels[i].dir.clone() });
    app.tab_add(i, p, front || !path.is_dir());
    front || !path.is_dir()
}

/// Panel `i` goes to the path `to`, or to its folder with the cursor on it.
fn show_path(app: &mut App, s: &Start, i: usize, to: &str) {
    let path = raw::path(to);
    let up = path.parent().filter(|_| s.parent || (s.closed && path.is_file()));
    match (up, path.file_name()) {
        (Some(up), Some(name)) => app.goto(i, up.into(), None, Some(&name.text())),
        _ => app.open_place(i, to),
    }
}

/// One window in front from the start; the program ends when a viewer or comparison is closed.
fn alone(app: &mut App, s: &Start) {
    let Some((kind, how)) = &s.alone else { return };
    let file = |k: usize| s.to[k].clone().map(PathBuf::from);
    match kind {
        'L' => {
            let Some(p) = file(0) else { return };
            let how = super::params::switches(&format!("/{}", how.to_uppercase()), viewer::PRESET);
            app.view_file(p, &how.unwrap_or_default());
            app.x.alone = true;
        }
        'C' => {
            if let (Some(l), Some(r)) = (file(0), file(1)) {
                cmpdlg::start_with(app, l, r);
                app.x.alone = true;
            }
        }
        'S' => syncdlg::open(app, how),
        _ => match how.find(['L', 'l']) {
            Some(n) => {
                app.command(&format!("LOADSEARCH {}", &how[n + 1..]));
            }
            None => app.todo.push(Cmd::Search),
        },
    }
}

/// Where a copy leaves its arguments for the one that runs: beside the settings, where only this user writes.
fn letter() -> Option<PathBuf> {
    conf_path().map(|p| p.with_extension("open"))
}

/// Whether this start ends here: another copy runs (`other`) and takes the arguments, when they or the settings want
/// that, or this copy is the `first` one and "only a copy that runs already" was asked for.
pub fn left_to_other(args: &[String], cwd: &Path, s: &Start, conf: &str, (first, other): (bool, bool)) -> bool {
    if other && (s.old_copy.is_some() || conf.lines().any(|l| l == "set.operation.nur_1_kopie=1")) {
        send(args, cwd);
        #[cfg(any(windows, target_os = "macos"))]
        show_other();
        return true;
    }
    first && s.old_copy == Some(false)
}

/// Hands the arguments to the copy that runs.
fn send(args: &[String], cwd: &Path) {
    let Some(file) = letter() else { return };
    let taken = || {
        (0..20).any(|n| {
            std::thread::sleep(Duration::from_millis(if n > 0 { 100 } else { 0 }));
            !file.exists()
        })
    };
    // the one before is still to be read
    taken();
    let text: Vec<String> = std::iter::once(cwd.text()).chain(args.iter().cloned()).collect();
    // a copy with other settings, or an older version, does not look here: nothing is left for later then
    if cmds::replace_file(&file, text.join("\0").as_bytes()).is_err() || !taken() {
        let _ = std::fs::remove_file(&file);
    }
}

/// Waits beside the window for what other copies send. `first`: this copy has the lock of the first one already; after
/// an update it takes it once the version before is gone.
/// ponytail: looks for the file three times a second; a socket or pipe would need code of its own per system
pub fn listen(ctx: egui::Context, first: bool) {
    let Some(file) = letter() else { return };
    std::thread::spawn(move || {
        let mut lock = None;
        for _ in 0..if first { 0 } else { 60 } {
            lock = only_copy().ok();
            if lock.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        if !first && lock.is_none() {
            return;
        }
        // left by a copy that ended before it was read
        let _ = std::fs::remove_file(&file);
        read_letters(&ctx, &file);
    });
}

/// Takes in what arrives in `file`, for as long as the program runs.
fn read_letters(ctx: &egui::Context, file: &Path) -> ! {
    loop {
        std::thread::sleep(Duration::from_millis(350));
        let Ok(text) = std::fs::read_to_string(file) else { continue };
        let _ = std::fs::remove_file(file);
        let parts: Vec<String> = text.split('\0').map(String::from).collect();
        let s = parse(&parts[1..], &raw::path(&parts[0]));
        if let Ok(mut mail) = MAIL.lock() {
            mail.push(s);
        }
        ctx.request_repaint();
    }
}

/// Once a frame: what other copies sent is shown and the window comes to the front; and a program that was started for
/// one window alone ends with it.
pub fn frame(app: &mut App, ctx: &egui::Context) {
    // an open window keeps the panels until it is closed
    let free = matches!(app.dlg, Dlg::None) && app.shot.is_none();
    let mail = MAIL.lock().ok().filter(|_| free).map(|mut m| std::mem::take(&mut *m)).unwrap_or_default();
    for s in mail {
        apply(app, &s);
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }
    if app.x.alone && matches!(app.dlg, Dlg::None) && app.busy.is_none() && app.todo.is_empty() {
        app.x.alone = false;
        app.todo.push(Cmd::Exit);
    }
}

/// Takes the "one running copy" lock. `Err(true)`: another copy holds it; `Err(false)`: there is no lock
/// to take here, which stands in nobody's way. The file must stay open.
pub fn only_copy() -> Result<fs::File, bool> {
    let f = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(std::env::temp_dir().join("twinpanel.lock"))
        .map_err(|_| false)?;
    match f.try_lock() {
        Ok(()) => Ok(f),
        Err(e) => Err(matches!(e, fs::TryLockError::WouldBlock)),
    }
}

/// Brings the window of the copy that is already running to the front.
#[cfg(any(windows, target_os = "macos"))]
fn show_other() {
    // ponytail: Windows only; on macOS the second copy just ends
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        extern "system" {
            fn FindWindowW(class: *const u16, title: *const u16) -> isize;
            fn IsIconic(w: isize) -> i32;
            fn ShowWindow(w: isize, how: i32) -> i32;
            fn SetForegroundWindow(w: isize) -> i32;
        }
        let title: Vec<u16> = "Twin Panel\0".encode_utf16().collect();
        // SAFETY: the title ends with 0; a window closed in between makes the calls after it fail, no more
        unsafe {
            let w = FindWindowW(std::ptr::null(), title.as_ptr());
            if w != 0 {
                if IsIconic(w) != 0 {
                    ShowWindow(w, 9);
                }
                SetForegroundWindow(w);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_and_version_are_answered_and_nothing_else() {
        let ask = |a: &str, de| answer(&["twin-panel".into(), a.into()], de);
        for de in [true, false] {
            let help = ask("--help", de).unwrap();
            for part in ["Twin Panel ", "\ntwin-panel ", "/L=", "/M=0", "--version"] {
                assert!(help.contains(part), "{part}");
            }
            assert!(!help.contains("cm_"), "only what belongs to the start");
            assert_eq!(ask("-h", de), Some(help));
        }
        assert_eq!(ask("/?", true).is_some(), cfg!(windows));
        assert_eq!(ask("--version", true).unwrap().lines().count(), 1);
        for a in ["--L=x", "/S", "folder", "--quatsch"] {
            assert_eq!(ask(a, true), None);
        }
    }

    #[test]
    fn switches_and_folders_are_read_and_the_programs_own_values_are_not_folders() {
        let root = std::env::temp_dir();
        let p = |v: &[&str]| {
            let v: Vec<String> = std::iter::once("twin-panel").chain(v.iter().copied()).map(String::from).collect();
            parse(&v, &root)
        };
        let at = |n: &str| Some(root.join(n).display().to_string());
        let s = p(&["/L=a b", "--R=\"c\"", "/N", "/I=sub/other.conf", "--search", "."]);
        assert_eq!((s.to, s.new_copy), ([at("a b"), at("c")], true));
        assert_eq!(s.settings, Some(root.join("sub/other.conf")));
        // "." is the value of --search, not a folder for the left panel
        assert_eq!(p(&["--search", "."]).to, [None, None]);
        assert_eq!(p(&["x", "y", "z"]).to, [at("x"), at("y")], "plain folders: left, then right");
        let s = p(&["/o", "/S", "/t", "/P=r", "FTPOPEN:Mein Server", "ftp://h/x"]);
        assert_eq!((s.old_copy, s.by_focus, s.tab, s.active), (Some(true), true, Some(true), Some(1)));
        assert_eq!(s.to, [Some("FTPOPEN:Mein Server".into()), Some("ftp://h/x".into())]);
        assert_eq!((p(&["/O0"]).old_copy, p(&["/O-1"]).old_copy), (Some(false), Some(true)));
        assert_eq!(p(&["/S=L:AT3", "f"]).alone, Some(('L', "AT3".into())));
        let file = root.join("a b.txt").display().to_string();
        let uri = format!("file:///{}", file.trim_start_matches('/').replace('\\', "/").replace(' ', "%20"));
        assert_eq!(p(&[&uri]).to[0], Some(file), "the address of a file");
        assert!(p(&["/home/me"]).to[0].is_some() && p(&["/p", "d"]).parent);
    }
}
