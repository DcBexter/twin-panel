//! Work the system refused, done once more with the rights of the administrator. The program starts itself for that
//! (pkexec on Linux, "run as" on Windows) with a short list of fixed operations; no shell is involved, and nothing is
//! replaced that the person was not asked about before.
#[cfg(all(unix, not(target_os = "macos")))]
use super::rights;
use super::{fsops, tr, App, Dlg, Out};
use fsops::{Job, Task};
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The argument that turns the program into the helper.
pub const FLAG: &str = "--admin-ops";

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    /// `replace`: the person allowed to write over the target
    Copy {
        src: PathBuf,
        dst: PathBuf,
        mv: bool,
        replace: bool,
    },
    Delete(PathBuf),
    /// removes an empty folder; one that still holds something stays
    RmDir(PathBuf),
    MkDir(PathBuf),
    Rename(PathBuf, PathBuf),
    #[cfg(all(unix, not(target_os = "macos")))]
    Rights(PathBuf, rights::Change),
}

impl Op {
    /// The operation as three arguments: what, and up to two paths.
    fn words(&self) -> [OsString; 3] {
        let one = |w: &str, p: &Path| [w.into(), p.into(), OsString::new()];
        match self {
            Op::Copy { src, dst, mv, replace } => {
                let what = ["copy", "copy-over", "move", "move-over"][*mv as usize * 2 + *replace as usize];
                [what.into(), src.into(), dst.into()]
            }
            Op::Delete(p) => one("delete", p),
            Op::RmDir(p) => one("rmdir", p),
            Op::MkDir(p) => one("mkdir", p),
            Op::Rename(a, b) => ["rename".into(), a.into(), b.into()],
            #[cfg(all(unix, not(target_os = "macos")))]
            Op::Rights(p, c) => ["rights".into(), p.into(), c.encode().into()],
        }
    }

    fn read(w: &[OsString]) -> Option<Op> {
        let [what, a, b] = w else { return None };
        let (what, a, b) = (what.to_str()?, PathBuf::from(a), PathBuf::from(b));
        // a whole path below the root, and none that climbs: "/", "" and "x" are never touched
        let whole = |p: &Path| {
            p.is_absolute() && p.file_name().is_some() && !p.components().any(|c| c == std::path::Component::ParentDir)
        };
        if !whole(&a) || (matches!(what, "copy" | "copy-over" | "move" | "move-over" | "rename") && !whole(&b)) {
            return None;
        }
        Some(match what {
            "copy" | "copy-over" | "move" | "move-over" => {
                Op::Copy { src: a, dst: b, mv: what.starts_with("move"), replace: what.ends_with("over") }
            }
            "delete" => Op::Delete(a),
            "rmdir" => Op::RmDir(a),
            "mkdir" => Op::MkDir(a),
            "rename" => Op::Rename(a, b),
            #[cfg(all(unix, not(target_os = "macos")))]
            "rights" => Op::Rights(a, rights::Change::decode(b.to_str()?)?),
            _ => return None,
        })
    }

    fn run(self) -> Result<(), String> {
        let at = |p: &Path, e: io::Error| format!("{}: {e}", p.display());
        let exists = || io::Error::from(io::ErrorKind::AlreadyExists);
        match self {
            Op::Copy { src, dst, mv, replace } => {
                #[cfg(unix)]
                let old = std::fs::metadata(&dst).ok();
                job(Task::Copy { src, dst: dst.clone(), mv }, replace)?;
                // what is replaced stays with its owner
                #[cfg(unix)]
                if let Some(m) = old {
                    use std::os::unix::fs::MetadataExt;
                    let _ = std::os::unix::fs::lchown(&dst, Some(m.uid()), Some(m.gid()));
                }
                Ok(())
            }
            Op::Delete(path) => job(Task::Delete { path, trash: false }, true),
            Op::RmDir(p) => {
                let _ = std::fs::remove_dir(p);
                Ok(())
            }
            Op::MkDir(p) => std::fs::create_dir_all(&p).map_err(|e| at(&p, e)),
            Op::Rename(a, b) => {
                let taken = std::fs::symlink_metadata(&b).is_ok() && !same_file::is_same_file(&a, &b).unwrap_or(false);
                if taken { Err(exists()) } else { std::fs::rename(&a, &b) }.map_err(|e| at(&b, e))
            }
            #[cfg(all(unix, not(target_os = "macos")))]
            Op::Rights(p, c) => c.apply(&p).map_err(|e| at(&p, e)),
        }
    }
}

/// One task of the copy engine; `yes` = what it would ask about was allowed before.
fn job(task: Task, yes: bool) -> Result<(), String> {
    let mut j = Job::one(task);
    while !j.step(Duration::from_secs(1)) {
        if let Some(p) = j.ask.clone() {
            // nobody was asked yet whether an encrypted file may lose that
            if j.why == 8 {
                return Err(format!("{}: {}", p.display(), fsops::BARE));
            }
            if !yes {
                return Err(format!("{}: {}", p.display(), io::Error::from(io::ErrorKind::AlreadyExists)));
            }
            j.answer(true, false);
        }
    }
    if j.errors.is_empty() {
        Ok(())
    } else {
        Err(j.errors.join("\n"))
    }
}

/// Runs the operations. Everything is read before anything is done: a list that is not understood changes nothing.
fn serve(words: &[OsString]) -> Vec<String> {
    let ops: Option<Vec<Op>> = words.chunks(3).map(Op::read).collect();
    match ops {
        Some(ops) => ops.into_iter().filter_map(|o| o.run().err()).collect(),
        None => vec!["wrong operation".into()],
    }
}

/// The program as the helper: Some(number of errors) when it was started as one. The list comes in the arguments, on
/// Linux through the standard input, which has room for any number of files.
pub fn helper() -> Option<i32> {
    let mut args = std::env::args_os().skip(1);
    if args.next()? != FLAG {
        return None;
    }
    #[cfg(unix)]
    let words = {
        use std::os::unix::ffi::OsStringExt;
        let mut b = Vec::new();
        let _ = io::Read::read_to_end(&mut io::stdin(), &mut b);
        let mut v: Vec<OsString> = b.split(|c| *c == 0).map(|w| OsString::from_vec(w.to_vec())).collect();
        v.pop();
        v
    };
    #[cfg(not(unix))]
    let words: Vec<OsString> = args.collect();
    let errors = serve(&words);
    for e in &errors {
        println!("{e}");
    }
    Some(errors.len().min(100) as i32)
}

/// Whether this system has a way to ask for the administrator.
pub fn possible() -> bool {
    #[cfg(all(unix, not(target_os = "macos"), not(test)))]
    // SAFETY: the call takes nothing and cannot fail
    return super::lnx::on_path("pkexec").is_some() && unsafe { libc::geteuid() } != 0;
    #[cfg(any(windows, target_os = "macos", test))]
    !cfg!(target_os = "macos")
}

/// Lets the helper do the work and waits for it; the answer is what went wrong. The tests do it in this program.
fn elevate(ops: &[Op]) -> io::Result<Vec<String>> {
    let words: Vec<OsString> = ops.iter().flat_map(Op::words).collect();
    #[cfg(test)]
    return Ok(serve(&words));
    #[cfg(all(unix, not(test)))]
    {
        use std::io::Write;
        use std::os::unix::ffi::OsStrExt;
        use std::process::{Command, Stdio};
        // the inside of an AppImage is closed to the administrator: the image itself is started again
        let exe = std::env::var_os("APPIMAGE").map_or_else(std::env::current_exe, |p| Ok(p.into()))?;
        let mut c = Command::new("pkexec");
        c.arg(exe).arg(FLAG).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = c.spawn()?;
        let mut list: Vec<u8> = Vec::new();
        for w in &words {
            list.extend(w.as_bytes());
            list.push(0);
        }
        // a refused password ends the helper without reading: that shows in its exit code
        let _ = child.stdin.take().map(|mut i| i.write_all(&list));
        let out = child.wait_with_output()?;
        let lines: Vec<String> = String::from_utf8_lossy(&out.stdout).lines().map(str::to_string).collect();
        if out.status.success() || !lines.is_empty() {
            return Ok(lines);
        }
        Err(io::Error::other(String::from_utf8_lossy(&out.stderr).trim().to_string()))
    }
    #[cfg(all(windows, not(test)))]
    {
        // a command line has room for 32767 characters; what does not fit asks once more
        let mut failed = 0;
        let mut rest = words.as_slice();
        while !rest.is_empty() {
            let mut len = 0;
            let fits = rest.chunks(3).take_while(|c| {
                len += c.iter().map(|w| w.len() + 3).sum::<usize>();
                len < 30_000
            });
            let n = (fits.count().max(1) * 3).min(rest.len());
            failed += run_as(&rest[..n])?;
            rest = &rest[n..];
        }
        let text = |n: u32| format!("Auch als Administrator nicht möglich / Not even as administrator: {n}");
        Ok((failed > 0).then(|| text(failed)).into_iter().collect())
    }
}

/// One argument of a Windows command line. A file name holds no quotes; backslashes before the closing one are doubled.
#[cfg(any(windows, test))]
fn word(s: &str) -> String {
    let tail = s.len() - s.trim_end_matches('\\').len();
    format!(" \"{s}{}\"", "\\".repeat(tail))
}

/// SHELLEXECUTEINFOW
#[cfg(all(windows, not(test)))]
#[repr(C)]
struct Exec {
    size: u32,
    mask: u32,
    hwnd: isize,
    verb: *const u16,
    file: *const u16,
    args: *const u16,
    dir: *const u16,
    show: i32,
    inst: isize,
    ids: isize,
    class: *const u16,
    key: isize,
    hot: u32,
    icon: isize,
    process: isize,
}

#[cfg(all(windows, not(test)))]
#[link(name = "shell32")]
extern "system" {
    fn ShellExecuteExW(e: *mut Exec) -> i32;
}

#[cfg(all(windows, not(test)))]
#[link(name = "kernel32")]
extern "system" {
    fn WaitForSingleObject(h: isize, ms: u32) -> u32;
    fn GetExitCodeProcess(h: isize, code: *mut u32) -> i32;
    fn CloseHandle(h: isize) -> i32;
}

/// Starts the helper through the question of Windows and waits for it: the number of operations that failed.
#[cfg(all(windows, not(test)))]
fn run_as(words: &[OsString]) -> io::Result<u32> {
    use std::os::windows::ffi::OsStrExt;
    let wide = |s: &std::ffi::OsStr| s.encode_wide().chain([0]).collect::<Vec<u16>>();
    let mut line = FLAG.to_string();
    for w in words {
        let w = w.to_str().filter(|w| !w.contains('"')).ok_or(io::ErrorKind::InvalidInput)?;
        line += &word(w);
    }
    let (verb, file, args) = (wide("runas".as_ref()), wide(std::env::current_exe()?.as_ref()), wide(line.as_ref()));
    // SAFETY: a zeroed record is valid; the strings live until the call is over
    let mut e: Exec = unsafe { std::mem::zeroed() };
    e.size = std::mem::size_of::<Exec>() as u32;
    // the process handle comes back
    e.mask = 0x40;
    (e.verb, e.file, e.args) = (verb.as_ptr(), file.as_ptr(), args.as_ptr());
    unsafe {
        if ShellExecuteExW(&mut e) == 0 {
            return Err(io::Error::last_os_error());
        }
        if e.process == 0 {
            return Err(io::ErrorKind::NotFound.into());
        }
        let mut code = 1;
        WaitForSingleObject(e.process, u32::MAX);
        GetExitCodeProcess(e.process, &mut code);
        CloseHandle(e.process);
        Ok(code)
    }
}

/// Shows what went wrong; with `ops`, the part of it that only lacked the rights, it offers to do that as administrator.
pub fn report(app: &mut App, errors: String, ops: Vec<Op>) {
    if ops.is_empty() || !possible() {
        return app.error(errors);
    }
    let de = app.de;
    let mut text = format!("{errors}\n\n{}", tr(de, "Als Administrator erledigen?", "Do it as administrator?"));
    if ops.iter().any(|o| matches!(o, Op::Delete(_))) {
        let gone = "Was dabei gelöscht wird, kommt nicht in den Papierkorb.";
        text += &format!("\n{}", tr(de, gone, "What is deleted this way does not go to the trash."));
    }
    let title = tr(de, "Fehlende Rechte", "Rights are missing");
    let run = move |app: &mut App| {
        app.spawn(title, move |_, _| match elevate(&ops) {
            Ok(errors) => Out::Msg(title.into(), errors.join("\n"), true),
            Err(e) => Out::Err(e.to_string()),
        });
    };
    app.dlg = Dlg::Confirm { title: title.into(), text, yes: Some(Box::new(run)) };
}

/// What the helper has to do for a task that was refused. `cleared` is the target the person agreed to write to, and
/// whether something was there already.
pub fn op_for(task: &Task, cleared: Option<(PathBuf, bool)>) -> Option<Op> {
    Some(match task {
        Task::Copy { src, dst, mv } => {
            // the copy was made and only the original could not be removed
            if *mv && copied(src, dst) {
                return Some(Op::Delete(src.clone()));
            }
            let (dst, replace) = cleared.unwrap_or((dst.clone(), false));
            Op::Copy { src: src.clone(), dst, mv: *mv, replace }
        }
        Task::Delete { path, .. } => Op::Delete(path.clone()),
        Task::MkDir(p) | Task::DirLike { dst: p, .. } => Op::MkDir(p.clone()),
        Task::RmDir(p) => Op::RmDir(p.clone()),
        _ => return None,
    })
}

fn copied(src: &Path, dst: &Path) -> bool {
    match (std::fs::read_link(src), std::fs::read_link(dst)) {
        (Ok(a), Ok(b)) => a == b,
        (Err(_), Err(_)) => src.is_file() && dst.is_file() && fsops::same_bytes(src, dst).unwrap_or(false),
        _ => false,
    }
}

/// Whether an error only says that the rights are missing. The trash gives its errors as text: there the folder is asked.
pub fn denied(task: &Task, e: &io::Error) -> bool {
    match task {
        Task::Delete { path, trash: true } => {
            let locked = |d: &Path| {
                #[cfg(all(unix, not(target_os = "macos")))]
                {
                    use std::os::unix::ffi::OsStrExt;
                    let d = std::ffi::CString::new(d.as_os_str().as_bytes());
                    // SAFETY: the path ends with a zero
                    d.is_ok_and(|d| unsafe { libc::access(d.as_ptr(), libc::W_OK) } != 0)
                }
                #[cfg(any(windows, target_os = "macos"))]
                {
                    let _ = d;
                    false
                }
            };
            path.parent().is_some_and(locked)
        }
        _ => e.kind() == io::ErrorKind::PermissionDenied,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::e2e::*;

    #[test]
    fn helper_takes_whole_paths_and_known_words_only() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        for n in ["a", "b", "c;$(x)", "d"] {
            std::fs::write(p(n), n).unwrap();
        }
        let words = |ops: &[Op]| ops.iter().flat_map(Op::words).collect::<Vec<_>>();
        let copy = |a: &str, b: &str, mv, replace| Op::Copy { src: p(a), dst: p(b), mv, replace };
        for op in [copy("a", "b", true, true), Op::Delete(p("a")), Op::Rename(p("a"), p("b")), Op::RmDir(p("a"))] {
            assert_eq!(Op::read(&op.words()), Some(op));
        }
        assert_eq!([word("a b"), word("C:\\x\\")], [" \"a b\"", " \"C:\\x\\\\\""]);
        // one bad line and nothing at all happens
        for bad in ["/", "", "a", "/x/../y"] {
            let mut w = words(&[Op::Delete(p("a"))]);
            w.extend(["delete".into(), bad.into(), OsString::new()]);
            assert_eq!(serve(&w), ["wrong operation"]);
        }
        assert_eq!(serve(&["format".into(), p("a").into()]).len(), 1);
        assert!(p("a").exists());
        // what is there is replaced only where that was allowed
        let errors = serve(&words(&[
            copy("a", "b", false, false),
            copy("a", "d", true, true),
            Op::Rename(p("d"), p("b")),
            Op::MkDir(p("n/m")),
            copy("c;$(x)", "n/m/e", true, false),
        ]));
        assert_eq!(errors.len(), 2, "{errors:?}");
        let read = |n: &str| std::fs::read_to_string(p(n)).unwrap_or_default();
        assert_eq!([read("a"), read("b"), read("d"), read("n/m/e")], ["", "b", "a", "c;$(x)"]);
        assert!(serve(&words(&[Op::RmDir(p("n")), Op::Delete(p("n/m"))])).is_empty());
        assert!(p("n").exists() && !p("n/m").exists());
    }

    /// A folder that may not be made takes its files along into the list. (The administrator is refused nothing.)
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn a_refused_folder_is_made_and_filled_later() {
        use std::os::unix::fs::PermissionsExt;
        // SAFETY: the call takes nothing and cannot fail
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        std::fs::create_dir_all(p("a/sub")).unwrap();
        std::fs::create_dir(p("to")).unwrap();
        std::fs::write(p("a/sub/x"), "x").unwrap();
        let mode = |m| std::fs::set_permissions(p("to"), std::fs::Permissions::from_mode(m)).unwrap();
        mode(0o555);
        // the move by name is refused as well as the copy
        let mut j = Job::copy("t", vec![(p("a"), p("to/a"))], true);
        while !j.step(Duration::from_millis(50)) {}
        assert!(!j.errors.is_empty() && p("a/sub/x").exists());
        mode(0o755);
        let words: Vec<OsString> = j.denied.iter().flat_map(Op::words).collect();
        assert_eq!(serve(&words), Vec::<String>::new());
        assert_eq!(std::fs::read_to_string(p("to/a/sub/x")).unwrap(), "x");
        assert!(!p("a").exists(), "{:?}", j.denied);
    }

    #[test]
    fn refused_work_is_offered_and_done() {
        let mut r = Rig::new("admin", &[("a.txt", "new"), ("b.txt", "old"), ("c.txt", "same"), ("d.txt", "same")]);
        let task = |r: &Rig, a: &str, b: &str| Task::Copy { src: r.p(a), dst: r.p(b), mv: true };
        // the target the person agreed to is known; without that nothing is replaced
        let to = r.p("b.txt");
        let op = op_for(&task(&r, "a.txt", "b.txt"), Some((to.clone(), true))).unwrap();
        assert!(matches!(&op, Op::Copy { replace: true, mv: true, .. }));
        assert!(matches!(op_for(&task(&r, "a.txt", "b.txt"), None), Some(Op::Copy { replace: false, .. })));
        // a move that got as far as the copy only has the original left
        assert_eq!(op_for(&task(&r, "c.txt", "d.txt"), None), Some(Op::Delete(r.p("c.txt"))));
        let ops = vec![op, Op::Delete(r.p("c.txt"))];
        report(&mut r.app, "a.txt: no".into(), ops);
        r.settle();
        assert!(matches!(&r.app.dlg, Dlg::Confirm { text, .. } if text.contains("Papierkorb")));
        r.key(crate::egui::Key::Enter, NONE);
        r.wait();
        assert!(r.calm() && r.read("b.txt") == "new" && !r.has("a.txt") && !r.has("c.txt"));
    }
}
