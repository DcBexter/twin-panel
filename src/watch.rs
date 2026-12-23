//! The page "Aktualisieren": the panels are read again when the program comes to the
//! front and when their folders change on the disk.
use super::{egui, fsops, mpsc, App, Arc, Duration, Entry, Instant, Mutex, Panel, Path, PathBuf};
use std::collections::HashSet;
use std::time::SystemTime;

/// How often the folders are looked at. On Linux the system says whether anything happened there, and only then a
/// folder is read (see `notes`).
/// ponytail: Windows reads them every time. A folder it reports on is held open, and then no folder above it can be
/// renamed, by nobody, and no USB disk removed safely: that is worse than a listing a second
pub const POLL: Duration = Duration::from_millis(if cfg!(test) { 30 } else { 1000 });

/// What a folder looks like: a number made from its files, and when something last changed there.
type Pic = (u64, Option<SystemTime>);
/// A folder, whether sizes, times and attributes were looked at, and the picture of it.
type Seen = (PathBuf, bool, Pic);
/// How long a look at both folders took, and what it found.
type Scan = (Duration, [Option<Seen>; 2]);

#[derive(Default)]
pub struct Watch {
    /// whether the window was in front in the last frame; nothing before the first one
    front: Option<bool>,
    seen: [Option<Seen>; 2],
    rx: Option<mpsc::Receiver<Scan>>,
    next: Option<Instant>,
    /// what the system reports; only the thread that scans uses it, for asking about a folder can take long
    notes: Arc<Mutex<notes::Notes>>,
}

impl Watch {
    /// Both sides have a picture taken with or without sizes.
    #[cfg(test)]
    pub fn ready(&self, deep: bool) -> bool {
        self.seen.iter().all(|s| s.as_ref().is_some_and(|s| s.1 == deep))
    }
}

/// What inotify reports about the folders shown. It only spares reading a folder in which nothing happened: whatever is
/// not certain (an unknown file system, another folder at the same path, an error) counts as a change.
#[cfg(all(unix, not(target_os = "macos")))]
mod notes {
    use super::{Duration, Instant, Path, PathBuf, Pic, Seen};
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    /// The file systems of this computer's own disks: ext, btrfs, xfs, tmpfs, f2fs, zfs, bcachefs, fat, exfat, ntfs3,
    /// overlay, jfs. On all others (network, FUSE, /proc) changes can happen without a report.
    const LOCAL: [u32; 12] = [
        0xEF53,
        0x9123_683E,
        0x5846_5342,
        0x0102_1994,
        0xF2F5_2010,
        0x2FC1_2FC1,
        0xCA45_1A4E,
        0x4D44,
        0x2011_BAB0,
        0x7366_746E,
        0x794C_7630,
        0x3153_464A,
    ];
    const EVENTS: u32 = libc::IN_CREATE
        | libc::IN_DELETE
        | libc::IN_MODIFY
        | libc::IN_ATTRIB
        | libc::IN_MOVED_FROM
        | libc::IN_MOVED_TO
        | libc::IN_DELETE_SELF
        | libc::IN_MOVE_SELF
        | libc::IN_ONLYDIR;
    /// Some changes are never reported (a file written through memory, or through a link of its in another folder): a
    /// folder is read once in this time all the same.
    const LONGEST: Duration = Duration::from_secs(30);

    /// A folder being watched: its path, which folder that is, and the number of the watch.
    struct Dir {
        path: PathBuf,
        id: (u64, u64),
        wd: i32,
        /// its last picture, while nothing was reported since, and when it was taken
        seen: Option<(Seen, Instant)>,
    }

    #[derive(Default)]
    pub struct Notes {
        fd: Option<OwnedFd>,
        dirs: Vec<Dir>,
        /// folders read because something may have happened there
        #[cfg(test)]
        pub reads: usize,
    }

    fn id(dir: &Path) -> Option<(u64, u64)> {
        std::fs::metadata(dir).ok().map(|m| (m.dev(), m.ino()))
    }

    fn local(dir: &CString) -> bool {
        // SAFETY: all zeros is a valid value of this plain struct; the path ends with a zero and the call fills `st`
        unsafe {
            let mut st: libc::statfs = std::mem::zeroed();
            libc::statfs(dir.as_ptr(), &mut st) == 0 && LOCAL.contains(&(st.f_type as u32))
        }
    }

    impl Notes {
        fn raw(&mut self) -> Option<i32> {
            if self.fd.is_none() {
                // SAFETY: the call takes a number; the descriptor it gives belongs to nobody else
                self.fd = unsafe {
                    let fd = libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC);
                    (fd >= 0).then(|| OwnedFd::from_raw_fd(fd))
                };
            }
            self.fd.as_ref().map(AsRawFd::as_raw_fd)
        }

        /// Begins to watch a folder. None = it cannot be watched, or it is not certain which folder is watched.
        fn add(&mut self, path: &Path) -> Option<()> {
            let c = CString::new(path.as_os_str().as_bytes()).ok()?;
            let before = id(path)?;
            if !local(&c) {
                return None;
            }
            let fd = self.raw()?;
            // SAFETY: the descriptor is open and the path ends with a zero
            let wd = unsafe { libc::inotify_add_watch(fd, c.as_ptr(), EVENTS) };
            if wd < 0 {
                return None;
            }
            let dir = Dir { path: path.into(), id: before, wd, seen: None };
            if id(path) == Some(before) {
                self.dirs.push(dir);
                return Some(());
            }
            self.end(&dir);
            None
        }

        fn end(&self, dir: &Dir) {
            // two paths can lead to one folder, which has one watch
            if let Some(fd) = self.fd.as_ref().filter(|_| !self.dirs.iter().any(|d| d.wd == dir.wd)) {
                // SAFETY: both numbers came from the system; one that is over already gives an error, no more
                unsafe { libc::inotify_rm_watch(fd.as_raw_fd(), dir.wd) };
            }
        }

        /// Watches no other folders than these any more, and none that is not the one at its path now.
        pub fn keep(&mut self, shown: &[Option<PathBuf>; 2]) {
            let stays = |d: &Dir| shown.contains(&Some(d.path.clone())) && id(&d.path) == Some(d.id);
            let (stay, gone): (Vec<Dir>, Vec<Dir>) = std::mem::take(&mut self.dirs).into_iter().partition(stays);
            self.dirs = stay;
            gone.iter().for_each(|d| self.end(d));
            self.drain();
        }

        /// Takes in all reports there are. Folders with one lose their picture.
        fn drain(&mut self) {
            let Some(fd) = self.fd.as_ref().map(AsRawFd::as_raw_fd) else { return };
            let mut buf = [0u8; 16 << 10];
            loop {
                // SAFETY: the buffer has the length given; the descriptor does not wait
                let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
                let Ok(n @ 1..) = usize::try_from(n) else { return };
                let mut b = &buf[..n];
                // watch, mask, cookie, length of the name behind it
                while let Some((head, rest)) = b.split_first_chunk::<16>() {
                    let word = |i: usize| u32::from_ne_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]);
                    self.report(word(0) as i32, word(4));
                    b = rest.get(word(12) as usize..).unwrap_or_default();
                }
            }
        }

        fn report(&mut self, wd: i32, mask: u32) {
            // too many at once: some were thrown away
            let all = mask & libc::IN_Q_OVERFLOW != 0;
            self.dirs.iter_mut().filter(|d| all || d.wd == wd).for_each(|d| d.seen = None);
            // the folder is gone, or no longer at its path: the watch is worth nothing
            if mask & (libc::IN_IGNORED | libc::IN_UNMOUNT | libc::IN_DELETE_SELF | libc::IN_MOVE_SELF) != 0 {
                let (gone, stay) = std::mem::take(&mut self.dirs).into_iter().partition(|d| d.wd == wd);
                self.dirs = stay;
                let gone: Vec<Dir> = gone;
                gone.iter().for_each(|d| self.end(d));
            }
        }

        /// The picture of a folder: the last one when nothing happened since, else a new one from `read`.
        pub fn picture(&mut self, dir: &Path, deep: bool, read: impl FnOnce() -> Pic) -> Pic {
            let at = |n: &Notes| n.dirs.iter().position(|d| d.path == dir);
            // the watch comes before the reading: what happens meanwhile is reported the next time
            let i = at(self).or_else(|| self.add(dir).and_then(|()| at(self)));
            let last = i.and_then(|i| self.dirs[i].seen.as_ref());
            if let Some((seen, _)) = last.filter(|(s, t)| s.1 == deep && t.elapsed() < LONGEST) {
                return seen.2;
            }
            #[cfg(test)]
            {
                self.reads += 1;
            }
            let pic = read();
            if let Some(i) = i {
                self.dirs[i].seen = Some(((dir.into(), deep, pic), Instant::now()));
            }
            pic
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::fs;

        #[test]
        fn a_folder_is_read_only_after_something_happened_there() {
            let t = tempfile::tempdir().unwrap();
            let p = |n: &str| t.path().join(n);
            fs::create_dir_all(p("d")).unwrap();
            fs::create_dir_all(p("e")).unwrap();
            fs::write(p("d/a"), "a").unwrap();
            let mut n = Notes::default();
            // whether the folder was read
            let mut look = |shown: &str| {
                let shown = [Some(p(shown)), None];
                let before = n.reads;
                n.keep(&shown);
                let dir = shown[0].as_deref().unwrap();
                assert_eq!(n.picture(dir, true, || super::super::picture(dir, true)), super::super::picture(dir, true));
                n.reads > before
            };
            assert!(look("d") && !look("d") && !look("d"));
            for change in [
                &|| fs::write(p("d/b"), "b").unwrap() as (),
                &|| fs::write(p("d/a"), "longer").unwrap(),
                &|| fs::remove_file(p("d/b")).unwrap(),
                // many at once are one reading
                &|| (0..2000).for_each(|i| fs::write(p("d").join(i.to_string()), "").unwrap()),
                // another folder takes the place of the one that was watched
                &|| (fs::rename(p("d"), p("old")).unwrap(), fs::create_dir(p("d")).unwrap()).1,
                &|| fs::write(p("d/new"), "").unwrap(),
                &|| (fs::remove_dir_all(p("d")).unwrap(), fs::create_dir(p("d")).unwrap()).1,
                &|| fs::write(p("d/newer"), "").unwrap(),
                &|| (fs::rename(p("d"), p("old2")).unwrap(), std::os::unix::fs::symlink(p("e"), p("d")).unwrap()).1,
                &|| fs::write(p("e/through a link"), "").unwrap(),
            ] as [&dyn Fn(); 10]
            {
                change();
                assert!(look("d"));
                assert!(!look("d"));
            }
            // what happened while it was not shown is not missed
            assert!(look("e"));
            fs::write(p("e/x"), "").unwrap();
            assert!(look("old") && look("e") && !look("e"));
        }

        #[test]
        fn folders_without_reports_are_read_every_time() {
            let mut n = Notes::default();
            let proc = [Some(PathBuf::from("/proc/self")), Some(PathBuf::from("/no/such/folder"))];
            for _ in 0..3 {
                n.keep(&proc);
                proc.iter().flatten().for_each(|p| _ = n.picture(p, false, || (1, None)));
            }
            assert_eq!((n.reads, n.dirs.len()), (6, 0));
        }
    }
}

/// Systems without reports that can be used: every folder is read each time.
#[cfg(not(all(unix, not(target_os = "macos"))))]
mod notes {
    use super::{Path, PathBuf, Pic};

    #[derive(Default)]
    pub struct Notes;

    impl Notes {
        pub fn keep(&mut self, _shown: &[Option<PathBuf>; 2]) {}

        pub fn picture(&mut self, _dir: &Path, _deep: bool, read: impl FnOnce() -> Pic) -> Pic {
            read()
        }
    }
}

/// A panel that is read from the disk itself: not a server, an archive or the folder tree.
pub fn local(p: &Panel) -> bool {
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

/// The number changes when names come or go; with `deep` also when a size, time or attribute changes.
fn picture(dir: &Path, deep: bool) -> Pic {
    use std::hash::{Hash, Hasher};
    let Ok(rd) = std::fs::read_dir(dir) else {
        return (0, None);
    };
    let last = std::fs::metadata(dir).and_then(|m| m.modified()).ok();
    rd.flatten().fold((1, last), |(sum, mut last): Pic, e| {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        e.file_name().hash(&mut h);
        if deep {
            if let Ok(m) = e.metadata() {
                (m.len(), m.modified().ok(), m.permissions().readonly()).hash(&mut h);
                last = last.max(m.modified().ok());
                #[cfg(windows)]
                std::os::windows::fs::MetadataExt::file_attributes(&m).hash(&mut h);
            }
        }
        (sum.wrapping_add(h.finish()), last)
    })
}

impl App {
    /// Reads one side again; marks and cursor stay. The watcher can put new names below the others
    /// and leaves the counts of the status line and the free room of the head alone unless told otherwise.
    pub fn reread(&mut self, i: usize, watcher: bool) {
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
        if self.x.watch.rx.is_none() && self.x.watch.next.is_none_or(|t| Instant::now() >= t) {
            self.start_scan();
        }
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

    /// The folders that are watched: on the disk, and not on a drive that is left alone.
    fn watched(&self) -> [Option<PathBuf>; 2] {
        let skip = self.set.get("refresh.nicht_auto");
        [0, 1].map(|i| Some(&self.panels[i]).filter(|p| local(p) && !listed(skip, &p.dir)).map(|p| p.dir.clone()))
    }

    /// The pictures a scan found: a folder whose picture changed is read again.
    fn take_found(&mut self, found: [Option<Seen>; 2]) {
        for (i, (f, dir)) in found.into_iter().zip(self.watched()).enumerate() {
            let p = &self.panels[i];
            let Some(f) = f.filter(|f| dir.is_some_and(|d| d == f.0)) else {
                self.x.watch.seen[i] = None;
                continue;
            };
            let changed = match self.x.watch.seen[i].as_ref().filter(|s| s.0 == f.0 && s.1 == f.1) {
                Some(s) => s.2 .0 != f.2 .0,
                // the first picture is younger than the list: what happened in between shows in the times.
                // FAT keeps them to two seconds
                None => p.x.read_at.is_some_and(|t| f.2 .1 > t.checked_sub(Duration::from_secs(2))),
            };
            self.x.watch.seen[i] = Some(f);
            if changed {
                self.reread(i, true);
            }
        }
    }

    /// Starts a scan of the watched folders in a thread of its own, and sets the next time to look.
    fn start_scan(&mut self) {
        let (deep, dirs) = (self.set.on("refresh.auch_bei_aenderungen"), self.watched());
        // a side that is not watched has no picture
        for (seen, _) in self.x.watch.seen.iter_mut().zip(&dirs).filter(|(_, d)| d.is_none()) {
            *seen = None;
        }
        if dirs.iter().any(Option::is_some) {
            let (tx, rx) = mpsc::channel();
            let notes = self.x.watch.notes.clone();
            std::thread::spawn(move || {
                let start = Instant::now();
                let mut notes = notes.lock().unwrap_or_else(|e| e.into_inner());
                notes.keep(&dirs);
                let [a, b] = dirs;
                let same = a == b;
                let mut scan = |dir: PathBuf| {
                    let pic = notes.picture(&dir, deep, || picture(&dir, deep));
                    (dir, deep, pic)
                };
                let left = a.map(&mut scan);
                let right = if same { left.clone() } else { b.map(scan) };
                let _ = tx.send((start.elapsed(), [left, right]));
            });
            self.x.watch.rx = Some(rx);
        }
        self.x.watch.next = Some(Instant::now() + POLL);
    }
}
