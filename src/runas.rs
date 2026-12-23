//! Starting a line of the command line, a button or a favourite; a leading `*` starts it as administrator.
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

// ponytail: no administrator start here yet; the Linux package adds pkexec
#[cfg(not(windows))]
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
    use super::split;

    #[test]
    fn program_and_arguments_split_at_the_first_blank_or_closing_quote() {
        assert_eq!(split(r#""C:\Program Files\x.exe" -a b"#), (r"C:\Program Files\x.exe", "-a b"));
        assert_eq!(split("notepad a.txt"), ("notepad", "a.txt"));
        assert_eq!(split("regedit"), ("regedit", ""));
    }
}
