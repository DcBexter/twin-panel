//! The copies of server files that are open in an editor. Each lies in a folder of its own in the temp folder that only
//! this user can enter. It goes when the program ends, unless it holds changes the server does not have. A start of
//! the program looks for what a crashed one left behind.
//!
//! `twin-panel-ftp-…/state` is locked while the program watches the copy. It says what the copy looked like when it was
//! last the same as on the server, and the name of the copy, which lies in `twin-panel-ftp-…/file/`.
use super::{extra, ftpcopy, Path, PathBuf};
use std::fs::{self, File};
use std::io::{self, Read, Seek, Write};

const PREFIX: &str = "twin-panel-ftp-";
const LISTS: &str = "twin-panel-list-";
pub const DAY: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);
/// What `state` says while the copy is still on its way: no editor has seen it.
const NEW: &str = "new";
/// More than any state is long.
const MOST: u64 = 4096;

/// A temp folder that others on this computer cannot look into, for what comes from a server. It goes with its value.
pub fn private_dir(prefix: &str, at: Option<&Path>) -> io::Result<tempfile::TempDir> {
    let mut b = tempfile::Builder::new();
    b.prefix(prefix);
    #[cfg(unix)]
    b.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
    at.map_or_else(|| b.tempdir(), |t| b.tempdir_in(t))
}

/// A file for another program to read, where only this user can look. It stays, as nobody says when the program is
/// done with it; a start of this program takes it away after a day.
pub fn hand_out(name: &str, data: &[u8]) -> io::Result<PathBuf> {
    let file = private_dir(LISTS, None)?.keep().join(name);
    fs::write(&file, data)?;
    Ok(file)
}

/// One copy. It is cleaned up when this is dropped.
pub struct Kept {
    pub local: PathBuf,
    state: Option<File>,
    dir: PathBuf,
}

impl Kept {
    /// A place for the copy of the server's file `name`.
    pub fn new(name: &str) -> io::Result<Kept> {
        let dir = private_dir(PREFIX, None)?;
        let mut state = File::options().read(true).write(true).create_new(true).open(dir.path().join("state"))?;
        state.lock()?;
        let local = dir.path().join("file").join(name);
        fs::create_dir(dir.path().join("file"))?;
        state.write_all(format!("{NEW}\n{name}").as_bytes())?;
        Ok(Kept { local, state: Some(state), dir: dir.keep() })
    }

    /// The copy as it was at `stamp` is what the server has.
    pub fn safe(&mut self, stamp: extra::Stamp) -> io::Result<()> {
        let (Some(f), Some(name), Some(stamp)) = (&mut self.state, self.local.file_name(), stamp) else {
            return Err(io::ErrorKind::NotFound.into());
        };
        let text = format!("{}\n{}", stamp_text(stamp), name.to_string_lossy());
        f.set_len(0)?;
        f.rewind()?;
        f.write_all(text.as_bytes())
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        if let Some(f) = self.state.take() {
            clear(&self.dir, f);
        }
    }
}

fn stamp_text((time, size): (std::time::SystemTime, u64)) -> String {
    let t = time.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    format!("{t} {size}")
}

/// Takes the copy in `dir` away when nothing would be lost. Only what this program made goes: what an editor put
/// beside the copy stays, and the folder with it.
fn clear(dir: &Path, mut state: File) {
    let mut text = String::new();
    if state.rewind().and_then(|_| (&state).take(MOST).read_to_string(&mut text)).is_err() {
        return;
    }
    let Some((was, name)) = text.split_once('\n').filter(|t| extra::ok_name(t.1)) else { return };
    let files = dir.join("file");
    let copy = files.join(name);
    match extra::stamp(&copy) {
        Some(now) if was != NEW && was != stamp_text(now) => return,
        _ => {}
    }
    let gone = |p: &Path| fs::symlink_metadata(p).is_err() || fs::remove_file(p).is_ok();
    // one that an editor holds open stays with its state for the next start
    if !gone(&copy) || !gone(&ftpcopy::part_of(&copy)) || fs::remove_dir(&files).is_err() {
        return;
    }
    drop(state);
    let _ = fs::remove_file(dir.join("state"));
    let _ = fs::remove_dir(dir);
}

/// The start of the program: what a crashed one left in the temp folder `at` goes by the same rule, and so do the files
/// that were handed out `age` ago.
pub fn sweep(at: &Path, age: std::time::Duration) {
    for e in fs::read_dir(at).into_iter().flatten().flatten() {
        let old = |t: std::time::SystemTime| t.elapsed().is_ok_and(|t| t >= age);
        if e.file_name().to_string_lossy().starts_with(LISTS)
            && own_dir(&e.path())
            && e.metadata().and_then(|m| m.modified()).is_ok_and(old)
        {
            let _ = fs::remove_dir_all(e.path());
        }
        let ours = e.file_name().to_string_lossy().starts_with(PREFIX) && own_dir(&e.path());
        // without a state it is of an older version, and nobody knows whether it holds changes
        let state = ours.then(|| File::options().read(true).write(true).open(e.path().join("state")).ok()).flatten();
        if let Some(f) = state.filter(|f| f.try_lock().is_ok()) {
            clear(&e.path(), f);
        }
    }
}

/// A folder, no link, and of this user: the temp folder of Linux belongs to everybody.
fn own_dir(p: &Path) -> bool {
    let Ok(m) = fs::symlink_metadata(p) else { return false };
    #[cfg(all(unix, not(target_os = "macos")))]
    if std::os::unix::fs::MetadataExt::uid(&m) != unsafe { libc::geteuid() } {
        return false;
    }
    m.is_dir()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A copy as it is after the download, its folder moved to `at` when that is given: a crash leaves it like this.
    fn copy(name: &str, text: &str) -> Kept {
        let mut k = Kept::new(name).unwrap();
        fs::write(&k.local, text).unwrap();
        k.safe(extra::stamp(&k.local)).unwrap();
        k
    }

    #[test]
    fn copies_go_unless_the_server_lacks_something() {
        let k = copy("a.txt", "same");
        let dir = k.dir.clone();
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&fs::metadata(&dir).unwrap().permissions()) & 0o777, 0o700);
        drop(k);
        assert!(!dir.exists());

        // changed and not sent: it stays; sent: it goes
        let mut k = copy("a.txt", "same");
        let dir = k.dir.clone();
        fs::write(&k.local, "changed").unwrap();
        let local = k.local.clone();
        k.safe(extra::stamp(&local)).unwrap();
        fs::write(&local, "and again").unwrap();
        drop(k);
        assert_eq!(fs::read_to_string(&local).unwrap(), "and again");
        fs::remove_dir_all(dir).unwrap();

        // a second file of the editor is not ours to delete
        let k = copy("a.txt", "same");
        let (dir, other) = (k.dir.clone(), k.local.with_file_name("other.txt"));
        fs::write(&other, "x").unwrap();
        drop(k);
        assert!(other.exists());
        fs::remove_dir_all(dir).unwrap();

        // a download that broke off
        let k = Kept::new("b.txt").unwrap();
        let dir = k.dir.clone();
        fs::write(ftpcopy::part_of(&k.local), "half").unwrap();
        drop(k);
        assert!(!dir.exists());
    }

    #[test]
    fn a_start_clears_what_a_crash_left() {
        let at = tempfile::tempdir().unwrap();
        // the lock ends with the program, the folder stays
        let crashed = |k: Kept, name: &str| {
            let mut k = std::mem::ManuallyDrop::new(k);
            drop(k.state.take());
            let to = at.path().join(format!("{PREFIX}{name}"));
            fs::rename(&k.dir, &to).unwrap();
            to
        };
        let same = crashed(copy("a.txt", "same"), "same");
        let k = copy("a.txt", "same");
        fs::write(&k.local, "changed").unwrap();
        let changed = crashed(k, "changed");
        let half = crashed(Kept::new("c.txt").unwrap(), "half");
        let old = at.path().join(format!("{PREFIX}4711"));
        fs::create_dir_all(old.join("1")).unwrap();
        fs::write(old.join("1/x.txt"), "?").unwrap();
        let used = at.path().join(format!("{PREFIX}used"));
        fs::create_dir_all(used.join("file")).unwrap();
        fs::write(used.join("state"), "new\nx.txt").unwrap();
        let lock = File::options().write(true).open(used.join("state")).unwrap();
        lock.lock().unwrap();
        sweep(at.path(), DAY);
        assert_eq!((same.exists(), changed.exists(), half.exists()), (false, true, false));
        assert!(old.join("1/x.txt").exists() && used.exists());
        drop(lock);
        sweep(at.path(), DAY);
        assert!(!used.exists());
    }

    #[test]
    fn a_list_for_another_program_is_private_and_goes_after_a_day() {
        let file = hand_out("names.txt", b"a\r\n").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"a\r\n");
        let dir = file.parent().unwrap();
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&fs::metadata(dir).unwrap().permissions()) & 0o777, 0o700);
        // in a temp folder of its own, so that no other test loses its lists
        let t = tempfile::tempdir().unwrap();
        let there = t.path().join(dir.file_name().unwrap());
        fs::rename(dir, &there).unwrap();
        sweep(t.path(), DAY);
        assert!(there.join("names.txt").exists());
        sweep(t.path(), std::time::Duration::ZERO);
        assert!(!there.exists());
    }
}
