//! Starting a line of the command line, a button or a favourite; a leading `*` starts it as administrator.
use super::{address, App};
use std::io;
use std::path::Path;

use super::fsops;

/// Starts `line` in `dir`. A line with a leading `*` runs with administrator rights where the system can do that.
pub fn start(dir: &Path, line: &str, de: bool) -> io::Result<()> {
    match line.trim_start().strip_prefix('*') {
        None => fsops::run_cmd(dir, line),
        Some(rest) => elevated(dir, rest.trim(), de),
    }
}

/// Splits a line into the program and its arguments; quotes keep a program path with blanks together.
#[cfg(any(windows, test))]
fn split(line: &str) -> (&str, &str) {
    if let Some(rest) = line.strip_prefix('"') {
        if let Some(i) = rest.find('"') {
            return (&rest[..i], rest[i + 1..].trim());
        }
    }
    line.split_once(' ').map_or((line, ""), |(p, a)| (p, a.trim()))
}

/// Asks the system to start the program with the "runas" verb: it shows its own consent window.
#[cfg(windows)]
fn elevated(dir: &Path, line: &str, _de: bool) -> io::Result<()> {
    use crate::sys::{wide, ShellExecuteW};
    let (prog, args) = split(line);
    let (verb, file, params, at) = (wide("runas"), wide(prog), wide(args), wide(dir));
    // SAFETY: all strings end with 0 and live through the call; the program is named, never run through a shell
    let r = unsafe { ShellExecuteW(0, verb.as_ptr(), file.as_ptr(), params.as_ptr(), at.as_ptr(), 1) };
    if r > 32 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn elevated(dir: &Path, line: &str, de: bool) -> io::Result<()> {
    linux::elevated(dir, line, de)
}

/// `pkexec` asks for the administrator's password in the window of the desktop and starts the program with the words
/// given. No shell reads them, and only what a window needs of this session goes along.
#[cfg(all(unix, not(target_os = "macos")))]
pub mod linux {
    use super::super::{address, admin, apps, fsops, lnx, rights, tr};
    use std::ffi::{OsStr, OsString};
    use std::io;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{ConnectionExt, Family, HostMode};

    pub fn elevated(dir: &Path, line: &str, de: bool) -> io::Result<()> {
        // SAFETY: the call takes nothing and cannot fail
        if !cfg!(test) && unsafe { libc::geteuid() } == 0 {
            return fsops::run_cmd(dir, line);
        }
        let words: Vec<OsString> = apps::words(line).iter().map(|w| crate::raw::path(w).into()).collect();
        let Some(first) = words.first() else { return Ok(()) };
        start(dir, &find(dir, first, de)?, &words[1..], None, de)
    }

    /// The program a word names: a path, or a name on PATH.
    fn find(dir: &Path, word: &OsStr, de: bool) -> io::Result<PathBuf> {
        let prog = match word.to_str() {
            Some(name) if !name.contains('/') => lnx::on_path(name).unwrap_or_default(),
            Some(path) => address::typed_path(dir, path),
            None => dir.join(word),
        };
        if prog.is_file() {
            return Ok(prog);
        }
        let text = tr(de, "Das Programm gibt es nicht:", "There is no such program:");
        Err(io::Error::new(io::ErrorKind::NotFound, format!("{text} {}", word.to_string_lossy())))
    }

    /// The accounts of people on this computer, and root.
    /// ponytail: accounts of a directory service are not listed, they can be typed all the same
    pub fn people() -> Vec<String> {
        people_of(&std::fs::read_to_string("/etc/passwd").unwrap_or_default())
    }

    fn people_of(passwd: &str) -> Vec<String> {
        let person = |l: &str| {
            let f: Vec<&str> = l.split(':').collect();
            let id: u32 = f.get(2)?.parse().ok()?;
            let logs_in = f.get(6).is_some_and(|s| !s.ends_with("nologin") && !s.ends_with("false"));
            (logs_in && (id == 0 || (1000..65534).contains(&id))).then(|| f[0].to_string())
        };
        passwd.lines().filter_map(person).collect()
    }

    /// Opens a file as `user`: a program runs, any other file goes to the program of its type.
    pub fn open_as(path: &Path, user: &str, de: bool) -> io::Result<()> {
        if user.is_empty() || user.starts_with('-') || rights::user(user).is_none() {
            let text = tr(de, "Diesen Benutzer gibt es nicht:", "There is no such user:");
            return Err(io::Error::new(io::ErrorKind::NotFound, format!("{text} {user}")));
        }
        let dir = path.parent().unwrap_or(Path::new("/"));
        if lnx::runnable(path) {
            return start(dir, path, &[], Some(user), de);
        }
        let prog = apps::Env::system().default_for(&apps::mime_of(path), de).ok_or_else(|| {
            let text = "Für diesen Dateityp ist kein Programm eingerichtet.";
            io::Error::other(tr(de, text, "No program is set up for this file type."))
        })?;
        for c in prog.commands(&[path.into()]) {
            start(dir, &find(dir, &c[0], de)?, &c[1..], Some(user), de)?;
        }
        Ok(())
    }

    /// Starts a program as the administrator or as `user`; one without a window of its own runs in a terminal.
    fn start(dir: &Path, prog: &Path, args: &[OsString], user: Option<&str>, de: bool) -> io::Result<()> {
        let fail = |de_en: (&str, &str)| Err(io::Error::other(tr(de, de_en.0, de_en.1).to_string()));
        if !admin::possible() {
            return fail((
                "Dafür braucht es das Programm pkexec (Paket polkit oder pkexec).",
                "This needs the program pkexec (package polkit or pkexec).",
            ));
        }
        // `env` would take such a path for a variable, and run the next word instead
        if prog.as_os_str().as_encoded_bytes().contains(&b'=') {
            return fail((
                "Der Pfad des Programms enthält ein \"=\"; so lässt es sich nicht mit anderen Rechten starten.",
                "The program's path has a \"=\" in it; it cannot be started with other rights that way.",
            ));
        }
        let window = lnx::graphical(prog);
        let session = if window { session(user.is_some()) } else { vec![] };
        if window && session.is_empty() {
            return fail((
                "Ein Fenster eines anderen Benutzers braucht X11 oder XWayland.",
                "A window of another user needs X11 or XWayland.",
            ));
        }
        let argv = pkexec(dir, prog, args, user, session);
        if !window {
            // a fixed line; the words are its arguments. The shell that stays is the person's own again
            let keep = "\"$@\"\nexec \"${SHELL:-sh}\"";
            let mut all: Vec<OsString> = ["sh", "-c", keep, "sh"].map(Into::into).into();
            all.extend(argv);
            return lnx::start(lnx::in_terminal(&all)?.current_dir(dir));
        }
        let guest = user.and_then(let_in);
        let other = user.is_some();
        lnx::start_then(Command::new(&argv[0]).args(&argv[1..]).current_dir(dir), move |code| {
            if let Some(take_back) = guest {
                take_back();
            }
            // pkexec: 126 = the person said no, 127 = not allowed or nobody could be asked; env: 125 = no way there
            if matches!(code, Some(125 | 127)) || (other && code == Some(126)) {
                lnx::tell(tr(
                    de,
                    "Das Programm wurde nicht gestartet: nicht erlaubt, kein Anmeldefenster (Polkit-Agent) vorhanden, \
                     oder der andere Benutzer kommt nicht an Datei oder Ordner.",
                    "The program was not started: not allowed, no login window (polkit agent) there, or the other user \
                     cannot reach the file or folder.",
                ));
            }
        })
    }

    /// The whole command. `env` goes back to the folder, which pkexec leaves: names in the arguments would mean other
    /// files. (Its own switch for that is missing in Ubuntu 22.04.) The login window names `env` for this reason.
    fn pkexec(dir: &Path, prog: &Path, args: &[OsString], user: Option<&str>, session: Vec<OsString>) -> Vec<OsString> {
        let mut out: Vec<OsString> = vec!["pkexec".into()];
        if let Some(u) = user {
            out.extend(["--user".into(), u.into()]);
        }
        let mut to = OsString::from("--chdir=");
        to.push(dir);
        out.extend(["/usr/bin/env".into(), to]);
        out.extend(session);
        out.push(prog.into());
        out.extend_from_slice(args);
        out
    }

    /// What a window needs of this session: the display. The administrator may read the key to it; another user gets no
    /// key and no Wayland display, whose door is closed to him, but the X server lets him in while the program runs.
    /// The runtime folder stays out: files of the administrator in it break other programs of the person.
    fn session(guest: bool) -> Vec<OsString> {
        let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty());
        let runtime = var("XDG_RUNTIME_DIR").unwrap_or_default();
        // as a whole path it needs no runtime folder
        let wayland = var("WAYLAND_DISPLAY").map(|w| Path::new(&runtime).join(w)).filter(|w| w.is_absolute() && !guest);
        let own = |k: &str, v: OsString| {
            let mut kv = OsString::from(format!("{k}="));
            kv.push(v);
            kv
        };
        [
            var("DISPLAY").map(|v| own("DISPLAY", v)),
            var("XAUTHORITY").filter(|_| !guest).map(|v| own("XAUTHORITY", v)),
            wayland.map(|v| own("WAYLAND_DISPLAY", v.into())),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// Lets a user of this computer open windows on the X server; what comes back ends that again. None = he may already.
    fn let_in(user: &str) -> Option<impl FnOnce() + Send> {
        let who = [b"localuser\0", user.as_bytes()].concat();
        let set = move |mode| -> Option<bool> {
            let c = x11rb::connect(None).ok()?.0;
            let known = c.list_hosts().ok()?.reply().ok()?.hosts;
            if mode == HostMode::INSERT && known.iter().any(|h| h.address == who) {
                return None;
            }
            c.change_hosts(mode, Family::SERVER_INTERPRETED, &who).ok()?.check().ok()?;
            c.flush().ok().map(|()| true)
        };
        // tests keep away from the display
        if cfg!(test) && std::env::var_os("TWIN_PANEL_X11").is_none() {
            return None;
        }
        set(HostMode::INSERT)?;
        Some(move || {
            set(HostMode::DELETE);
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn accounts_of_people() {
            let text = "root:x:0:0::/root:/bin/bash\nwww:x:33:33::/:/usr/sbin/nologin\nanna:x:1000:1000:A:/home/anna:/bin/sh\nnobody:x:65534:1::/:/bin/sh\nbroken\n";
            assert_eq!(people_of(text), ["root", "anna"]);
        }

        #[test]
        fn the_words_reach_pkexec_one_by_one() {
            let args = ["a b;$(x)".into(), "-x".into()];
            let w = pkexec(Path::new("/d e"), Path::new("/usr/bin/cp"), &args, Some("anna"), vec!["DISPLAY=:0".into()]);
            let want = ["pkexec", "--user", "anna", "/usr/bin/env", "--chdir=/d e", "DISPLAY=:0", "/usr/bin/cp"];
            assert_eq!(w[..7], want.map(OsStr::new));
            assert_eq!(w[7..], args);
        }

        /// By hand on a display of its own: TWIN_PANEL_X11=1 xvfb-run cargo test another_user_is_let_in -- --ignored
        #[test]
        #[ignore = "needs an X server"]
        fn another_user_is_let_in_and_out_again() {
            let hosts = || {
                let c = x11rb::connect(None).unwrap().0;
                c.list_hosts().unwrap().reply().unwrap().hosts.into_iter().map(|h| h.address).collect::<Vec<_>>()
            };
            // the server forgets everything when its last program leaves; a desktop always has one
            let _stay = x11rb::connect(None).unwrap();
            let out = let_in("daemon").unwrap();
            assert!(hosts().contains(&b"localuser\0daemon".to_vec()));
            // he is in already: nobody takes that back but the one who gave it
            assert!(let_in("daemon").is_none());
            out();
            assert!(!hosts().contains(&b"localuser\0daemon".to_vec()));
        }
    }
}

#[cfg(not(any(windows, all(unix, not(target_os = "macos")))))]
fn elevated(_dir: &Path, line: &str, de: bool) -> io::Result<()> {
    use super::tr;
    let why = tr(
        de,
        "Als Administrator starten ist hier noch nicht möglich.",
        "Starting as administrator is not possible here yet.",
    );
    Err(io::Error::other(format!("{line}\n{why}")))
}

impl App {
    /// A line as the command line runs it: a command of the program, "cd", or a program to start.
    pub fn run_line(&mut self, line: &str) {
        let a = self.active;
        let dir = self.panels[a].dir.clone();
        if self.command(line) {
            return;
        }
        let cd = line.get(..2).filter(|c| c.eq_ignore_ascii_case("cd")).map(|_| line[2..].trim());
        match cd {
            Some("..") => return self.parent(),
            // "cd \", "cd/" and "cd x" are the command; "cdrecord" is a program
            Some(to) if !to.is_empty() && line[2..].starts_with([' ', '/', '\\', '.', '"']) => {
                // the system's own cd changes the drive with "/d"; here it always does
                return self.open_place(a, to.strip_prefix("/d ").filter(|_| cfg!(windows)).unwrap_or(to));
            }
            _ => {}
        }
        // a typed absolute folder (or one with ~ or %VAR%) or a server is opened, as if "cd" stood before it
        let typed = address::typed_path(&dir, line);
        let whole = line.starts_with(['~', '%']) || Path::new(line.trim_matches('"')).is_absolute();
        let again = line.to_string();
        if whole && self.waits_for(&typed, move |app| app.run_line(&again)) {
            return;
        }
        if (whole && typed.is_dir()) || address::is_address(line) {
            return self.open_place(a, line);
        }
        if let Err(e) = start(&dir, line, self.de) {
            self.error(e);
        }
    }

    /// A line from the command line, a key, an alias or the menu file: its %-marks take the panels' names first.
    pub fn run_typed(&mut self, line: &str) {
        match self.fill(line) {
            Ok(l) => self.run_line(&l),
            Err(e) => self.error(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::split;

    #[test]
    fn program_and_arguments_split_at_the_first_blank_or_closing_quote() {
        assert_eq!(split(r#""C:\Program Files\x.exe" -a b"#), (r"C:\Program Files\x.exe", "-a b"));
        assert_eq!(split("notepad a.txt"), ("notepad", "a.txt"));
        assert_eq!(split("regedit"), ("regedit", ""));
    }
}
