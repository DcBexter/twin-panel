//! Starting a line of the command line, a button or a favourite; a leading `*` starts it as administrator.
use std::io;
use std::path::Path;
#[cfg(all(unix, not(target_os = "macos")))]
use std::process::Command;

use super::fsops;
#[cfg(all(unix, not(target_os = "macos")))]
use super::{apps, tr};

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

#[cfg(windows)]
#[link(name = "shell32")]
extern "system" {
    fn ShellExecuteW(
        hwnd: isize,
        verb: *const u16,
        file: *const u16,
        params: *const u16,
        dir: *const u16,
        show: i32,
    ) -> isize;
}

/// Asks the system to start the program with the "runas" verb: it shows its own consent window.
#[cfg(windows)]
fn elevated(dir: &Path, line: &str, _de: bool) -> io::Result<()> {
    let wide = |s: &std::ffi::OsStr| -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        s.encode_wide().chain([0]).collect()
    };
    let (prog, args) = split(line);
    let (verb, file, params, at) =
        (wide("runas".as_ref()), wide(prog.as_ref()), wide(args.as_ref()), wide(dir.as_os_str()));
    // SAFETY: all strings end with 0 and live through the call; the program is named, never run through a shell
    let r = unsafe { ShellExecuteW(0, verb.as_ptr(), file.as_ptr(), params.as_ptr(), at.as_ptr(), 1) };
    if r > 32 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Linux: `pkexec` asks for the password of the administrator (or of `user`) and starts the program with the words
/// given; nothing goes through a shell. Only the display variables and the language reach the program.
#[cfg(all(unix, not(target_os = "macos")))]
fn elevated(dir: &Path, line: &str, de: bool) -> io::Result<()> {
    use super::{admin, lnx};
    let why = tr(
        de,
        "Als Administrator starten braucht pkexec, und ein Anmeldefenster.",
        "Starting as administrator needs pkexec and a login window.",
    );
    if !admin::possible() {
        return Err(io::Error::other(format!("{line}\n{why}")));
    }
    let words = apps::words(line);
    let Some(first) = words.first() else { return Ok(()) };
    let prog = if first.contains('/') { dir.join(first) } else { lnx::on_path(first).unwrap_or_default() };
    if !prog.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{line}\n{}", tr(de, "Programm nicht gefunden.", "Program not found.")),
        ));
    }
    let mut c = Command::new("pkexec");
    c.arg("--keep-cwd").args(pkexec_tail(&prog, &words[1..], None)).current_dir(dir);
    lnx::start(&mut c)
}

/// The words after `pkexec` for a program: an optional target user, `env` with the display variables that exist,
/// then the program and its arguments as they are.
#[cfg(all(unix, not(target_os = "macos")))]
fn pkexec_tail(prog: &Path, args: &[String], user: Option<&str>) -> Vec<std::ffi::OsString> {
    const KEEP: [&str; 6] = ["DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY", "XDG_RUNTIME_DIR", "LANG", "LC_ALL"];
    let mut out: Vec<std::ffi::OsString> = Vec::new();
    if let Some(u) = user {
        out.extend(["--user".into(), u.into()]);
    }
    out.push("env".into());
    for k in KEEP {
        if let Some(v) = std::env::var_os(k) {
            let mut kv = std::ffi::OsString::from(format!("{k}="));
            kv.push(v);
            out.push(kv);
        }
    }
    out.push(prog.into());
    out.extend(args.iter().map(Into::into));
    out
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

#[cfg(test)]
mod tests {
    #[cfg(all(unix, not(target_os = "macos")))]
    use super::pkexec_tail;
    use super::split;

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn pkexec_gets_the_program_and_its_words_never_a_shell() {
        let args = ["a b".to_string(), "-x".to_string()];
        let w = pkexec_tail(std::path::Path::new("/usr/bin/cp"), &args, Some("alice"));
        let w: Vec<String> = w.iter().map(|s| s.to_string_lossy().into_owned()).collect();
        assert_eq!(&w[..2], ["--user", "alice"]);
        assert_eq!(w[2], "env");
        assert_eq!(&w[w.len() - 3..], ["/usr/bin/cp", "a b", "-x"]);
    }

    #[test]
    fn program_and_arguments_split_at_the_first_blank_or_closing_quote() {
        assert_eq!(split(r#""C:\Program Files\x.exe" -a b"#), (r"C:\Program Files\x.exe", "-a b"));
        assert_eq!(split("notepad a.txt"), ("notepad", "a.txt"));
        assert_eq!(split("regedit"), ("regedit", ""));
    }
}
