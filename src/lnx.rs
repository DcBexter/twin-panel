//! The Linux system layer for programs: terminals, starting programs on their own, and the user's folders.
//! The drives are in disks.rs, the installed programs in apps.rs.
#![cfg(all(unix, not(target_os = "macos")))]

use super::{apps, fsops};
use crate::raw::{self, At};
use std::cell::RefCell;
use std::ffi::{OsStr, OsString};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

/// Terminal programs, the desktop's own choice first, with the words that come before a command line.
const TERMINALS: [(&str, &[&str]); 21] = [
    ("xdg-terminal-exec", &[]),
    ("x-terminal-emulator", &["-e"]),
    ("gnome-terminal", &["--"]),
    ("ptyxis", &["--new-window", "--"]),
    ("kgx", &["--"]),
    ("konsole", &["-e"]),
    ("xfce4-terminal", &["-x"]),
    ("mate-terminal", &["-x"]),
    ("terminator", &["-x"]),
    ("tilix", &["-e"]),
    ("lxterminal", &["-e"]),
    ("qterminal", &["-e"]),
    ("deepin-terminal", &["-e"]),
    ("kitty", &[]),
    ("alacritty", &["-e"]),
    ("foot", &[]),
    ("ghostty", &["-e"]),
    ("wezterm", &["start", "--"]),
    ("urxvt", &["-e"]),
    ("st", &["-e"]),
    ("xterm", &["-e"]),
];

/// Programs that only hand something on to another window.
const HANDS_ON: [&str; 6] = ["xdg-open", "gio", "gtk-launch", "gapplication", "flatpak", "snap"];

thread_local! {
    /// The terminal of the settings; programs are only started from the thread of the window.
    static TERMINAL: RefCell<String> = const { RefCell::new(String::new()) };
}

#[cfg(test)]
thread_local! {
    /// What a test would have started.
    pub static STARTED: RefCell<Vec<Vec<String>>> = const { RefCell::new(Vec::new()) };
}

pub fn set_terminal(line: &str) {
    TERMINAL.with(|t| *t.borrow_mut() = line.trim().to_string());
}

/// The first program on PATH called `name`.
pub fn on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(name)).find(|f| executable(f))
}

fn executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// What a thread has to tell the person once the window looks: what went wrong with a program started before.
static LATE: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub fn tell(text: &str) {
    LATE.lock().unwrap_or_else(|e| e.into_inner()).push(text.to_string());
}

/// The oldest thing that was told and not shown yet.
pub fn told() -> Option<String> {
    let mut late = LATE.lock().unwrap_or_else(|e| e.into_inner());
    (!late.is_empty()).then(|| late.remove(0))
}

/// Starts a program that lives on without this one. Its end is waited for in a thread, so that no dead process stays.
pub fn start(c: &mut Command) -> io::Result<()> {
    start_then(c, |_| ())
}

/// The same; `then` gets the exit code in that thread.
pub fn start_then(c: &mut Command, then: impl FnOnce(Option<i32>) + Send + 'static) -> io::Result<()> {
    #[cfg(test)]
    {
        let words = std::iter::once(c.get_program()).chain(c.get_args());
        let words = words.map(|w| w.to_string_lossy().into_owned()).collect();
        STARTED.with(|s| s.borrow_mut().push(words));
        drop(then);
        Ok(())
    }
    #[cfg(not(test))]
    {
        use std::os::unix::process::CommandExt;
        let mut child = match c.process_group(0).stdin(std::process::Stdio::null()).spawn() {
            Ok(c) => c,
            Err(e) => {
                then(None);
                return Err(e);
            }
        };
        std::thread::spawn(move || then(child.wait().ok().and_then(|s| s.code())));
        Ok(())
    }
}

/// A terminal program as it was named, and the words that go before a command line.
fn terminal_of(line: &str) -> Option<(Vec<String>, &'static [&'static str])> {
    let words = apps::words(line);
    let first = words.first()?;
    apps::resolve(first)?;
    // whoever wrote words behind the program wrote all that is needed
    let before: &[&str] = if words.len() > 1 {
        &[]
    } else {
        let leaf = first.rsplit('/').next().unwrap_or(first);
        TERMINALS.iter().find(|t| t.0 == leaf).map_or(&["-e"], |t| t.1)
    };
    Some((words, before))
}

/// The terminal of the settings, else $TERMINAL, else the first one that is installed.
fn terminal() -> io::Result<(Vec<String>, &'static [&'static str])> {
    let own = TERMINAL.with(|t| t.borrow().clone());
    let var = std::env::var("TERMINAL").unwrap_or_default();
    let known = TERMINALS.iter().map(|t| t.0.to_string());
    [own, var].into_iter().chain(known).find_map(|l| terminal_of(&l)).ok_or_else(|| {
        let text = "Kein Terminal gefunden. Eines lässt sich in den Einstellungen unter \"Bearbeiten/Betrachten\" \
                    eintragen.\nNo terminal found. One can be set in the settings, page \"Edit/View\".";
        io::Error::new(io::ErrorKind::NotFound, text)
    })
}

/// The command that runs a program with its arguments in a terminal window.
pub fn in_terminal(argv: &[OsString]) -> io::Result<Command> {
    let (words, before) = terminal()?;
    let mut c = Command::new(&words[0]);
    c.args(&words[1..]).args(before).args(argv);
    Ok(c)
}

/// The command that runs a shell line in a terminal; a shell stays there afterwards, so that its output can be read.
pub fn terminal_keep(line: &str) -> io::Result<Command> {
    in_terminal(&["sh".into(), "-c".into(), raw::path(&format!("{line}\nexec \"${{SHELL:-sh}}\"")).into()])
}

/// A terminal window that opens in `dir`.
pub fn terminal_in(dir: &Path) -> io::Result<()> {
    let (words, _) = terminal()?;
    let mut c = Command::new(&words[0]);
    if words.len() > 1 {
        c.args(&words[1..]).arg(std::env::var_os("SHELL").unwrap_or("sh".into()));
    }
    start(c.current_dir(dir))
}

/// The first bytes of a file.
fn head(path: &Path, len: u64) -> Vec<u8> {
    let mut b = Vec::new();
    let _ = std::fs::File::open(path).and_then(|f| f.take(len).read_to_end(&mut b));
    b
}

/// A file that runs by itself. The permission alone says little: on a memory stick every file has it.
pub fn runnable(path: &Path) -> bool {
    let b = if executable(path) { head(path, 4) } else { vec![] };
    b.starts_with(b"\x7fELF") || b.starts_with(b"#!")
}

/// Whether a program opens a window of its own; all others need a terminal to be seen.
/// ponytail: looks for the names of the usual window libraries in the first 8 MB instead of reading the ELF tables
pub fn graphical(path: &Path) -> bool {
    let name = path.file_name().and_then(OsStr::to_str).unwrap_or_default();
    if HANDS_ON.contains(&name) || name.to_lowercase().ends_with(".appimage") {
        return true;
    }
    if let Some(window) = apps::window_program(name) {
        return window;
    }
    let b = head(path, 8 << 20);
    let libs = r"(?-u)lib(X11|xcb|wayland-client|gtk|gdk|Qt[56]|GL|EGL|SDL|vulkan|webkit2gtk)[-.\d]";
    b.starts_with(b"\x7fELF") && regex::bytes::Regex::new(libs).is_ok_and(|r| r.is_match(&b))
}

/// Runs the program under the cursor (Enter).
pub fn run_program(dir: &Path, path: &Path) -> io::Result<()> {
    if graphical(path) {
        return start(Command::new(path).current_dir(dir));
    }
    // the path is an argument of its own, never a part of the command text
    let keep = "\"$1\"\nexec \"${SHELL:-sh}\"";
    start(in_terminal(&["sh".into(), "-c".into(), keep.into(), "sh".into(), path.into()])?.current_dir(dir))
}

/// Runs a command line: a program with a window as it is, everything else in a terminal.
pub fn run_line(dir: &Path, line: &str) -> io::Result<()> {
    let first = apps::words(line).into_iter().find(|w| !w.contains('=')).unwrap_or_default();
    let prog = if first.contains('/') { Some(dir.at(&first)) } else { on_path(&first) };
    let mut plain = Command::new("sh");
    plain.arg("-c").arg(raw::path(line)).current_dir(dir);
    if prog.is_some_and(|p| graphical(&p)) {
        return start(&mut plain);
    }
    // without any terminal the line still does its work, only nothing of it is seen
    match terminal_keep(line) {
        Ok(mut c) => start(c.current_dir(dir)),
        Err(_) => start(&mut plain),
    }
}

/// One of the user's folders by its name in user-dirs.dirs ("DESKTOP"), which has it in the person's language.
pub fn user_dir(kind: &str) -> Option<PathBuf> {
    let home = fsops::home()?;
    let conf = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
    let text = std::fs::read_to_string(conf.unwrap_or_else(|| home.join(".config")).join("user-dirs.dirs")).ok()?;
    parse_user_dir(&text, kind, &home).filter(|p| p.is_dir())
}

fn parse_user_dir(text: &str, kind: &str, home: &Path) -> Option<PathBuf> {
    let key = format!("XDG_{kind}_DIR=\"");
    let v = text.lines().find_map(|l| l.trim().strip_prefix(&key)?.strip_suffix('"'))?;
    let p = v.strip_prefix("$HOME").map_or_else(|| v.into(), |rest| home.join(rest.trim_start_matches('/')));
    // the home folder itself says that there is no such folder
    (p.is_absolute() && p != home).then_some(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A folder with programs, the last one on a made-up terminal.
    fn programs(files: &[(&str, &[u8], u32)]) -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        for (name, text, mode) in files {
            let f = t.path().join(name);
            std::fs::write(&f, text).unwrap();
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(*mode)).unwrap();
        }
        t
    }

    fn started() -> Vec<Vec<String>> {
        STARTED.with(|s| std::mem::take(&mut *s.borrow_mut()))
    }

    #[test]
    fn programs_run_in_a_terminal_or_on_their_own() {
        let t = programs(&[
            ("a b;$(x).sh", b"#!/bin/sh\n", 0o755),
            ("window", b"\x7fELF..libgtk-3.so.0", 0o755),
            ("tool", b"\x7fELF..libc.so.6", 0o755),
            ("photo.jpg", b"\xff\xd8\xff", 0o755),
            ("note.sh", b"#!/bin/sh\n", 0o644),
            ("konsole", b"", 0o755),
        ]);
        let p = |n: &str| t.path().join(n);
        let (dir, term) = (t.path(), p("konsole").display().to_string());
        assert!(runnable(&p("a b;$(x).sh")) && runnable(&p("tool")));
        // a picture on a stick is "executable" too, and a script without the permission is a text
        assert!(!runnable(&p("photo.jpg")) && !runnable(&p("note.sh")));
        assert!(graphical(&p("window")) && !graphical(&p("tool")));
        set_terminal(&term);
        run_program(dir, &p("window")).unwrap();
        run_program(dir, &p("a b;$(x).sh")).unwrap();
        let s = started();
        assert_eq!(s[0], [p("window").display().to_string()]);
        assert_eq!(s[1][..4], [term.as_str(), "-e", "sh", "-c"]);
        // the name is an argument, not a part of the line
        assert_eq!(s[1].last().unwrap(), &p("a b;$(x).sh").display().to_string());
        assert!(!s[1][4].contains("$(x)"));
        run_line(dir, "./window --x").unwrap();
        run_line(dir, "A=1 ./tool --x").unwrap();
        let s = started();
        assert_eq!(s[0], ["sh", "-c", "./window --x"]);
        assert!(s[1][0] == term && s[1][4].starts_with("A=1 ./tool --x\n"));
        // words of the person's own stand as they are
        set_terminal(&format!("\"{term}\" --hold -x"));
        assert_eq!(in_terminal(&["vi".into()]).unwrap().get_args().collect::<Vec<_>>(), ["--hold", "-x", "vi"]);
        set_terminal("");
    }

    #[test]
    fn desktop_folder_has_its_local_name() {
        let text = "# x\nXDG_DESKTOP_DIR=\"$HOME/Schreibtisch\"\nXDG_MUSIC_DIR=\"$HOME/\"\nXDG_VIDEOS_DIR=\"/v\"\n";
        let get = |k: &str| parse_user_dir(text, k, Path::new("/home/me"));
        assert_eq!(get("DESKTOP"), Some("/home/me/Schreibtisch".into()));
        assert_eq!((get("VIDEOS"), get("MUSIC"), get("PICTURES")), (Some("/v".into()), None, None));
    }
}
