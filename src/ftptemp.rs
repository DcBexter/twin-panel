//! The copies of server files that are open in an editor. Each lies in a folder of its own in the temp folder that only
//! this user can enter. It goes when the program ends, unless it holds changes the server does not have. A start of
//! the program looks for what a crashed one left behind.
//!
//! `twin-panel-ftp-…/state` is locked while the program watches the copy. It says what the copy looked like when it was
//! last the same as on the server, and the name of the copy, which lies in `twin-panel-ftp-…/file/`.
//!
//! What comes out of archives lies in folders of the same kind. There the whole folder goes, unless the file or the
//! inner archive named in `state` holds changes that its archive does not have.
use super::{ftpcopy, names, raw, watch, Path, PathBuf, Raw};
use std::fs::{self, File};
use std::io::{self, Read, Seek, Write};
use std::sync::{Mutex, Once};

const PREFIX: &str = "twin-panel-ftp-";
/// What is needed for a while only: lists for other programs, files on their way between two places.
const PASSING: &str = "twin-panel-list-";
/// Archives as the program reads them; nothing in there is ever changed.
pub const READ: &str = "twin-panel-arc-";
/// What was taken out of an archive to be opened.
pub const TAKEN: &str = "twin-panel-edit-";
pub const DAY: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);
/// What `state` says while the copy is still on its way: no editor has seen it.
const NEW: &str = "new";
/// More than any state is long.
const MOST: u64 = 1 << 17;

/// The folders with things out of archives, each with its locked state.
static ARCS: Mutex<Vec<(PathBuf, File)>> = Mutex::new(Vec::new());

/// A temp folder that others on this computer cannot look into, for what comes from a server. It goes with its value.
pub fn private_dir(prefix: &str, at: Option<&Path>) -> io::Result<tempfile::TempDir> {
    let mut b = tempfile::Builder::new();
    b.prefix(prefix);
    #[cfg(unix)]
    b.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
    at.map_or_else(|| b.tempdir(), |t| b.tempdir_in(t))
}

/// A private folder for files on their way. It goes with its value, after a crash with a start of the program a day later.
pub fn passing_dir(at: Option<&Path>) -> io::Result<tempfile::TempDir> {
    private_dir(PASSING, at)
}

/// A file for another program to read, where only this user can look. It stays, as nobody says when the program is
/// done with it; a start of this program takes it away after a day.
pub fn hand_out(name: &str, data: &[u8]) -> io::Result<PathBuf> {
    let file = passing_dir(None)?.keep().join(name);
    fs::write(&file, data)?;
    Ok(file)
}

/// A private folder with its `file` folder, and its state, locked: of the copy `name` no editor has seen anything yet.
fn watched_dir(prefix: &str, at: Option<&Path>, name: &str) -> io::Result<(PathBuf, File)> {
    let dir = private_dir(prefix, at)?;
    let mut state = File::options().read(true).write(true).create_new(true).open(dir.path().join("state"))?;
    state.lock()?;
    fs::create_dir(dir.path().join("file"))?;
    state.write_all(format!("{NEW}\n{name}").as_bytes())?;
    Ok((dir.keep(), state))
}

/// Writes down that the copy `name` as it was at `stamp` is what the server or the archive has.
fn note(f: &mut File, stamp: (std::time::SystemTime, u64), name: &str) -> io::Result<()> {
    f.set_len(0)?;
    f.rewind()?;
    f.write_all(format!("{}\n{name}", stamp_text(stamp)).as_bytes())
}

/// A new folder for what comes out of an archive, in the temp folder or in `at`, which the settings name.
pub fn arc_dir(prefix: &str, at: Option<&Path>) -> io::Result<PathBuf> {
    static SWEPT: Once = Once::new();
    if let Some(t) = at {
        fs::create_dir_all(t)?;
        // the start of the program looks only into the temp folder of the system
        SWEPT.call_once(|| sweep(t, DAY));
    }
    let made = watched_dir(prefix, at, "")?;
    let files = made.0.join("file");
    ARCS.lock().unwrap_or_else(|e| e.into_inner()).push(made);
    Ok(files)
}

/// The file `copy` in a folder of `arc_dir`, as it was at `stamp`, is what its archive has.
pub fn arc_safe(copy: &Path, stamp: watch::Stamp) -> io::Result<()> {
    let mut all = ARCS.lock().unwrap_or_else(|e| e.into_inner());
    let hit = all.iter_mut().find_map(|(d, f)| Some((copy.strip_prefix(d.join("file")).ok()?.text(), f)));
    match (hit, stamp) {
        (Some((name, f)), Some(stamp)) => note(f, stamp, &name),
        _ => Err(io::ErrorKind::NotFound.into()),
    }
}

/// Takes away the folders of `arc_dir` that lie in `below` or are it; what must stay, or is still being read, stays.
pub fn arc_clear(below: &Path) {
    let mut all = ARCS.lock().unwrap_or_else(|e| e.into_inner());
    for (dir, state) in std::mem::take(&mut *all) {
        let left = if dir.join("file").starts_with(below) { clear(&dir, state, true) } else { Some(state) };
        all.extend(left.map(|f| (dir, f)));
    }
}

/// A folder for copies out of archives or from servers whose changes nobody waits for. It goes with this value, after
/// a crash with the next start of the program, and as long as this one runs no other start touches it.
pub struct CopyDir(PathBuf);

impl CopyDir {
    pub fn new(at: Option<&Path>) -> io::Result<CopyDir> {
        arc_dir(READ, at).map(CopyDir)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for CopyDir {
    fn drop(&mut self) {
        arc_clear(&self.0);
    }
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
        let (dir, state) = watched_dir(PREFIX, None, name)?;
        Ok(Kept { local: dir.join("file").join(name), state: Some(state), dir })
    }

    /// The copy as it was at `stamp` is what the server has.
    pub fn safe(&mut self, stamp: watch::Stamp) -> io::Result<()> {
        let (Some(f), Some(name), Some(stamp)) = (&mut self.state, self.local.file_name(), stamp) else {
            return Err(io::ErrorKind::NotFound.into());
        };
        note(f, stamp, &name.to_string_lossy())
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        if let Some(f) = self.state.take() {
            clear(&self.dir, f, false);
        }
    }
}

fn stamp_text((time, size): (std::time::SystemTime, u64)) -> String {
    let t = time.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    format!("{t} {size}")
}

/// Takes the copy in `dir` away when nothing would be lost, and says with the state that it stays. Of a server's file
/// only what this program made goes: what an editor put beside the copy stays, and the folder with it. What came out of
/// an archive (`arc`) goes with all that lies there.
fn clear(dir: &Path, mut state: File, arc: bool) -> Option<File> {
    let mut text = String::new();
    if state.rewind().and_then(|_| (&state).take(MOST).read_to_string(&mut text)).is_err() {
        return Some(state);
    }
    let Some((was, name)) = text.split_once('\n').filter(|t| arc || names::ok_name(t.1)) else { return Some(state) };
    let files = dir.join("file");
    let copy = files.join(if arc { raw::path(name) } else { name.into() });
    match watch::stamp(&copy) {
        Some(now) if was != NEW && was != stamp_text(now) => return Some(state),
        _ => {}
    }
    let gone = |p: &Path| fs::symlink_metadata(p).is_err() || fs::remove_file(p).is_ok();
    let cleared = match arc {
        true => fs::remove_dir_all(&files).is_ok() || !files.exists(),
        false => gone(&copy) && gone(&ftpcopy::part_of(&copy)) && fs::remove_dir(&files).is_ok(),
    };
    // one that an editor holds open stays with its state for the next start
    if !cleared {
        return Some(state);
    }
    drop(state);
    let _ = fs::remove_file(dir.join("state"));
    let _ = fs::remove_dir(dir);
    None
}

/// The start of the program: what a crashed one left in the temp folder `at` goes by the same rule. Passing
/// folders made `age` ago go too, and the copies of archives that older versions left there without a state.
pub fn sweep(at: &Path, age: std::time::Duration) {
    for e in fs::read_dir(at).into_iter().flatten().flatten() {
        let old = |t: std::time::SystemTime| t.elapsed().is_ok_and(|t| t >= age);
        let is = |prefix: &str| e.file_name().to_string_lossy().starts_with(prefix);
        if (is(PASSING) || is(READ) && !e.path().join("state").exists())
            && own_dir(&e.path())
            && e.metadata().and_then(|m| m.modified()).is_ok_and(old)
        {
            let _ = fs::remove_dir_all(e.path());
        }
        let arc = is(READ) || is(TAKEN);
        let ours = (is(PREFIX) || arc) && own_dir(&e.path());
        // without a state it is of an older version, and nobody knows whether it holds changes
        let state = ours.then(|| File::options().read(true).write(true).open(e.path().join("state")).ok()).flatten();
        if let Some(f) = state.filter(|f| f.try_lock().is_ok()) {
            clear(&e.path(), f, arc);
        }
    }
}

/// A folder, no link, and of this user: the temp folder of Linux belongs to everybody.
fn own_dir(p: &Path) -> bool {
    let Ok(m) = fs::symlink_metadata(p) else { return false };
    // SAFETY: the call takes nothing and cannot fail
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
        k.safe(watch::stamp(&k.local)).unwrap();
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
        k.safe(watch::stamp(&local)).unwrap();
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
    fn what_came_out_of_archives_goes_unless_it_holds_changes() {
        let t = tempfile::tempdir().unwrap();
        let taken = |text: &str| {
            let files = arc_dir(TAKEN, Some(t.path())).unwrap();
            fs::create_dir(files.join("sub")).unwrap();
            let copy = files.join("sub/a.txt");
            fs::write(files.join("beside.txt"), "x").unwrap();
            fs::write(&copy, "same").unwrap();
            arc_safe(&copy, watch::stamp(&copy)).unwrap();
            if text != "same" {
                fs::write(&copy, text).unwrap();
            }
            copy
        };
        let read = || {
            let files = arc_dir(READ, Some(t.path())).unwrap();
            fs::write(files.join("copy.zip"), "secret").unwrap();
            files
        };
        let count = || fs::read_dir(t.path()).unwrap().count();
        // in use: another start of the program leaves them alone
        let (_, changed, one) = (taken("same"), taken("changed"), read());
        sweep(t.path(), std::time::Duration::ZERO);
        assert_eq!(count(), 3);
        // the archive was changed, so its copy is of no use any more
        arc_clear(&one);
        assert_eq!(count(), 2);
        // the end of the program
        arc_clear(t.path());
        assert_eq!((count(), fs::read_to_string(&changed).unwrap()), (1, "changed".into()));
        ARCS.lock().unwrap().retain(|(d, _)| !d.starts_with(t.path()));

        // a crash ends the locks, and nothing else happens
        let (_, again, _) = (taken("same"), taken("changed"), read());
        ARCS.lock().unwrap().retain(|(d, _)| !d.starts_with(t.path()));
        // of older versions: copies for reading go after a day, what may hold changes does not
        for prefix in [READ, TAKEN] {
            fs::create_dir(t.path().join(format!("{prefix}old"))).unwrap();
        }
        sweep(t.path(), DAY);
        assert_eq!(count(), 4);
        sweep(t.path(), std::time::Duration::ZERO);
        assert_eq!((count(), changed.exists(), again.exists()), (3, true, true));
    }

    #[test]
    fn copies_of_a_window_go_with_it_or_with_the_next_start() {
        let t = tempfile::tempdir().unwrap();
        let copies = || {
            let c = CopyDir::new(Some(t.path())).unwrap();
            fs::create_dir(c.path().join("l")).unwrap();
            fs::write(c.path().join("l/a.txt"), "secret").unwrap();
            c
        };
        let count = || fs::read_dir(t.path()).unwrap().count();
        // another start leaves what is in use alone, however old it is
        let c = copies();
        sweep(t.path(), std::time::Duration::ZERO);
        assert!(c.path().join("l/a.txt").exists());
        drop(c);
        assert_eq!(count(), 0);
        // a crash ends the lock, and nothing else happens
        std::mem::forget(copies());
        ARCS.lock().unwrap().retain(|(d, _)| !d.starts_with(t.path()));
        assert_eq!(count(), 1);
        sweep(t.path(), DAY);
        assert_eq!(count(), 0);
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

    #[test]
    fn files_on_their_way_go_a_day_after_a_crash() {
        let t = tempfile::tempdir().unwrap();
        // a crash leaves the folder with all that was unpacked
        let left = passing_dir(Some(t.path())).unwrap().keep();
        fs::create_dir_all(left.join("l/sub")).unwrap();
        fs::write(left.join("l/sub/a.txt"), "secret").unwrap();
        sweep(t.path(), DAY);
        assert!(left.join("l/sub/a.txt").exists());
        sweep(t.path(), std::time::Duration::ZERO);
        assert!(!left.exists());
    }
}
