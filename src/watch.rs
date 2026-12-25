//! The page "Aktualisieren": the panels are read again when the program comes to the
//! front and when their folders change on the disk.
use super::{egui, fsops, mpsc, tr, App, Arc, Duration, Entry, Instant, Mutex, Ordering, Out, Panel, Path, PathBuf};
use crate::raw::Raw as _;
use std::collections::{HashMap, HashSet};
use std::time::SystemTime;

/// How often the folders are looked at. On Linux the system says whether anything happened there, and only then a
/// folder is read (see `notes`).
/// ponytail: Windows reads them every time. A folder it reports on is held open, and then no folder above it can be
/// renamed, by nobody, and no USB disk removed safely: that is worse than a listing a second
pub const POLL: Duration = Duration::from_millis(if cfg!(test) { 30 } else { 1000 });

/// A folder that is slow to read is looked at less often: the pause after a look is this many times as long. The tests
/// wait for a change, however busy the computer is.
const REST: u32 = if cfg!(test) { 1 } else { 20 };

/// How long an answer of a share counts before it is asked again.
const NET_FRESH: Duration = Duration::from_secs(30);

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
    /// how long the last look took
    took: Duration,
    /// sides whose folder on the network does not answer yet: the folder, and where the answer comes in
    away: [Option<(PathBuf, mpsc::Receiver<fsops::Net>)>; 2],
    /// sides whose folder on the network answers, but takes its time to list
    reading: [Option<Reading>; 2],
    /// a list that came in, for the step that asked for it: the folder, and whether hidden files are in it
    list: Option<(PathBuf, bool, fsops::Listed)>,
    /// what the shares said, and when
    shares: HashMap<PathBuf, (fsops::Net, Instant)>,
    /// what the system reports; only the thread that scans uses it, for asking about a folder can take long
    notes: Arc<Mutex<notes::Notes>>,
}

/// A folder being listed in a thread, for a side that keeps its rows meanwhile.
struct Reading {
    dir: PathBuf,
    /// when the side was read before; read again meanwhile, this list is an old one
    before: Option<SystemTime>,
    watcher: bool,
    rx: mpsc::Receiver<fsops::Listed>,
}

impl Reading {
    /// The side still shows that folder as it was when the reading began.
    fn fits(&self, p: &Panel) -> bool {
        local(p) && p.dir == self.dir && p.x.read_at == self.before
    }
}

/// Waits in a thread for what comes in, until it is stopped.
fn wait<T>(rx: &mpsc::Receiver<T>, stop: &crate::tools::Stop) -> Option<T> {
    while !stop.load(Ordering::Relaxed) {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            got => return got.ok(),
        }
    }
    None
}

impl Watch {
    /// Side `i` waits for a folder on the network.
    pub fn is_away(&self, i: usize) -> bool {
        self.away[i].is_some()
    }

    /// The pause after a look that took this long. One slow look alone is no reason: the disk may have been asleep.
    fn rest(&mut self, took: Duration) -> Duration {
        took.min(std::mem::replace(&mut self.took, took)) * REST
    }

    /// The folder of side `i` is being listed; its rows come later.
    pub fn reads(&self, i: usize) -> bool {
        self.reading[i].is_some()
    }

    /// What stands in the empty list of side `i` meanwhile.
    pub fn hint(&self, i: usize, de: bool) -> Option<&'static str> {
        if self.is_away(i) {
            return Some(tr(
                de,
                "Kein Zugriff auf den Netzwerkordner. Er wird gelesen, sobald er erreichbar ist.",
                "No access to the network folder. It is read as soon as it can be reached.",
            ));
        }
        self.reads(i).then(|| tr(de, "Der Netzwerkordner wird gelesen...", "Reading the network folder..."))
    }

    /// Hands over the list that came in, if it is that of `dir`.
    pub fn listed(&mut self, dir: &Path, hidden: bool) -> Option<fsops::Listed> {
        self.list.take().filter(|l| l.0 == dir && l.1 == hidden).map(|l| l.2)
    }

    /// The two sides change places.
    pub fn swap(&mut self) {
        self.away.swap(0, 1);
        self.reading.swap(0, 1);
    }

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

/// The share a folder is in, or its drive.
fn share(dir: &Path) -> PathBuf {
    #[cfg(all(unix, not(target_os = "macos")))]
    return crate::disks::root_of(dir);
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    dir.ancestors().last().unwrap_or(dir).to_path_buf()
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
        if watcher && self.panels[i].branch && self.panels[i].entries.len() >= fsops::BRANCH_FIRST {
            return; // reading a big tree again takes a while: only on request
        }
        // it is being read: begun anew each time it would never come to an end
        if self.x.watch.reading[i].as_ref().is_some_and(|r| r.fits(&self.panels[i])) || !self.answers(i) {
            return;
        }
        if let Some(list) = self.list_side(i, watcher) {
            self.reread_from(i, watcher, list);
        }
    }

    /// The list of side `i`, if a thread is to read it: that of a folder on the network. None: it takes its time. Then
    /// the side keeps the rows it has, and gets the new ones once they are there.
    pub fn list_side(&mut self, i: usize, watcher: bool) -> Option<Option<fsops::Listed>> {
        let p = &self.panels[i];
        if !local(p) || p.branch || !fsops::on_net(&p.dir) {
            return Some(None);
        }
        let rx = fsops::list_apart(&p.dir, self.hidden);
        if let Ok(list) = rx.recv_timeout(fsops::NET_WAIT) {
            return Some(Some(list));
        }
        self.x.watch.reading[i] = Some(Reading { dir: p.dir.clone(), before: p.x.read_at, watcher, rx });
        None
    }

    fn reread_from(&mut self, i: usize, watcher: bool, list: Option<fsops::Listed>) {
        let on = |k: &str| self.set.on(k);
        let (at_end, foot, head) = (
            on("refresh.neue_dateien_am"),
            on("refresh.fusszeile_anpassen_totale"),
            on("refresh.kopfzeile_anpassen_freier"),
        );
        let hidden = self.hidden;
        let under = self.under();
        let p = &mut self.panels[i];
        let names = |p: &Panel, marked: bool| -> HashSet<String> {
            p.entries.iter().filter(|e| e.selected || !marked).map(|e| e.name.clone()).collect()
        };
        let marked = names(p, true);
        let old = (watcher && at_end).then(|| names(p, false));
        let totals = (watcher && !foot).then(|| p.x.totals.unwrap_or_else(|| p.entries.counts().0));
        let vol = p.vol.clone();
        if p.load(hidden, None, list).is_err() {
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
        self.rename_stays(under);
    }

    /// What the share of `dir` said lately; asked now, it gets a moment for its answer. Without one: where it comes in.
    fn net_says(&mut self, dir: &Path) -> Result<fsops::Net, mpsc::Receiver<fsops::Net>> {
        let known = self.x.watch.shares.get(&share(dir)).filter(|(_, at)| at.elapsed() < NET_FRESH);
        if let Some((is, _)) = known {
            return Ok(*is);
        }
        let rx = fsops::ask_net(dir);
        match rx.recv_timeout(fsops::NET_WAIT) {
            Ok(is) if is != fsops::Net::Away => {
                self.net_said(dir, is);
                Ok(is)
            }
            Ok(is) => Ok(is),
            Err(_) => Err(rx),
        }
    }

    /// Keeps an answer. What is done next reads the folder without asking again, however slow the network is.
    fn net_said(&mut self, dir: &Path, is: fsops::Net) {
        self.x.watch.shares.insert(share(dir), (is, Instant::now()));
    }

    /// True: `dir` is on the network and takes its time to answer or to list. The window shows that it waits and offers
    /// to give up; `then` runs when all is there. Behind other work it cannot wait: then it is an error. False: it can
    /// be read now, and going there in this very step finds the list.
    pub fn waits_for(&mut self, dir: &Path, then: impl FnOnce(&mut App) + Send + 'static) -> bool {
        self.waits(dir, true, then)
    }

    /// `lists`: the list of the folder is wanted, not only the answer.
    pub fn waits(&mut self, dir: &Path, lists: bool, then: impl FnOnce(&mut App) + Send + 'static) -> bool {
        if !crate::fsops::on_net(dir) {
            return false;
        }
        let (start, hidden) = (Instant::now(), self.hidden);
        let (mut got, rx) = match self.net_says(dir) {
            Ok(is) => (Some(is), None),
            Err(rx) => (None, Some(rx)),
        };
        let mut list = None;
        if got.is_some_and(|is| is != fsops::Net::Away) {
            if !lists || got == Some(fsops::Net::Refused) {
                return false;
            }
            list = self.list_coming(dir, start);
            if list.is_none() {
                return false;
            }
        }
        let away = tr(self.de, "Der Netzwerkordner antwortet nicht.", "The network folder does not respond.");
        let away = format!("{}\n{away}", dir.text());
        if self.busy.is_some() {
            self.error(away);
            return true;
        }
        let dir = dir.to_path_buf();
        self.spawn_reading(tr(self.de, "Netzwerkordner öffnen", "Opening network folder"), move |stop, note| {
            crate::work::say(note, dir.text());
            if let Some(rx) = rx {
                got = wait(&rx, stop);
            }
            let list = match got {
                Some(fsops::Net::Answers) if lists => {
                    wait(&list.unwrap_or_else(|| fsops::list_apart(&dir, hidden)), stop)
                }
                _ => None,
            };
            match got.filter(|_| !stop.load(Ordering::Relaxed)) {
                None => Out::Msg(String::new(), String::new(), false),
                Some(fsops::Net::Away) => Out::Err(away),
                Some(is) => Out::Then(Box::new(move |app: &mut App| {
                    app.net_said(&dir, is);
                    app.x.watch.list = list.map(|l| (dir, hidden, l));
                    then(app);
                })),
            }
        });
        true
    }

    /// Has `dir` listed for the step that began at `start`. None: the list is there; else where it comes in.
    fn list_coming(&mut self, dir: &Path, start: Instant) -> Option<mpsc::Receiver<fsops::Listed>> {
        let hidden = self.hidden;
        if self.x.watch.list.as_ref().is_some_and(|l| l.0 == dir && l.1 == hidden) {
            return None;
        }
        let rx = fsops::list_apart(dir, hidden);
        // behind other work the window itself waits for the list
        let most = if self.busy.is_some() { Duration::MAX } else { fsops::NET_WAIT };
        let Ok(l) = rx.recv_timeout(most.saturating_sub(start.elapsed())) else { return Some(rx) };
        self.x.watch.list = Some((dir.to_path_buf(), hidden, l));
        None
    }

    /// Whether the folder of side `i` can be read now. If it is on the network and cannot, the side keeps the rows it
    /// has, and is read as soon as the answer is there.
    pub fn answers(&mut self, i: usize) -> bool {
        (self.x.watch.away[i], self.x.watch.reading[i]) = (None, None);
        let p = &self.panels[i];
        if p.remote.is_some() || !crate::fsops::on_net(&p.dir) {
            return true;
        }
        let dir = p.dir.clone();
        // a refusal is not kept: the person may have logged in since
        self.x.watch.shares.retain(|_, (is, _)| *is == fsops::Net::Answers);
        let rx = match self.net_says(&dir) {
            Ok(fsops::Net::Answers) => return true,
            Ok(fsops::Net::Away) => fsops::ask_net(&dir),
            // asked again when the window comes to the front
            Ok(fsops::Net::Refused) => mpsc::channel().1,
            Err(rx) => rx,
        };
        self.x.watch.away[i] = Some((dir, rx));
        false
    }

    /// Shows the lists that came in later, and reads the sides whose folder on the network answers at last.
    fn take_back(&mut self, ctx: &egui::Context) {
        for i in 0..2 {
            if let Some(r) = self.x.watch.reading[i].take().filter(|r| r.fits(&self.panels[i])) {
                match r.rx.try_recv() {
                    Ok(list) => self.reread_from(i, r.watcher, Some(list)),
                    Err(mpsc::TryRecvError::Disconnected) => {}
                    Err(mpsc::TryRecvError::Empty) => {
                        self.x.watch.reading[i] = Some(r);
                        ctx.request_repaint_after(Duration::from_millis(50));
                    }
                }
                continue;
            }
            let p = &self.panels[i];
            let Some((dir, rx)) = &self.x.watch.away[i] else { continue };
            if *dir != p.dir || p.remote.is_some() {
                self.x.watch.away[i] = None;
                continue;
            }
            match rx.try_recv() {
                Ok(fsops::Net::Answers) => {
                    let dir = dir.clone();
                    self.net_said(&dir, fsops::Net::Answers);
                    self.reread(i, false);
                }
                Err(mpsc::TryRecvError::Disconnected) => {}
                _ => ctx.request_repaint_after(Duration::from_millis(500)),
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
        // whoever wanted it has it: later it would be an old one
        self.x.watch.list = None;
        if !working {
            self.take_back(ctx);
        }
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
                let rest = self.x.watch.rest(took);
                self.x.watch.next = self.x.watch.next.max(Some(Instant::now() + rest));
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
        let on = |k: &str| self.set.on(k);
        let behind = !self.x.watch_off && on("refresh.refresh_beim_erzeugen") && !on("refresh.im_hintergrund_nicht");
        let kept = self.watched().map(|d| behind && d.is_some());
        for i in 0..2 {
            if !local(&self.panels[i]) || listed(self.set.get("refresh.nicht_lesen"), &self.panels[i].dir) {
                continue;
            }
            if kept[i] || self.x.watch.reads(i) {
                self.reread(i, false);
            } else {
                self.reread_unwatched(i);
            }
        }
        self.x.watch.seen = Default::default();
    }

    /// Nobody watched the folder of side `i` for a while: nothing is done with rows that old. A slow one shows none
    /// until it is read.
    fn reread_unwatched(&mut self, i: usize) {
        if !self.answers(i) {
            return;
        }
        // a window in front or a new name being typed works with the rows: then the window waits
        let used = self.rename.is_some() || !matches!(self.dlg, super::Dlg::None);
        match if used { Some(None) } else { self.list_side(i, false) } {
            Some(list) => self.reread_from(i, false, list),
            None => self.panels[i].hide_rows(),
        }
    }

    /// The folders that are watched: on the disk, and not on a drive that is left alone.
    fn watched(&self) -> [Option<PathBuf>; 2] {
        let skip = self.set.get("refresh.nicht_auto");
        [0, 1].map(|i| {
            let waits = self.x.watch.is_away(i) || self.x.watch.reads(i);
            let fits = |p: &&Panel| local(p) && !listed(skip, &p.dir) && !waits;
            Some(&self.panels[i]).filter(fits).map(|p| p.dir.clone())
        })
    }

    /// The pictures a scan found: a folder whose picture changed is read again.
    fn take_found(&mut self, found: [Option<Seen>; 2]) {
        for (i, (f, dir)) in found.into_iter().zip(self.watched()).enumerate() {
            let p = &self.panels[i];
            // none of a side that was being read when the scan began: the one before stays to compare with
            let Some(f) = f.filter(|f| dir.is_some_and(|d| d == f.0)) else { continue };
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
        // a side that is not watched has no picture; one that is only being read keeps its own
        for (i, dir) in dirs.iter().enumerate() {
            if dir.is_none() && !self.x.watch.reads(i) {
                self.x.watch.seen[i] = None;
            }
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

#[test]
fn only_a_second_slow_look_in_a_row_makes_a_pause() {
    let (mut w, slow, fast) = (Watch::default(), Duration::from_secs(10), Duration::from_millis(1));
    let pauses = [slow, fast, slow, slow, fast].map(|took| w.rest(took));
    assert_eq!(pauses, [Duration::ZERO, fast * REST, fast * REST, slow * REST, fast * REST]);
}

#[cfg(all(test, windows))]
mod tests {
    use crate::e2e::Rig;
    use crate::egui::accesskit::Role;
    use crate::fsops::{self, Net};
    use std::path::{Path, PathBuf};

    /// A folder on the network that does not answer: the window neither waits nor forgets it.
    #[test]
    fn a_network_folder_that_is_away_is_waited_for() {
        let away = PathBuf::from(r"\\127.0.0.2\not-shared\folder");
        assert!(!fsops::there(&away) && fsops::worth_a_try(&away) && !fsops::worth_a_try(Path::new(r"C:\not here")));
        let mut r = Rig::plain("netaway", &[("a.txt", "a")]);
        r.app.goto(0, away.clone(), None, None);
        r.wait();
        assert!(r.info().1.contains("antwortet nicht"), "{:?}", r.info());
        assert_eq!((r.dir(0), r.names(0)), (r.base.clone(), vec!["..", "a.txt"]));
        r.said();

        // a second one while the first is still asked: the window stays free all the same
        let start = std::time::Instant::now();
        r.app.goto(0, away.clone(), None, None);
        r.app.goto(1, PathBuf::from(r"\\127.0.0.3\not-shared"), None, None);
        assert!(start.elapsed() < std::time::Duration::from_secs(5) && r.app.busy.is_some());
        assert!(r.info().1.contains("127.0.0.3") && r.info().1.contains("antwortet nicht"), "{:?}", r.info());
        r.wait();
        r.said();
        assert_eq!((r.dir(0), r.dir(1)), (r.base.clone(), r.base.clone()));

        // as after a start: the folder of the last time stays, and so does the other side
        r.app.panels[0] = crate::Panel::unloaded(away.clone());
        r.app.reload();
        r.settle();
        let waits = |r: &Rig| r.labels(Role::Label).iter().any(|l| l.contains("sobald er erreichbar ist"));
        assert!(waits(&r) && r.dir(0) == away && r.names(1) == ["..", "a.txt"]);

        // a new tab for it does not show the rows of the folder before
        let tab = r.app.tab_for(1, away.clone());
        r.app.tab_add(1, tab, true);
        r.settle();
        assert_eq!((r.dir(1), r.names(1)), (away.clone(), vec![]));
        r.app.tab_switch(1, 0);

        // it answers; what is read then is a folder here, which stands for the one that came back
        let (tx, rx) = std::sync::mpsc::channel();
        r.app.panels[0].dir = r.base.clone();
        r.app.x.watch.away[0] = Some((r.base.clone(), rx));
        r.settle();
        assert!(waits(&r) && r.names(0).is_empty());
        tx.send(Net::Answers).unwrap();
        r.settle();
        assert!(!waits(&r) && r.names(0) == ["..", "a.txt"]);
    }

    /// The folder `name` of the test by way of the share Windows makes of the system's drive, if it lets us in.
    fn shared(r: &Rig, name: &str) -> Option<PathBuf> {
        let base = r.p(name).display().to_string();
        Some(PathBuf::from(format!(r"\\localhost\{}$\{}", &base[..1], &base[3..]))).filter(|p| p.is_dir())
    }

    /// What goes on after a folder is open does so on a slow share too: found files are shown as such, and the other
    /// panel comes along without a new tab for its locked one, until it has no such folder.
    #[test]
    fn what_follows_a_slow_network_folder_waits_for_it() {
        let mut r = Rig::plain(
            "netnext",
            &[("here/both/a.txt", "a"), ("here/one/a.txt", "a"), ("far/both/b.txt", "b"), ("far/c.txt", "c")],
        );
        let Some(far) = shared(&r, "far") else { return };
        fsops::NET_SLOW.set(std::time::Duration::from_millis(600));
        r.app.feed(1, vec![far.join("both").join("b.txt"), far.join("c.txt")]);
        r.wait();
        assert_eq!((r.app.panels[1].branch, r.names(1)), (true, vec!["..", r"both\b.txt", "c.txt"]));

        r.go(0, "here");
        r.app.goto(1, far.clone(), None, None);
        (r.app.panels[1].x.lock, r.app.x.sync_cd) = (1, true);
        r.app.x.watch.shares.clear();
        r.app.goto(0, r.p("here/both"), None, None);
        assert_eq!(r.dir(1), far);
        r.wait();
        assert_eq!((r.dir(1), r.app.tabs[1].len(), r.app.x.sync_cd), (far.join("both"), 0, true));
        r.app.goto(0, r.p("here"), None, None);
        assert_eq!(r.dir(1), far);
        r.app.x.watch.shares.clear();
        r.app.goto(0, r.p("here/one"), None, None);
        r.wait();
        assert_eq!((r.dir(1), r.app.x.sync_cd), (far, false));
    }

    /// Looks again and again until `ok`: on a busy computer the share itself can take its time, on top of `NET_SLOW`.
    fn until(mut ok: impl FnMut() -> bool) {
        let start = std::time::Instant::now();
        while !ok() && start.elapsed() < std::time::Duration::from_secs(5) {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// A share that takes longer for every answer than the window waits: all ways into it still lead there, the window
    /// stays free meanwhile, and reading again brings the rows.
    #[test]
    fn a_slow_network_folder_opens_all_the_same() {
        let mut r = Rig::plain("netslow", &[("sub/a.txt", "a")]);
        let Some(far) = shared(&r, "sub") else { return };
        fsops::NET_SLOW.set(std::time::Duration::from_millis(600));
        type Way = fn(&mut crate::App, &Path);
        let ways: [Way; 4] = [
            |app, p| app.goto(0, p.to_path_buf(), None, None),
            |app, p| app.go_spot(0, p),
            |app, p| app.open_place(0, &p.display().to_string()),
            |app, p| app.run_line(&p.display().to_string()),
        ];
        // names are only offered while typing when the share answers at once
        let offered = |p: &Path| crate::complete::completions(&format!(r"{}\", p.display()), p).1;
        assert_eq!(offered(&far), [""; 0]);
        fsops::NET_SLOW.set(std::time::Duration::ZERO);
        let mut names = Vec::new();
        until(|| {
            names = offered(&far);
            !names.is_empty()
        });
        assert_eq!(names, ["a.txt"]);
        fsops::NET_SLOW.set(std::time::Duration::from_millis(600));
        for way in ways {
            r.go(0, "");
            r.app.x.watch.shares.clear();
            let start = std::time::Instant::now();
            way(&mut r.app, &far);
            assert!(start.elapsed() < std::time::Duration::from_millis(590) && r.app.busy.is_some());
            r.wait();
            assert_eq!((r.dir(0), r.names(0)), (far.clone(), vec!["..", "a.txt"]));
        }
        // read again after a pause: the rows stay, and the new one comes with the answer
        r.app.x.watch.shares.clear();
        std::fs::write(r.p("sub/b.txt"), "b").unwrap();
        r.app.reload();
        assert!(r.app.x.watch.is_away(0) && r.names(0) == ["..", "a.txt"]);
        until(|| {
            r.settle();
            r.names(0).len() == 3
        });
        assert_eq!(r.names(0), ["..", "a.txt", "b.txt"]);
        // no such share: the system says so, it is not taken for one that does not answer
        r.app.goto(0, PathBuf::from(r"\\localhost\no-such-share\x"), None, None);
        r.wait();
        assert!(!r.info().1.is_empty() && !r.info().1.contains("antwortet nicht"), "{:?}", r.info());
    }
}

/// The time and the size of a file, to see that it was changed.
pub type Stamp = Option<(std::time::SystemTime, u64)>;

pub fn stamp(p: &Path) -> Stamp {
    let m = std::fs::metadata(p).ok()?;
    Some((m.modified().ok()?, m.len()))
}
