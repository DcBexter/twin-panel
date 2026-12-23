//! The page "Aktualisieren": the panels are read again when the program comes to the
//! front and when their folders change on the disk.
use super::{egui, fsops, mpsc, App, Duration, Entry, Instant, Panel, Path, PathBuf};
use std::collections::HashSet;

/// ponytail: the folders are looked at again and again instead of the system reporting changes;
/// the system's change notices are the upgrade when a second is too slow or costs too much
pub const POLL: Duration = Duration::from_millis(if cfg!(test) { 30 } else { 1000 });

/// A folder, whether sizes, times and attributes were looked at, and the picture of it.
type Seen = (PathBuf, bool, u64);
/// How long a look at both folders took, and what it found.
type Scan = (Duration, [Option<Seen>; 2]);

#[derive(Default)]
pub struct Watch {
    /// whether the window was in front in the last frame; nothing before the first one
    front: Option<bool>,
    seen: [Option<Seen>; 2],
    rx: Option<mpsc::Receiver<Scan>>,
    next: Option<Instant>,
    notes: notify::Notes,
    /// a change was reported since the last scan started
    dirty: bool,
}

impl Watch {
    /// Both sides have a picture taken with or without sizes.
    #[cfg(test)]
    pub fn ready(&self, deep: bool) -> bool {
        self.seen.iter().all(|s| s.as_ref().is_some_and(|s| s.1 == deep))
    }

    /// A side is settled when nothing is shown there, or its folder is reported by the system and its picture is current.
    fn settled(&self, i: usize, dir: Option<&PathBuf>, cover: bool, deep: bool) -> bool {
        match (dir, &self.seen[i]) {
            (None, seen) => seen.is_none(),
            (Some(d), Some(s)) => cover && s.0 == *d && s.1 == deep,
            (Some(_), None) => false,
        }
    }
}

/// Linux: inotify reports changes in the watched folders, so they are read again only then. Network and
/// virtual file systems, and every error, keep to the timer. ponytail: no names are read from the events;
/// one change reads both sides again
#[cfg(all(unix, not(target_os = "macos")))]
mod notify {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::{Path, PathBuf};

    /// Magic numbers of file systems whose changes made elsewhere do not reach inotify: NFS, SMB, CIFS, FUSE, 9p.
    const NOT_LOCAL: [i64; 6] = [0x6969, 0x517B, 0xFE53_4D42, 0xFF53_4D42, 0x6573_5546, 0x0102_1997];
    const EVENTS: u32 = libc::IN_CREATE
        | libc::IN_DELETE
        | libc::IN_MODIFY
        | libc::IN_ATTRIB
        | libc::IN_CLOSE_WRITE
        | libc::IN_MOVED_FROM
        | libc::IN_MOVED_TO
        | libc::IN_DELETE_SELF
        | libc::IN_MOVE_SELF;

    #[derive(Default)]
    pub struct Notes {
        fd: Option<OwnedFd>,
        watched: Vec<(PathBuf, i32)>,
    }

    fn not_local(dir: &Path) -> bool {
        let Ok(c) = CString::new(dir.as_os_str().as_bytes()) else { return true };
        // SAFETY: all zeros is a valid value of this plain struct, and the call fills it in
        let mut st: libc::statfs = unsafe { std::mem::zeroed() };
        // SAFETY: the path is a valid C string and `st` is a valid buffer for the call
        if unsafe { libc::statfs(c.as_ptr(), &mut st) } != 0 {
            return true;
        }
        NOT_LOCAL.contains(&st.f_type)
    }

    impl Notes {
        fn raw(&self) -> Option<i32> {
            self.fd.as_ref().map(AsRawFd::as_raw_fd)
        }

        fn init(&mut self) -> Option<i32> {
            if self.fd.is_none() {
                // SAFETY: a plain system call without pointers; a new descriptor is owned from here on
                let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
                if fd < 0 {
                    return None;
                }
                // SAFETY: `fd` was just returned by the system and is open
                self.fd = Some(unsafe { OwnedFd::from_raw_fd(fd) });
            }
            self.raw()
        }

        fn add(&mut self, dir: &Path) -> Option<i32> {
            let fd = self.init()?;
            let c = CString::new(dir.as_os_str().as_bytes()).ok()?;
            // SAFETY: the path is a valid C string for the duration of the call
            let wd = unsafe { libc::inotify_add_watch(fd, c.as_ptr(), EVENTS) };
            if wd < 0 {
                return None;
            }
            self.watched.push((dir.to_path_buf(), wd));
            Some(wd)
        }

        /// Watches the folders shown (None: not shown) and says, per side, whether the system reports its changes.
        pub fn sync(&mut self, dirs: [Option<&Path>; 2]) -> [bool; 2] {
            let want = dirs.map(|d| d.filter(|p| !not_local(p)));
            let shown = |p: &Path| want.contains(&Some(p));
            let (keep, gone): (Vec<_>, Vec<_>) =
                std::mem::take(&mut self.watched).into_iter().partition(|(p, _)| shown(p));
            self.watched = keep;
            if let Some(fd) = self.raw() {
                for (_, wd) in gone {
                    // SAFETY: the descriptor and the watch number belong to this struct
                    unsafe { libc::inotify_rm_watch(fd, wd) };
                }
            }
            let mut cover = [false; 2];
            for (i, d) in want.iter().enumerate() {
                let Some(d) = d else { continue };
                let known = self.watched.iter().find(|(p, _)| p == d).map(|w| w.1);
                cover[i] = known.or_else(|| self.add(d)).is_some();
            }
            cover
        }

        /// Whether anything happened in a watched folder since the last call.
        pub fn drain(&mut self) -> bool {
            let Some(fd) = self.raw() else { return false };
            let mut buf = [0u8; 4096];
            let mut any = false;
            loop {
                // SAFETY: the buffer is valid for its whole length; the descriptor is not blocking
                let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
                if n <= 0 {
                    return any;
                }
                any = true;
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::Notes;

        #[test]
        fn a_change_in_a_shown_folder_is_reported_and_quiet_otherwise() {
            let dir = tempfile::tempdir().unwrap();
            let mut n = Notes::default();
            assert_eq!(n.sync([Some(dir.path()), None]), [true, false]);
            assert!(!n.drain());
            std::fs::write(dir.path().join("a.txt"), "a").unwrap();
            std::fs::write(dir.path().join("b.txt"), "b").unwrap();
            assert!(n.drain());
            assert!(!n.drain());
            // the same folder on both sides is watched once and drops out when no longer shown
            assert_eq!(n.sync([Some(dir.path()), Some(dir.path())]), [true, true]);
            assert_eq!(n.sync([None, None]), [false, false]);
            // removing a watch queues one ignored notice, which is not a change
            n.drain();
            std::fs::write(dir.path().join("c.txt"), "c").unwrap();
            assert!(!n.drain());
        }
    }
}

/// Other systems: no change reports yet, every folder is looked at on the timer.
#[cfg(not(all(unix, not(target_os = "macos"))))]
mod notify {
    use std::path::Path;

    #[derive(Default)]
    pub struct Notes;

    impl Notes {
        pub fn sync(&mut self, _dirs: [Option<&Path>; 2]) -> [bool; 2] {
            [false; 2]
        }

        pub fn drain(&mut self) -> bool {
            false
        }
    }
}

/// A panel that is read from the disk itself: not a server, an archive or the folder tree.
fn local(p: &Panel) -> bool {
    p.remote.is_none() && p.zip.is_none() && p.tree.is_none()
}

/// Whether a list of drives names where this folder is: letters, a "\" for network paths, a "*" for everything.
/// ponytail: where drives have no letters only the "*" says anything
pub fn listed(spec: &str, dir: &Path) -> bool {
    let s = dir.to_string_lossy();
    if s.starts_with("\\\\") && !s.starts_with("\\\\?\\") {
        return spec.contains(['\\', '*']);
    }
    let m = fsops::letters(spec);
    m == u32::MAX || fsops::letter(dir).is_some_and(|l| m >> l & 1 == 1)
}

/// A number that changes when names come or go; with `deep` also when a size, time or attribute changes.
fn picture(dir: &Path, deep: bool) -> u64 {
    use std::hash::{Hash, Hasher};
    let Ok(rd) = std::fs::read_dir(dir) else {
        return 0;
    };
    rd.flatten().fold(1, |sum: u64, e| {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        e.file_name().hash(&mut h);
        if deep {
            if let Ok(m) = e.metadata() {
                (m.len(), m.modified().ok(), m.permissions().readonly()).hash(&mut h);
                #[cfg(windows)]
                std::os::windows::fs::MetadataExt::file_attributes(&m).hash(&mut h);
            }
        }
        sum.wrapping_add(h.finish())
    })
}

impl App {
    /// Reads one side again; marks and cursor stay. The watcher can put new names below the others
    /// and leaves the counts of the status line and the free room of the head alone unless told otherwise.
    fn reread(&mut self, i: usize, watcher: bool) {
        let on = |k: &str| self.set.on(k);
        let (at_end, foot, head) = (
            on("refresh.neue_dateien_am"),
            on("refresh.fusszeile_anpassen_totale"),
            on("refresh.kopfzeile_anpassen_freier"),
        );
        let hidden = self.hidden;
        let p = &mut self.panels[i];
        if watcher && p.branch && p.entries.len() >= fsops::BRANCH_FIRST {
            return; // reading a big tree again takes a while: only on request
        }
        let names = |p: &Panel, marked: bool| -> HashSet<String> {
            p.entries.iter().filter(|e| e.selected || !marked).map(|e| e.name.clone()).collect()
        };
        let marked = names(p, true);
        let old = (watcher && at_end).then(|| names(p, false));
        let totals = (watcher && !foot).then(|| p.x.totals.unwrap_or_else(|| p.entries.counts().0));
        let vol = p.vol.clone();
        if p.load(hidden, None).is_err() {
            // the folder is gone: the usual way up
            return self.reload();
        }
        if !marked.is_empty() {
            for e in &mut p.entries {
                e.selected = marked.contains(&e.name);
            }
        }
        if watcher {
            if let Some(old) = old {
                let keep = p.cur().map(|e| e.name.clone());
                let (mut known, new): (Vec<Entry>, Vec<Entry>) =
                    std::mem::take(&mut p.entries).into_rows().into_iter().partition(|e| old.contains(&e.name));
                known.extend(new);
                p.entries = known.into();
                p.cursor = keep.and_then(|k| p.entries.iter().position(|e| e.name == k)).unwrap_or(p.cursor);
            }
            p.x.totals = totals;
            if !head {
                p.vol = vol;
            }
        }
    }

    /// Once a frame. `focused`: the window is in front.
    /// Servers, archives and the folder tree are left alone: they are read again on request only.
    pub fn watch_frame(&mut self, ctx: &egui::Context, focused: bool) {
        let working = self.job.is_some() || self.busy.is_some();
        if focused && self.x.watch.front == Some(false) && !working {
            self.reread_on_focus();
        }
        self.x.watch.front = Some(focused);
        if self.x.watch_off || !self.set.on("refresh.refresh_beim_erzeugen") {
            self.x.watch.seen = Default::default();
            return;
        }
        ctx.request_repaint_after(POLL);
        if working || (!focused && self.set.on("refresh.im_hintergrund_nicht")) {
            return;
        }
        match self.x.watch.rx.as_ref().map(|rx| rx.try_recv()) {
            Some(Ok((took, found))) => {
                // a folder that is slow to read is looked at less often: at most a twentieth of the time goes into it
                self.x.watch.next = self.x.watch.next.max(Some(Instant::now() + took * 20));
                self.x.watch.rx = None;
                self.take_found(found);
            }
            Some(Err(mpsc::TryRecvError::Disconnected)) => self.x.watch.rx = None,
            _ => {}
        }
        let dirs = self.watched();
        let cover = self.x.watch.notes.sync(dirs.each_ref().map(Option::as_deref));
        self.x.watch.dirty |= self.x.watch.notes.drain();
        let deep = self.set.on("refresh.auch_bei_aenderungen");
        let settled = (0..2).all(|i| self.x.watch.settled(i, dirs[i].as_ref(), cover[i], deep));
        if self.x.watch.rx.is_none() && self.x.watch.next.is_none_or(|t| Instant::now() >= t) {
            if settled && !self.x.watch.dirty {
                self.x.watch.next = Some(Instant::now() + POLL);
            } else {
                self.start_scan(dirs, deep);
            }
        }
    }

    /// The folders that are watched: local, and not named as left alone.
    fn watched(&self) -> [Option<PathBuf>; 2] {
        let skip = self.set.get("refresh.nicht_auto");
        [0, 1].map(|i| Some(&self.panels[i]).filter(|p| local(p) && !listed(skip, &p.dir)).map(|p| p.dir.clone()))
    }

    /// The panels that are watched and local are read again when the window comes to the front.
    fn reread_on_focus(&mut self) {
        for i in 0..2 {
            if local(&self.panels[i]) && !listed(self.set.get("refresh.nicht_lesen"), &self.panels[i].dir) {
                self.reread(i, false);
            }
        }
        self.x.watch.seen = Default::default();
    }

    /// The pictures a scan found: a folder whose picture changed is read again.
    fn take_found(&mut self, found: [Option<Seen>; 2]) {
        for (i, f) in found.into_iter().enumerate() {
            let p = &self.panels[i];
            let Some(f) = f.filter(|f| local(p) && p.dir == f.0) else {
                self.x.watch.seen[i] = None;
                continue;
            };
            let changed = self.x.watch.seen[i].as_ref().is_some_and(|s| s.0 == f.0 && s.1 == f.1 && s.2 != f.2);
            self.x.watch.seen[i] = Some(f);
            if changed {
                self.reread(i, true);
            }
        }
    }

    /// Starts a scan of the watched folders in a thread of its own, and sets the next time to look.
    fn start_scan(&mut self, dirs: [Option<PathBuf>; 2], deep: bool) {
        self.x.watch.dirty = false;
        // a side that is not watched has no picture
        for (seen, _) in self.x.watch.seen.iter_mut().zip(&dirs).filter(|(_, d)| d.is_none()) {
            *seen = None;
        }
        if dirs.iter().any(Option::is_some) {
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let start = Instant::now();
                let [a, b] = dirs;
                let same = a == b;
                let scan = |dir: PathBuf| {
                    let hash = picture(&dir, deep);
                    (dir, deep, hash)
                };
                let left = a.map(scan);
                let right = if same { left.clone() } else { b.map(scan) };
                let _ = tx.send((start.elapsed(), [left, right]));
            });
            self.x.watch.rx = Some(rx);
        }
        self.x.watch.next = Some(Instant::now() + POLL);
    }
}
