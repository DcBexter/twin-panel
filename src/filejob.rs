//! Copying, moving and deleting beside the window: neither a big file nor a huge tree nor a slow drive stops it.
//! The job (`fsops::Job`) decides and asks; what takes time runs here, one piece at a time, in a thread.
#[cfg(windows)]
use super::wide;
use super::{
    copy_link, count_until, dir_mode, free_name, get_attrs, mech, oe, persist_new, same_dev, set_attrs, set_mtime,
    special, vol_info,
};
use super::{
    fs, io, AtomicBool, Duration, HashSet, Instant, JobConf, OsString, Path, PathBuf, Plan, Read, SystemTime, Task,
    Write,
};
#[cfg(test)]
use super::{walk, Command, Job};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{mpsc, Arc, Mutex};

pub(super) const ITSELF: &str = "cannot be copied or moved into itself";
pub(super) const SAME: &str = "source and target are the same file";
const DIFFERS: &str = "the copy differs from the original";
const CHANGED: &str = "the original was changed while it was copied; it stays where it is";
const NOT_A_START: &str = "the existing file is not the beginning of the new one";
const FOLDER_THERE: &str = "a folder has this name already";
const STREAMS: &str = "copied, but the original stays: its extra data streams do not fit on the target drive";
const PIPE: &str = "a pipe, socket or device has no content to copy";
const STOPPED: &str = "cancelled";
/// Added to an existing target: the whole new file, or only what it has beyond the target.
pub const APPEND: u8 = 1;
pub const RESUME: u8 = 2;

/// What the job says here in German; the system's own messages come in the system's language.
const DE: [(&str, &str); 8] = [
    (ITSELF, "kann nicht in sich selbst kopiert oder bewegt werden"),
    (SAME, "Quelle und Ziel sind dieselbe Datei"),
    (DIFFERS, "die Kopie weicht vom Original ab"),
    (CHANGED, "das Original wurde während des Kopierens geändert; es bleibt, wo es ist"),
    (NOT_A_START, "die vorhandene Datei ist nicht der Anfang der neuen"),
    (FOLDER_THERE, "ein Ordner hat schon diesen Namen"),
    (STREAMS, "kopiert, aber das Original bleibt: Seine Zusatzdaten passen nicht auf das Ziellaufwerk"),
    (PIPE, "eine Pipe, ein Socket oder Gerät hat keinen Inhalt zum Kopieren"),
];

/// A message of a job in the language of the window.
pub fn say(de: bool, text: &str) -> String {
    let own = DE.iter().filter(|_| de).find_map(|(en, own)| text.strip_suffix(en).map(|head| format!("{head}{own}")));
    own.unwrap_or_else(|| text.to_string())
}

/// What the window tells the thread, and the bytes the thread has worked off.
#[derive(Default)]
pub(super) struct Ctl {
    pub stop: AtomicBool,
    pub hold: AtomicBool,
    /// kB/s; 0 = no limit
    pub rate: AtomicU32,
    pub bytes: AtomicU64,
    /// a run of many tasks: the file at hand, and those that are done since the window last looked
    pub at: Mutex<PathBuf>,
    pub did: Mutex<Vec<Task>>,
}

impl Ctl {
    /// Waits while the job is held; an error once it is given up.
    fn go(&self) -> io::Result<()> {
        while self.hold.load(Relaxed) && !self.stop.load(Relaxed) {
            std::thread::sleep(Duration::from_millis(20));
        }
        if self.stop.load(Relaxed) {
            return Err(oe(STOPPED));
        }
        Ok(())
    }

    /// Counts `n` bytes worked off since `t`, and waits as long as the speed limit asks for.
    fn took(&self, n: usize, t: Instant) -> io::Result<()> {
        self.bytes.fetch_add(n as u64, Relaxed);
        loop {
            self.go()?;
            let rate = self.rate.load(Relaxed);
            let due = Duration::from_secs_f64(if rate == 0 { 0.0 } else { n as f64 / (rate as f64 * 1024.0) });
            let left = due.saturating_sub(t.elapsed());
            if left.is_zero() {
                return Ok(());
            }
            std::thread::sleep(left.min(Duration::from_millis(50)));
        }
    }

    /// The bytes read in one go: with a speed limit a quarter of a second's worth.
    fn block(&self, full: usize) -> usize {
        match self.rate.load(Relaxed) as usize {
            0 => full,
            rate => full.min((rate * 256).max(4096)),
        }
    }
}

/// How a piece of work ended.
pub(super) enum Made {
    Done,
    /// all is done but for this
    Note(String),
    /// the copy is made, but the original could not be removed
    Left(io::Error),
    Found(Box<Found>),
    Ran(Box<Ran>),
}

/// How a run of many tasks ended: the one that did not simply work out, and those that were not begun.
pub(super) struct Ran {
    pub last: Option<(Task, io::Result<Made>)>,
    pub rest: Vec<Task>,
}

/// The thread of a job. Dropping it ends the work and waits a moment, so that a half-written file is gone by then.
#[derive(Default)]
pub(super) struct Worker {
    pub ctl: Arc<Ctl>,
    now: Option<(Task, mpsc::Receiver<io::Result<Made>>)>,
    since: Option<Instant>,
}

impl Worker {
    pub fn start(&mut self, task: Task, f: impl FnOnce(&Ctl) -> io::Result<Made> + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        let ctl = self.ctl.clone();
        std::thread::spawn(move || {
            let _ = tx.send(f(&ctl));
        });
        self.now = Some((task, rx));
        self.since = Some(Instant::now());
    }

    pub fn busy(&self) -> bool {
        self.now.is_some()
    }

    /// Whether the work at hand takes its time, so that the window need not look again at once.
    pub fn slow(&self) -> bool {
        self.busy() && self.since.is_some_and(|t| t.elapsed() > Duration::from_millis(50))
    }

    /// The end of the work, if it comes within `wait`.
    pub fn poll(&mut self, wait: Duration) -> Option<(Task, io::Result<Made>)> {
        let res = match self.now.as_ref()?.1.recv_timeout(wait) {
            Ok(res) => res,
            Err(mpsc::RecvTimeoutError::Timeout) => return None,
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(oe("the work ended unexpectedly")),
        };
        self.now.take().map(|(task, _)| (task, res))
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.ctl.stop.store(true, Relaxed);
        if let Some((_, rx)) = &self.now {
            let _ = rx.recv_timeout(Duration::from_secs(2));
        }
        // what a run got done since the window last looked still belongs in the log
        for t in self.ctl.did.lock().unwrap_or_else(|e| e.into_inner()).drain(..) {
            let (kind, line) = t.line();
            if !line.is_empty() {
                crate::wire::log(kind, 0, &line);
            }
        }
    }
}

// ---- what there is to do ----

#[derive(Clone, Copy, PartialEq)]
pub enum Way {
    Copy,
    Move,
    Delete,
}

/// What a listing found: the tasks in their order, what a move within one drive has done already, and the sums.
#[derive(Default)]
pub(super) struct Found {
    pub tasks: Vec<Task>,
    pub moved: Vec<(PathBuf, PathBuf)>,
    pub errors: Vec<String>,
    pub bytes: u64,
    /// targets that more than one of the sources goes to
    pub twice: HashSet<OsString>,
    /// only counted: files, folders, bytes
    pub counts: Option<(u64, u64, u64)>,
}

/// The file filter of a copy: name masks as everywhere, and behind the "|" also folders to leave out ("temp\").
/// "|**\" makes no folder that would stay empty.
#[derive(Default)]
struct Filter {
    files: String,
    dirs: Vec<String>,
    no_empty: bool,
}

impl Filter {
    fn new(text: &str) -> Filter {
        let (with, without) = text.split_once('|').unwrap_or((text, ""));
        let folder = |t: &String| t.ends_with(['\\', '/']);
        let (dirs, files): (Vec<String>, Vec<String>) = mech::tokens(without).into_iter().partition(folder);
        let quoted = files.iter().map(|t| format!("\"{t}\"")).collect::<Vec<_>>().join(" ");
        let dirs: Vec<String> = dirs.iter().map(|d| d.trim_end_matches(['\\', '/']).to_string()).collect();
        Filter {
            files: match (with.trim(), quoted.as_str()) {
                (w, "") => w.to_string(),
                (w, x) => format!("{w}|{x}"),
            },
            no_empty: dirs.iter().any(|d| d == "**"),
            dirs: dirs.into_iter().filter(|d| d != "**").collect(),
        }
    }

    fn all(&self) -> bool {
        self.files.is_empty() && self.dirs.is_empty() && !self.no_empty
    }
}

struct Lister<'a> {
    ctl: &'a Ctl,
    way: Way,
    filter: Filter,
    found: Found,
}

/// Lists what `items` (source, target) hold. A move within one drive needs no listing: it is done right here.
/// A folder that cannot be read becomes a listing of its own, which asks about it when its turn comes.
pub(super) fn list(items: &[(PathBuf, PathBuf)], way: Way, only: &str, ctl: &Ctl) -> io::Result<Found> {
    let mut l = Lister { ctl, way, filter: Filter::new(only), found: Found::default() };
    l.readable(items)?;
    let mut need = 0;
    for (src, dst) in items {
        let before = l.found.bytes;
        l.top(src, dst)?;
        if way == Way::Copy || (way == Way::Move && !same_dev(src, dst)) {
            need += l.found.bytes - before;
        }
    }
    let mut found = l.found;
    // on Windows one folder cannot hold two names that the target would take for one
    if way != Way::Delete && (items.len() > 1 || !cfg!(windows)) {
        found.twice = twice(&found.tasks);
    }
    if let Some(task) = no_room(items, need) {
        found.tasks.insert(0, task);
    }
    Ok(found)
}

/// The question about room, where the drive of the first target has less free than `need` bytes.
fn no_room(items: &[(PathBuf, PathBuf)], need: u64) -> Option<Task> {
    let dir = items.first().and_then(|(_, d)| d.ancestors().find(|a| a.is_dir()));
    let dir = dir.filter(|_| need > 0)?;
    let (_, free, all) = vol_info(dir);
    (all > 0 && free < need).then(|| Task::Space(dir.to_path_buf()))
}

/// The targets that come up more than once.
fn twice(tasks: &[Task]) -> HashSet<OsString> {
    let mut seen = HashSet::new();
    let targets = tasks.iter().filter_map(|t| match t {
        Task::Copy { dst, .. } => Some(dst),
        _ => None,
    });
    targets.map(|d| key(d)).filter(|k| !seen.insert(k.clone())).collect()
}

/// A path without upper and lower case: many drives do not tell them apart, on Linux as well. Where one does,
/// the worst is a question too many.
pub(super) fn key(p: &Path) -> OsString {
    p.to_string_lossy().to_lowercase().into()
}

/// Whether both names lead to one file or folder, whatever they are called.
pub(super) fn same_id(a: &Path, b: &Path) -> io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let (a, b) = (fs::metadata(a)?, fs::metadata(b)?);
        Ok((a.dev(), a.ino()) == (b.dev(), b.ino()))
    }
    #[cfg(not(unix))]
    same_file::is_same_file(a, b)
}

/// Whether `dst` lies in the folder `src` or is that folder, also through links and under other names.
fn inside(dst: &Path, src: &Path) -> bool {
    let there = dst.ancestors().find(|a| a.exists()).map(|a| fs::canonicalize(a).unwrap_or_else(|_| a.to_path_buf()));
    dst.starts_with(src) || there.is_some_and(|d| d.ancestors().any(|a| same_id(a, src).unwrap_or(false)))
}

/// The same place, only written with other upper and lower case letters.
pub fn case_only(src: &Path, dst: &Path) -> bool {
    let low = |p: &Path| p.to_string_lossy().to_lowercase();
    src != dst && low(src) == low(dst) && same_id(src, dst).unwrap_or(false)
}

impl Lister<'_> {
    /// Whether a move can be one rename: nothing is filtered, and nothing is in the way.
    fn at_once(&self, src: &Path, dst: &Path) -> bool {
        self.way == Way::Move
            && (case_only(src, dst) || (self.filter.all() && fs::symlink_metadata(dst).is_err() && !inside(dst, src)))
            && dst.parent().is_none_or(|d| fs::create_dir_all(d).is_ok())
    }

    /// A single folder that cannot be read ends the listing with that error.
    fn readable(&self, items: &[(PathBuf, PathBuf)]) -> io::Result<()> {
        let [(src, dst)] = items else { return Ok(()) };
        let md = fs::symlink_metadata(src);
        if md.is_ok_and(|m| m.is_dir()) && !self.at_once(src, dst) {
            fs::read_dir(src)?.collect::<io::Result<Vec<_>>>()?;
        }
        Ok(())
    }

    fn top(&mut self, src: &Path, dst: &Path) -> io::Result<()> {
        self.ctl.go()?;
        let md = fs::symlink_metadata(src);
        let is_dir = md.as_ref().is_ok_and(|m| m.is_dir());
        if self.at_once(src, dst) && fs::rename(src, dst).is_ok() {
            self.found.moved.push((src.to_path_buf(), dst.to_path_buf()));
            return Ok(());
        }
        if is_dir && self.way != Way::Delete && inside(dst, src) {
            self.found.errors.push(format!("{}: {ITSELF}", src.display()));
            return Ok(());
        }
        // what is not there (any more) becomes a task all the same: that one says so
        self.tree(src, dst, is_dir, md.map_or(0, |m| m.len()))
    }

    /// One file of the listing, when its name passes the filter.
    fn file(&mut self, src: &Path, dst: &Path, name: &str, len: u64) {
        if self.filter.files.is_empty() || mech::wild(&self.filter.files, name) {
            self.found.bytes += len;
            self.found.tasks.push(match self.way {
                Way::Delete => Task::Delete { path: src.to_path_buf(), trash: false },
                way => Task::Copy { src: src.to_path_buf(), dst: dst.to_path_buf(), mv: way == Way::Move },
            });
        }
    }

    fn tree(&mut self, src: &Path, dst: &Path, is_dir: bool, len: u64) -> io::Result<()> {
        self.ctl.go()?;
        let name = src.file_name().unwrap_or_default().to_string_lossy();
        if !is_dir {
            self.file(src, dst, &name, len);
            return Ok(());
        }
        if self.filter.dirs.iter().any(|d| mech::wild_one(d, &name)) {
            return Ok(());
        }
        let Ok(entries) = fs::read_dir(src).and_then(|r| r.collect::<io::Result<Vec<_>>>()) else {
            let items = vec![(src.to_path_buf(), dst.to_path_buf())];
            self.found.tasks.push(Task::List { items, way: self.way });
            return Ok(());
        };
        let at = self.found.tasks.len();
        // the time now: a move takes the files out, and that changes it. A folder that is there keeps its rights
        let time = fs::metadata(src).and_then(|m| m.modified()).ok();
        let new = self.way != Way::Delete && !dst.exists();
        if self.way != Way::Delete {
            self.found.tasks.push(match new {
                true => Task::DirLike { src: src.to_path_buf(), dst: dst.to_path_buf() },
                false => Task::MkDir(dst.to_path_buf()),
            });
        }
        for e in entries {
            // links are not followed: they are copied and deleted as links
            let (dir, len) = (e.file_type().is_ok_and(|t| t.is_dir()), e.metadata().map_or(0, |m| m.len()));
            self.tree(&e.path(), &dst.join(e.file_name()), dir, len)?;
        }
        let some = |t: &Task| matches!(t, Task::Copy { .. } | Task::List { .. });
        if self.filter.no_empty && !self.found.tasks[at..].iter().any(some) {
            self.found.tasks.truncate(at);
            return Ok(());
        }
        // the time last: every file written into a folder changes it
        if self.way != Way::Delete {
            self.found.tasks.push(Task::DirTime { src: src.to_path_buf(), dst: dst.to_path_buf(), new, time });
        }
        if self.way != Way::Copy {
            self.found.tasks.push(Task::RmDir(src.to_path_buf()));
        }
        Ok(())
    }
}

/// Files, folders and bytes below all these paths, for the window of a job that deletes.
pub(super) fn sum(paths: &[PathBuf], ctl: &Ctl) -> io::Result<Made> {
    let mut all = (0, 0, 0);
    for p in paths {
        let c = count_until(p, &ctl.stop).ok_or_else(|| oe(STOPPED))?;
        all = (all.0 + c.0, all.1 + c.1, all.2 + c.2);
    }
    Ok(Made::Found(Box::new(Found { counts: Some(all), ..Default::default() })))
}

// ---- many tasks in one go ----

/// Works off tasks that need no answer from the person, in their order. It stops at the first one that does, or
/// that fails: the window goes on from there. Between two looks of the window hundreds of small files fit in.
pub(super) fn run(tasks: Vec<Task>, conf: &JobConf, plan: &Plan, ctl: &Ctl) -> io::Result<Made> {
    let mut all = tasks.into_iter();
    let mut last = None;
    while let Some(task) = all.next() {
        if let (Some(p), Ok(mut at)) = (task.place(), ctl.at.lock()) {
            *at = p.to_path_buf();
        }
        match ctl.go().map_or_else(|e| Some(Err(e)), |()| plain(&task, conf, plan, ctl)) {
            Some(Ok(Made::Done)) => ctl.did.lock().unwrap_or_else(|e| e.into_inner()).push(task),
            Some(res) => {
                last = Some((task, res));
                break;
            }
            None => return Ok(Made::Ran(Box::new(Ran { last, rest: std::iter::once(task).chain(all).collect() }))),
        }
    }
    Ok(Made::Ran(Box::new(Ran { last, rest: all.collect() })))
}

/// One task of such a run; none = the window has to look at it.
fn plain(task: &Task, conf: &JobConf, plan: &Plan, ctl: &Ctl) -> Option<io::Result<Made>> {
    let done = |r: io::Result<()>| Some(r.map(|()| Made::Done));
    match task {
        Task::MkDir(p) => done(fs::create_dir_all(p)),
        Task::DirLike { src, dst } => done(new_dir(src, dst)),
        Task::DirTime { src, dst, new, time } => done(end_dir((src, dst), *new, *time, conf, plan)),
        // a folder that is not empty may be one where something was left out
        Task::RmDir(p) => rmdir(p).ok().map(|()| Ok(Made::Done)),
        Task::Copy { src, dst, mv } => {
            let free = fs::symlink_metadata(dst).is_err_and(|e| e.kind() == io::ErrorKind::NotFound);
            if !free || (plan.skip_unread && fs::File::open(src).is_err()) {
                return None;
            }
            let len = match fs::symlink_metadata(src) {
                Ok(m) => m.len(),
                Err(e) => return Some(Err(e)),
            };
            Some(make(&Order::new((src, dst), *mv, len, conf, plan), ctl))
        }
        _ => None,
    }
}

/// A new folder for what `src` holds, with its rights.
pub(super) fn new_dir(src: &Path, dst: &Path) -> io::Result<()> {
    fs::create_dir_all(dst)?;
    dir_mode(src, dst, true);
    Ok(())
}

/// A copied folder has all its files.
pub(super) fn end_dir(
    (src, dst): (&Path, &Path),
    new: bool,
    time: Option<SystemTime>,
    conf: &JobConf,
    plan: &Plan,
) -> io::Result<()> {
    if new {
        dress(src, dst, plan.ntfs)?;
    }
    if let (true, Some(t)) = (conf.dir_dates, time) {
        // a time that cannot be set is no reason to call the copy failed
        let _ = set_mtime(dst, t);
    }
    Ok(())
}

// ---- one file ----

/// One file, link or special file on its way, after all questions are answered.
pub(super) struct Order {
    pub src: PathBuf,
    pub dst: PathBuf,
    pub mv: bool,
    /// the target exists and may be replaced
    pub replace: bool,
    /// the target exists and gets another name first
    pub aside: bool,
    /// 0, `APPEND` or `RESUME`
    pub add: u8,
    pub verify: bool,
    /// the access rights travel along
    pub rights: bool,
    /// the system's own copy in one go: the file manager's (true) or the plain one (false)
    pub whole: Option<bool>,
    pub block: usize,
    /// the data goes to the disk before the copy counts as made
    pub sync: bool,
}

impl Order {
    /// The copy of a file of `len` bytes to a place where nothing is yet.
    pub fn new((src, dst): (&Path, &Path), mv: bool, len: u64, conf: &JobConf, plan: &Plan) -> Order {
        let shell = conf.method == 2 && cfg!(windows);
        let (block, sync) = conf.block(len, src, dst);
        Order {
            src: src.to_path_buf(),
            dst: dst.to_path_buf(),
            mv,
            replace: false,
            aside: false,
            add: 0,
            verify: conf.verify || plan.verify,
            rights: plan.ntfs,
            whole: (shell || (conf.method != 2 && conf.whole(src, dst))).then_some(shell),
            block,
            sync,
        }
    }
}

/// Copies or moves one file; what it counted is taken back when it fails.
pub(super) fn make(o: &Order, ctl: &Ctl) -> io::Result<Made> {
    let before = ctl.bytes.load(Relaxed);
    let res = make_it(o, ctl);
    if res.is_err() {
        ctl.bytes.store(before, Relaxed);
    }
    res
}

fn make_it(o: &Order, ctl: &Ctl) -> io::Result<Made> {
    ctl.go()?;
    let md = fs::symlink_metadata(&o.src)?;
    // looked at first: making what is there already takes three times as long
    if let Some(d) = o.dst.parent().filter(|d| !d.is_dir()) {
        fs::create_dir_all(d)?;
    }
    match fs::symlink_metadata(&o.dst) {
        Ok(t) if t.is_dir() => return Err(oe(FOLDER_THERE)),
        // it came after the question was settled
        Ok(_) if !o.replace && !o.aside => return Err(io::ErrorKind::AlreadyExists.into()),
        _ => {}
    }
    if o.add == RESUME {
        return resume(o, ctl);
    }
    if o.mv && o.add == 0 {
        match place(&o.dst, o.aside, || fs::rename(&o.src, &o.dst)) {
            Ok(()) => {
                ctl.bytes.fetch_add(md.len(), Relaxed);
                return Ok(Made::Done);
            }
            // locked or not ours: a copy would only leave the file in both places
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied || matches!(win_error(&e), Some(32 | 33)) => {
                return Err(e)
            }
            Err(_) => {}
        }
    }
    if special(&md) {
        return Err(oe(PIPE));
    }
    if md.is_symlink() {
        match place(&o.dst, o.aside, || copy_link(&o.src, &o.dst)) {
            Ok(()) if o.mv => return Ok(gone(&o.src)),
            Ok(()) => return Ok(Made::Done),
            // a drive without links, or a user who may not make them: the file itself goes over
            Err(_) if fs::metadata(&o.src).is_ok_and(|m| m.is_file()) => {}
            Err(e) => return Err(e),
        }
    }
    copy(o, ctl)
}

fn win_error(e: &io::Error) -> Option<i32> {
    e.raw_os_error().filter(|_| cfg!(windows))
}

/// Writes the copy beside its place under a name of its own, and gives it its name only once it is whole.
fn copy(o: &Order, ctl: &Ctl) -> io::Result<Made> {
    let mut r = fs::File::open(&o.src)?;
    let md = r.metadata()?;
    let dir = o.dst.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let (w, stage) = tempfile::Builder::new().prefix(".twin-").tempfile_in(dir)?.into_parts();
    let (w, from) = fill(o, &mut r, w, &stage, md.len(), ctl)?;
    if o.sync || o.mv {
        w.sync_all()?;
    }
    let lost = extras(o, &stage);
    looks(o, &w, &md);
    drop(w);
    check(o, &stage, &md, from, ctl)?;
    place(&o.dst, o.aside, || match o.replace {
        true => stage.persist(&o.dst).map_err(|e| e.error),
        false => persist_new(stage, &o.dst),
    })?;
    if o.add == 0 {
        marks(&md, &o.dst);
    }
    drop(r);
    Ok(match (o.mv, lost) {
        (true, true) => Made::Note(STREAMS.into()),
        (true, false) => gone(&o.src),
        _ => Made::Done,
    })
}

/// Puts the data into the prepared file `w`: the file, open for what comes after it, and the byte from which
/// this copy wrote.
fn fill(
    o: &Order,
    r: &mut fs::File,
    mut w: fs::File,
    stage: &Path,
    len: u64,
    ctl: &Ctl,
) -> io::Result<(fs::File, u64)> {
    if let (Some(shell), 0) = (o.whole, o.add) {
        drop(w);
        let w = whole(&o.src, stage, shell)?;
        ctl.go()?;
        ctl.bytes.fetch_add(len, Relaxed);
        return Ok((w, 0));
    }
    let from = if o.add == APPEND { old_part(o, &mut w, ctl)? } else { 0 };
    pump(r, &mut w, o.block, ctl)?;
    Ok((w, from))
}

/// Appending: the existing target comes first. It is no part of what the window counts.
fn old_part(o: &Order, w: &mut fs::File, ctl: &Ctl) -> io::Result<u64> {
    let count = Ctl::default();
    let mut old = fs::File::open(&o.dst)?;
    let mut from = 0;
    while from < old.metadata()?.len() {
        ctl.go()?;
        match pump(&mut (&mut old).take(o.block as u64), w, o.block, &count)? {
            0 => break,
            n => from += n,
        }
    }
    Ok(from)
}

/// What has to hold before the written file may take its place.
fn check(o: &Order, stage: &Path, md: &fs::Metadata, from: u64, ctl: &Ctl) -> io::Result<()> {
    if o.verify && !same_from(&o.src, stage, from, ctl)? {
        return Err(oe(DIFFERS));
    }
    if o.rights && o.add == 0 {
        crate::sys::copy_acl(&o.src, stage)?;
    }
    if o.mv {
        unchanged(&o.src, md)?;
    }
    ctl.go()
}

/// The system's own copy of a file into the prepared one, open for what comes after it.
/// ponytail: it goes in one piece; pause and cancel take hold after it, the speed limit does not
fn whole(src: &Path, stage: &Path, shell: bool) -> io::Result<fs::File> {
    if shell {
        crate::sys::shell_op(2, src, Some(stage))?;
    } else {
        fs::copy(src, stage)?;
    }
    // the rights and marks came along; they are set again at the end
    set_attrs(stage, [Some(false), None, Some(false), Some(false)])?;
    fs::File::options().read(true).write(true).open(stage)
}

/// Copies all bytes from `r` to `w`; the number of them.
fn pump(r: &mut impl Read, w: &mut impl Write, block: usize, ctl: &Ctl) -> io::Result<u64> {
    let (mut buf, mut all) = (vec![0; block.max(4096)], 0);
    loop {
        ctl.go()?;
        let t = Instant::now();
        let n = match r.read(&mut buf[..ctl.block(block.max(4096))]) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            n => n?,
        };
        if n == 0 {
            return Ok(all);
        }
        w.write_all(&buf[..n])?;
        all += n as u64;
        ctl.took(n, t)?;
    }
}

/// Carries on a copy that broke off: once the existing part is found to be the same, the rest is added to it.
fn resume(o: &Order, ctl: &Ctl) -> io::Result<Made> {
    let mut r = fs::File::open(&o.src)?;
    let mut w = fs::File::options().read(true).write(true).open(&o.dst)?;
    let (md, old) = (r.metadata()?, w.metadata()?);
    if !fs::symlink_metadata(&o.dst)?.is_file() || old.len() > md.len() {
        return Err(oe(NOT_A_START));
    }
    let (mut a, mut b, mut left) = (vec![0; 64 << 10], vec![0; 64 << 10], old.len());
    while left > 0 {
        ctl.go()?;
        let n = left.min(a.len() as u64) as usize;
        r.read_exact(&mut a[..n])?;
        w.read_exact(&mut b[..n])?;
        if a[..n] != b[..n] {
            return Err(oe(NOT_A_START));
        }
        left -= n as u64;
        ctl.bytes.fetch_add(n as u64, Relaxed);
    }
    pump(&mut r, &mut w, o.block, ctl)?;
    if o.sync || o.mv {
        w.sync_all()?;
    }
    looks(o, &w, &md);
    drop(w);
    if o.verify && !same_from(&o.src, &o.dst, 0, ctl)? {
        return Err(oe(DIFFERS));
    }
    if !o.mv {
        return Ok(Made::Done);
    }
    unchanged(&o.src, &md)?;
    Ok(gone(&o.src))
}

/// The original of a move must be as it was when the copy began, or what was added would be lost with it.
fn unchanged(src: &Path, md: &fs::Metadata) -> io::Result<()> {
    let now = fs::metadata(src)?;
    if now.len() != md.len() || now.modified().ok() != md.modified().ok() {
        return Err(oe(CHANGED));
    }
    Ok(())
}

/// Whether `b` holds the bytes of `a` from the place `from` on, and nothing after them.
fn same_from(a: &Path, b: &Path, from: u64, ctl: &Ctl) -> io::Result<bool> {
    use std::io::Seek;
    let (x, mut y) = (fs::File::open(a)?, fs::File::open(b)?);
    y.seek(io::SeekFrom::Start(from))?;
    same_data(x, y, &mut || ctl.go())
}

/// Whether two files hold the same bytes; `go` is asked before each block and may end it with an error.
pub fn same_data(a: impl Read, b: impl Read, go: &mut dyn FnMut() -> io::Result<()>) -> io::Result<bool> {
    use io::BufRead;
    // 64 KiB reads: the default 8 KiB buffer makes a big verify many small system calls
    let (mut x, mut y) = (io::BufReader::with_capacity(64 << 10, a), io::BufReader::with_capacity(64 << 10, b));
    loop {
        go()?;
        let (p, q) = (x.fill_buf()?, y.fill_buf()?);
        let n = p.len().min(q.len());
        if n == 0 {
            return Ok(p.len() == q.len());
        }
        if p[..n] != q[..n] {
            return Ok(false);
        }
        x.consume(n);
        y.consume(n);
    }
}

/// Lets `f` put the new file at `dst`. What is there gets a free name first (`aside`), or loses the marks that
/// protect it from being replaced; when `f` fails it is as before.
fn place(dst: &Path, aside: bool, f: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    let there = fs::symlink_metadata(dst).is_ok();
    if there && aside {
        let old = free_name(dst);
        fs::rename(dst, &old)?;
        return f().inspect_err(|_| {
            if fs::symlink_metadata(dst).is_err() {
                let _ = fs::rename(&old, dst);
            }
        });
    }
    // only Windows refuses to replace such files
    let was = if there && cfg!(windows) { get_attrs(dst) } else { [false; 4] };
    let locked = was[0] || was[2] || was[3];
    if locked {
        set_attrs(dst, [Some(false), None, Some(false), Some(false)])?;
    }
    f().inspect_err(|_| {
        if locked {
            let _ = set_attrs(dst, was.map(Some));
        }
    })
}

/// The original goes once its copy is made.
fn gone(src: &Path) -> Made {
    match unlink(src) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Made::Left(e),
        _ => Made::Done,
    }
}

/// Removes a file or a link (never what it points to), on Windows also a write-protected one.
pub(super) fn unlink(p: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let md = fs::symlink_metadata(p)?;
        // a link to a folder is a folder to the system
        let kill = || if md.file_attributes() & 0x10 != 0 { fs::remove_dir(p) } else { fs::remove_file(p) };
        kill().or_else(|e| {
            if e.kind() != io::ErrorKind::PermissionDenied || !md.permissions().readonly() {
                return Err(e);
            }
            set_attrs(p, [Some(false), None, None, None])?;
            kill().inspect_err(|_| {
                let _ = set_attrs(p, [Some(true), None, None, None]);
            })
        })
    }
    #[cfg(not(windows))]
    fs::remove_file(p)
}

/// Removes an empty folder, on Windows also a write-protected one.
pub(super) fn rmdir(p: &Path) -> io::Result<()> {
    if cfg!(windows) && get_attrs(p)[0] {
        set_attrs(p, [Some(false), None, None, None])?;
    }
    fs::remove_dir(p)
}

// ---- what a file is besides its bytes ----

/// Times, and on Linux rights and owner. A file that is replaced keeps the rights of the old one.
/// Drives over the network and sticks may know none of it: the copy counts all the same.
fn looks(o: &Order, w: &fs::File, md: &fs::Metadata) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{fchown, MetadataExt, PermissionsExt};
        let old = fs::metadata(&o.dst).ok().filter(|_| o.replace);
        if let Some(m) = &old {
            let _ = fchown(w, Some(m.uid()), Some(m.gid()));
        }
        let mode = old.as_ref().unwrap_or(md).permissions().mode() & 0o777;
        let _ = w.set_permissions(fs::Permissions::from_mode(mode));
    }
    if o.add == APPEND {
        return;
    }
    let _ = w.set_times(times(md));
}

fn times(md: &fs::Metadata) -> fs::FileTimes {
    let mut t = fs::FileTimes::new();
    if let Ok(m) = md.modified() {
        t = t.set_modified(m);
    }
    #[cfg(windows)]
    if let Ok(c) = md.created() {
        t = std::os::windows::fs::FileTimesExt::set_created(t, c);
    }
    t
}

/// Windows: the new file is read-only, hidden, a system file and "changed" as its original is.
fn marks(md: &fs::Metadata, dst: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let a = md.file_attributes();
        let _ = set_attrs(dst, [1, 0x20, 2, 4].map(|bit| Some(a & bit != 0)));
    }
    #[cfg(not(windows))]
    let _ = (md, dst);
}

/// The data beside the data: streams on Windows, the user's extended attributes on Linux. True = the target drive
/// did not take a stream that counts. The mark "from the internet" does not.
fn extras(o: &Order, stage: &Path) -> bool {
    // the old part of a file that grows keeps its own
    let from = if o.add == 0 { &o.src } else { &o.dst };
    #[cfg(windows)]
    {
        if o.replace && o.add == 0 && !o.rights {
            // the file that takes the place of another one keeps the access rules of that one
            let _ = crate::sys::copy_acl(&o.dst, stage);
        }
        copy_streams(from, stage)
    }
    #[cfg(not(windows))]
    {
        copy_xattrs(from, stage, false);
        false
    }
}

/// Copies the extra streams; true = one that counts did not arrive.
#[cfg(windows)]
fn copy_streams(src: &Path, dst: &Path) -> bool {
    let mut lost = false;
    for name in streams(src) {
        let with = |p: &Path| {
            let mut s = p.as_os_str().to_owned();
            s.push(&name);
            PathBuf::from(s)
        };
        let copied = fs::File::open(with(src))
            .and_then(|mut r| fs::File::create(with(dst)).and_then(|mut w| io::copy(&mut r, &mut w)));
        lost |= copied.is_err() && name != ":Zone.Identifier";
    }
    lost
}

/// The names of the extra streams of a file or folder (":name").
#[cfg(windows)]
fn streams(p: &Path) -> Vec<OsString> {
    use std::os::windows::ffi::OsStringExt;
    #[repr(C)]
    struct Data {
        size: i64,
        name: [u16; 296],
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn FindFirstStreamW(path: *const u16, level: u32, data: *mut Data, flags: u32) -> isize;
        fn FindNextStreamW(find: isize, data: *mut Data) -> i32;
        fn FindClose(find: isize) -> i32;
    }
    let (path, mut out) = (wide(p), Vec::new());
    let mut d = Data { size: 0, name: [0; 296] };
    // SAFETY: the path ends with a zero, `Data` is laid out as the system writes it, the handle is closed once
    unsafe {
        let h = FindFirstStreamW(path.as_ptr(), 0, &mut d, 0);
        if h == -1 {
            return out;
        }
        loop {
            let end = d.name.iter().position(|c| *c == 0).unwrap_or(d.name.len());
            // ":name:$DATA"; the content of the file itself has no name
            if let Some(n) = String::from_utf16_lossy(&d.name[..end]).strip_suffix(":$DATA") {
                if n.len() > 1 {
                    out.push(OsString::from_wide(&d.name[..n.encode_utf16().count()]));
                }
            }
            if FindNextStreamW(h, &mut d) == 0 {
                break;
            }
        }
        FindClose(h);
    }
    out
}

/// The extended attributes of a file or folder: the user's own, or (`all`) access lists and the like as well.
#[cfg(target_os = "linux")]
fn copy_xattrs(src: &Path, dst: &Path, all: bool) {
    use std::ffi::{c_char, c_int, c_void, CStr, CString};
    use std::os::unix::ffi::OsStrExt;
    extern "C" {
        fn listxattr(path: *const c_char, list: *mut c_char, size: usize) -> isize;
        fn getxattr(path: *const c_char, name: *const c_char, value: *mut c_void, size: usize) -> isize;
        fn setxattr(p: *const c_char, name: *const c_char, value: *const c_void, size: usize, flags: c_int) -> c_int;
    }
    let (Ok(s), Ok(d)) = (CString::new(src.as_os_str().as_bytes()), CString::new(dst.as_os_str().as_bytes())) else {
        return;
    };
    // the system's own limit for the list and for a value
    const MAX: usize = 64 << 10;
    // SAFETY: names and paths end with a zero, and each call is told the true size of its buffer
    unsafe {
        let n = listxattr(s.as_ptr(), std::ptr::null_mut(), 0);
        if n <= 0 {
            return;
        }
        let (mut list, mut value) = (vec![0u8; MAX], vec![0u8; MAX]);
        let n = listxattr(s.as_ptr(), list.as_mut_ptr().cast(), MAX);
        for name in list[..n.max(0) as usize].split_inclusive(|b| *b == 0) {
            let Ok(name) = CStr::from_bytes_with_nul(name) else { continue };
            if !all && !name.to_bytes().starts_with(b"user.") {
                continue;
            }
            let v = getxattr(s.as_ptr(), name.as_ptr(), value.as_mut_ptr().cast(), MAX);
            if v >= 0 {
                setxattr(d.as_ptr(), name.as_ptr(), value.as_ptr().cast(), v as usize, 0);
            }
        }
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
fn copy_xattrs(_: &Path, _: &Path, _: bool) {}

/// A new folder is finished: its marks or rights, its extra data and (`rights`) its owner and access rules.
pub(super) fn dress(src: &Path, dst: &Path, rights: bool) -> io::Result<()> {
    let md = fs::metadata(src)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        copy_streams(src, dst);
        if let Ok(c) = md.created() {
            let t = std::os::windows::fs::FileTimesExt::set_created(fs::FileTimes::new(), c);
            // only the right to change attributes, and the flag that opens folders
            let f = fs::File::options().access_mode(0x100).custom_flags(0x0200_0000).open(dst);
            let _ = f.and_then(|f| f.set_times(t));
        }
        if rights {
            crate::sys::copy_acl(src, dst)?;
        }
        marks(&md, dst);
    }
    #[cfg(unix)]
    {
        copy_xattrs(src, dst, rights);
        if rights {
            use std::os::unix::fs::MetadataExt;
            // only the superuser may give things away
            let _ = std::os::unix::fs::chown(dst, Some(md.uid()), Some(md.gid()));
        }
        dir_mode(src, dst, false);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{read, read_dir, write};

    const TURN: Duration = Duration::from_millis(50);

    /// Works until the job is done or asks something; the number of the question.
    fn run(j: &mut Job) -> Option<u8> {
        let t = Instant::now();
        j.conf.ask_errors = true;
        while !j.step(TURN) {
            assert!(t.elapsed() < Duration::from_secs(30), "the job hangs at {}", j.current);
            if j.ask.is_some() {
                return Some(j.why);
            }
        }
        None
    }

    fn names(d: &Path) -> Vec<String> {
        let mut v: Vec<String> =
            read_dir(d).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }

    #[test]
    fn a_failure_is_asked_about_and_can_be_tried_again() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        std::fs::create_dir(p("to")).unwrap();
        let items = || vec![(p("a"), p("to/a")), (p("b"), p("to/b")), (p("c"), p("to/c"))];
        write(p("c"), "c").unwrap();
        let mut j = Job::copy("t", items(), false);
        assert_eq!(run(&mut j), Some(7));
        assert!(!j.err_text.is_empty() && names(&p("to")).is_empty());
        // the file is there now: the same step works
        write(p("a"), "a").unwrap();
        j.answer(true, false);
        assert_eq!(run(&mut j), Some(7));
        assert_eq!(names(&p("to")), ["a"]);
        j.answer(false, false);
        assert_eq!((run(&mut j), j.errors.len()), (None, 1));
        assert_eq!(names(&p("to")), ["a", "c"]);
        // "skip all" asks no more, and the report names each one
        std::fs::remove_file(p("a")).unwrap();
        let mut j = Job::copy("t", items(), true);
        j.conf.ask_overwrite = false;
        assert_eq!(run(&mut j), Some(7));
        j.answer(false, true);
        assert_eq!((run(&mut j), j.errors.len()), (None, 2));
        assert!(!p("c").exists() && read(p("to/c")).unwrap() == b"c");
    }

    #[test]
    fn a_folder_that_cannot_be_made_takes_its_files_with_it() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        std::fs::create_dir_all(p("d/sub")).unwrap();
        write(p("d/sub/x"), "x").unwrap();
        write(p("d/y"), "y").unwrap();
        // a file is where the folder would go
        write(p("to"), "file").unwrap();
        let mut j = Job::copy("t", vec![(p("d"), p("to"))], true);
        assert_eq!(run(&mut j), Some(7));
        j.answer(false, false);
        assert_eq!((run(&mut j), j.errors.len()), (None, 1), "{:?}", j.errors);
        assert_eq!((read(p("to")).unwrap(), read(p("d/sub/x")).unwrap()), (b"file".to_vec(), b"x".to_vec()));
        // and a file never takes the place of a folder
        let mut j = Job::copy("t", vec![(p("to"), p("d/sub"))], true);
        j.conf.ask_overwrite = false;
        assert_eq!(run(&mut j), Some(7));
        j.answer(false, false);
        run(&mut j);
        assert!(p("to").exists() && p("d/sub/x").exists());
    }

    #[test]
    fn cancel_and_pause_leave_no_half_file() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        write(p("src"), vec![7; 64 << 10]).unwrap();
        write(p("dst"), "keep me").unwrap();
        // slow enough to be caught in the middle of the file
        let mut j = Job::copy("t", vec![(p("src"), p("dst"))], false);
        (j.conf.rate, j.conf.ask_overwrite) = (16, false);
        while j.work.ctl.bytes.load(Relaxed) == 0 {
            j.step(TURN);
        }
        j.paused = true;
        j.step(TURN);
        std::thread::sleep(TURN * 2);
        let at = j.work.ctl.bytes.load(Relaxed);
        std::thread::sleep(TURN * 8);
        assert_eq!(j.work.ctl.bytes.load(Relaxed), at, "it goes on in the pause");
        assert_eq!(names(t.path()).len(), 3);
        drop(j);
        assert_eq!(names(t.path()), ["dst", "src"]);
        assert_eq!(read(p("dst")).unwrap(), b"keep me");
    }

    #[test]
    fn a_target_that_comes_late_is_asked_about() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        write(p("src"), vec![7; 16 << 10]).unwrap();
        let mut j = Job::copy("t", vec![(p("src"), p("dst"))], false);
        j.conf.rate = 16;
        while j.work.ctl.bytes.load(Relaxed) == 0 {
            j.step(TURN);
        }
        write(p("dst"), "late").unwrap();
        assert_eq!(run(&mut j), Some(7));
        j.answer(true, false);
        assert_eq!(run(&mut j), Some(0));
        j.answer(false, false);
        assert_eq!((run(&mut j), read(p("dst")).unwrap()), (None, b"late".to_vec()));
        assert_eq!(names(t.path()), ["dst", "src"]);
    }

    #[test]
    fn answers_for_one_target() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        let ask = |mv| {
            write(p("src"), "0123456789").unwrap();
            write(p("dst"), "01234").unwrap();
            let mut j = Job::copy("t", vec![(p("src"), p("dst"))], mv);
            assert_eq!(run(&mut j), Some(0));
            assert!(j.pair.is_some());
            j
        };
        let mut j = ask(false);
        j.answer_add(APPEND);
        assert_eq!((run(&mut j), read(p("dst")).unwrap()), (None, b"012340123456789".to_vec()));
        // the rest is added only to a file that begins like the new one
        let mut j = ask(true);
        j.answer_add(RESUME);
        assert_eq!((run(&mut j), read(p("dst")).unwrap()), (None, b"0123456789".to_vec()));
        assert!(!p("src").exists());
        let mut j = ask(true);
        write(p("dst"), "01x34").unwrap();
        j.answer_add(RESUME);
        assert_eq!(run(&mut j), Some(7));
        j.answer(false, false);
        run(&mut j);
        assert_eq!((read(p("dst")).unwrap(), read(p("src")).unwrap().len()), (b"01x34".to_vec(), 10));
        // another name; one that is taken is asked about again
        write(p("taken"), "taken").unwrap();
        let mut j = ask(true);
        j.answer_name("taken");
        assert_eq!((run(&mut j), j.ask.clone()), (Some(0), Some(p("taken"))));
        j.answer_name("free");
        assert_eq!(run(&mut j), None);
        assert_eq!(names(t.path()), ["dst", "free", "taken"]);
        assert_eq!(read(p("dst")).unwrap(), b"01234");
        // a rule holds for the rest of the job
        let mut j = ask(true);
        j.answer_rule(5);
        assert_eq!(run(&mut j), None);
        assert_eq!((read(p("dst")).unwrap().len(), read(p("dst (2)")).unwrap().len()), (10, 5));
    }

    #[test]
    fn two_sources_for_one_target_never_replace_each_other_unasked() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        for d in ["a", "b", "to"] {
            std::fs::create_dir(p(d)).unwrap();
            write(p(d).join("x"), d).unwrap();
        }
        let plan = Plan { over: 1, ..Default::default() };
        let items = vec![(p("a/x"), p("to/x")), (p("b/x"), p("to/x"))];
        let mut j = Job::copy_plan("t", items, true, plan);
        // what was there may go, but not what the first one has just brought: not even with "all"
        assert_eq!(run(&mut j), Some(0));
        assert_eq!(read(p("to/x")).unwrap(), b"a");
        j.answer_rule(4);
        assert_eq!(run(&mut j), None);
        assert_eq!((read(p("to/x")).unwrap(), read(p("to/x (2)")).unwrap()), (b"a".to_vec(), b"b".to_vec()));
    }

    #[test]
    fn nothing_goes_into_itself_or_onto_its_twin() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        std::fs::create_dir_all(p("d/sub")).unwrap();
        write(p("d/x"), "x").unwrap();
        for mv in [false, true] {
            let mut j = Job::copy("t", vec![(p("d"), p("d/sub/d"))], mv);
            assert_eq!((run(&mut j), j.errors.len()), (None, 1));
            assert!(p("d/x").exists() && !p("d/sub/d").exists());
        }
        std::fs::hard_link(p("d/x"), p("twin")).unwrap();
        let mut j = Job::copy("t", vec![(p("d/x"), p("twin"))], true);
        j.conf.ask_overwrite = false;
        assert_eq!(run(&mut j), Some(7));
        j.answer(false, false);
        run(&mut j);
        assert!(read(p("d/x")).unwrap() == b"x" && read(p("twin")).unwrap() == b"x");
        // the same place in other letters is a new name, not another file
        write(p("low"), "l").unwrap();
        let mut j = Job::copy("t", vec![(p("low"), p("LOW"))], true);
        assert_eq!(run(&mut j), None);
        assert!(names(t.path()).contains(&"LOW".to_string()));
        // a second one of itself
        let mut j = Job::copy_plan("t", vec![(p("LOW"), p("LOW"))], false, Plan { over: 4, ..Default::default() });
        assert_eq!(run(&mut j), None);
        assert_eq!(read(p("LOW (2)")).unwrap(), b"l");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(p("d/sub"), p("way")).unwrap();
            let mut j = Job::copy("t", vec![(p("d"), p("way/d"))], false);
            assert_eq!((run(&mut j), j.errors.len()), (None, 1));
            assert!(!p("d/sub/d").exists());
        }
    }

    #[test]
    fn filters_leave_out_names_and_folders() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        for f in ["a.txt", "b.bak", "tmp/c.txt", "deep/tmp/d.txt", "deep/e.txt", "only/f.bin"] {
            std::fs::create_dir_all(p("s").join(f).parent().unwrap()).unwrap();
            write(p("s").join(f), "x").unwrap();
        }
        let go = |only: &str, to: &str| {
            let plan = Plan { only: only.into(), ..Default::default() };
            let mut j = Job::copy_plan("t", vec![(p("s"), p(to))], false, plan);
            assert_eq!(run(&mut j), None);
            assert!(j.errors.is_empty());
            let mut all = Vec::new();
            walk(&p(to), &mut |q, dir| {
                let q = q.strip_prefix(p(to)).unwrap().to_string_lossy().replace('\\', "/");
                all.push(if dir { q + "/" } else { q });
            });
            all.sort();
            all.join(" ")
        };
        assert_eq!(go("*.txt *.bin | b* tmp\\", "1"), "/ a.txt deep/ deep/e.txt only/ only/f.bin");
        assert_eq!(go("*.txt|**\\ tmp/", "2"), "/ a.txt deep/ deep/e.txt");
        assert_eq!(go("|*.txt", "3"), "/ b.bak deep/ deep/tmp/ only/ only/f.bin tmp/");
    }

    #[test]
    fn deleting_asks_about_what_is_protected_and_stops_at_links() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        let make = || {
            std::fs::create_dir_all(p("d/sub")).unwrap();
            write(p("d/free"), "1").unwrap();
            let _ = write(p("d/sub/ro"), "2"); // the second time it is there, and protected
            set_attrs(&p("d/sub/ro"), [Some(true), None, None, None]).unwrap();
        };
        make();
        let del = || Job::delete("t", vec![p("d")], false);
        let mut j = del();
        assert_eq!(run(&mut j), Some(3));
        j.answer(true, false);
        assert_eq!((run(&mut j), j.ask.clone()), (Some(4), Some(p("d/sub/ro"))));
        j.answer(false, false);
        // what was left out stays with its folders, and that is no error
        assert_eq!((run(&mut j), j.errors.len()), (None, 0), "{:?}", j.errors);
        assert!(p("d/sub/ro").exists() && !p("d/free").exists());
        make();
        let mut j = del();
        (j.conf.ask_nonempty, j.conf.ask_readonly) = (false, false);
        assert_eq!((run(&mut j), p("d").exists()), (None, false));
        // a link goes, never what it leads to
        std::fs::create_dir_all(p("d")).unwrap();
        std::fs::create_dir_all(p("out")).unwrap();
        write(p("out/keep"), "k").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(p("out"), p("d/link")).unwrap();
        #[cfg(windows)]
        assert!(crate::sys::quiet(
            Command::new("cmd").args(["/c", "mklink", "/J"]).arg(p("d").join("link")).arg(p("out"))
        )
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap()
        .success());
        let mut j = del();
        j.conf.ask_nonempty = false;
        assert_eq!((run(&mut j), p("d").exists(), p("out/keep").exists()), (None, false, true), "{:?}", j.err_text);
    }

    #[test]
    fn what_changed_or_differs_is_no_finished_move() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        write(p("a"), "12345").unwrap();
        let md = std::fs::metadata(p("a")).unwrap();
        assert!(unchanged(&p("a"), &md).is_ok());
        write(p("a"), "123456").unwrap();
        assert!(unchanged(&p("a"), &md).is_err());
        // a move that has to copy (as between two drives), checked before the original goes
        let order = Order {
            src: p("a"),
            dst: p("b"),
            mv: true,
            replace: false,
            aside: false,
            add: 0,
            verify: true,
            rights: false,
            whole: None,
            block: 4096,
            sync: false,
        };
        assert!(matches!(copy(&order, &Ctl::default()), Ok(Made::Done)));
        assert_eq!((names(t.path()), read(p("b")).unwrap()), (vec!["b".to_string()], b"123456".to_vec()));
        assert_eq!(say(true, &format!("x: {DIFFERS}")), "x: die Kopie weicht vom Original ab");
        assert_eq!(say(false, DIFFERS), DIFFERS);
    }

    #[test]
    fn a_run_of_many_files_stops_clean_at_an_error_and_a_cancel() {
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        const N: usize = 150;
        for i in 0..N {
            std::fs::create_dir_all(p(&format!("s/{}", i / 50))).unwrap();
            write(p(&format!("s/{}/{i}", i / 50)), format!("text {i}")).unwrap();
        }
        // every file is whole on at least one side, and nothing else lies about
        let whole = |to: &str| {
            let mut there = 0;
            for i in 0..N {
                let (a, b) = (read(p(&format!("s/{}/{i}", i / 50))), read(p(&format!("{to}/{}/{i}", i / 50))));
                let text = format!("text {i}").into_bytes();
                assert!(a.as_ref().is_ok_and(|a| *a == text) || b.as_ref().is_ok_and(|b| *b == text), "{i}");
                assert!(b.as_ref().is_err() || *b.as_ref().unwrap() == text, "{i}");
                there += b.is_ok() as usize;
            }
            walk(t.path(), &mut |q, _| assert!(!q.to_string_lossy().contains(".twin-"), "{}", q.display()));
            there
        };
        // a cancel in the midst of it
        let mut j = Job::copy("t", vec![(p("s"), p("one"))], false);
        while j.done() < 10 {
            j.step(Duration::from_micros(100));
        }
        drop(j);
        assert!(whole("one") >= 5);
        // things in the way and a source that is gone: each is asked about, the others go on
        std::fs::create_dir_all(p("two/1")).unwrap();
        write(p("two/1/70"), "mine").unwrap();
        let mut j = Job::copy("t", vec![], true);
        j.unfold(list(&[(p("s"), p("two"))], Way::Move, "", &Ctl::default()).unwrap());
        let gone = p("s/2/120");
        std::fs::remove_file(&gone).unwrap();
        assert_eq!((run(&mut j), j.ask.clone()), (Some(0), Some(p("two/1/70"))));
        j.answer(false, false);
        assert_eq!(run(&mut j), Some(7));
        assert!(j.current.ends_with("120"), "{}", j.current);
        j.answer(false, false);
        assert_eq!((run(&mut j), j.errors.len()), (None, 1));
        assert_eq!((read(p("two/1/70")).unwrap(), names(&p("s/1"))), (b"mine".to_vec(), vec!["70".to_string()]));
        assert!(!p("s/0").exists() && !p("s/2").exists() && names(&p("two/2")).len() == 49);
    }

    /// `cargo test -- --ignored --nocapture small_files`: the time per file beside that of the system's own program.
    /// The window is played: it looks at the job for 12 ms, and paints in between.
    #[ignore = "a measurement"]
    #[test]
    fn small_files_against_the_systems_program() {
        const N: u32 = 5000;
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        for i in 0..N {
            let d = p(&format!("s/{}", i / 500));
            std::fs::create_dir_all(&d).unwrap();
            write(d.join(format!("{i}.txt")), vec![7; 2000]).unwrap();
        }
        let each = |t: Instant| t.elapsed() / N;
        for round in 0..2 {
            let now = Instant::now();
            let mut j = Job::copy("t", vec![(p("s"), p(&format!("own{round}")))], false);
            while !j.step(Duration::from_millis(12)) {
                std::thread::sleep(Duration::from_millis(if j.slow() { 40 } else { 4 }));
            }
            assert!(j.errors.is_empty());
            let own = each(now);
            let now = Instant::now();
            let mut c = if cfg!(windows) { Command::new("robocopy") } else { Command::new("cp") };
            c.args(if cfg!(windows) { ["/E", "/NFL"] } else { ["-r", "-p"] })
                .arg(p("s"))
                .arg(p(&format!("sys{round}")));
            c.stdout(std::process::Stdio::null()).status().unwrap();
            eprintln!("per file: {own:?}, the system's program {:?}", each(now));
        }
    }

    #[cfg(windows)]
    #[test]
    fn marks_streams_and_times_come_along() {
        use std::os::windows::fs::{FileTimesExt, OpenOptionsExt};
        let t = tempfile::tempdir().unwrap();
        let p = |n: &str| t.path().join(n);
        std::fs::create_dir(p("d")).unwrap();
        write(p("d/a.txt"), "main").unwrap();
        write(p("d/a.txt:note"), "beside").unwrap();
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        for n in ["d/a.txt", "d"] {
            let f = std::fs::File::options().access_mode(0x100).custom_flags(0x0200_0000).open(p(n)).unwrap();
            f.set_times(std::fs::FileTimes::new().set_created(old).set_modified(old)).unwrap();
        }
        set_attrs(&p("d/a.txt"), [Some(true), Some(false), Some(true), None]).unwrap();
        set_attrs(&p("d"), [None, None, Some(true), None]).unwrap();
        let mut j = Job::copy("t", vec![(p("d"), p("e"))], false);
        assert_eq!(run(&mut j), None);
        let md = std::fs::metadata(p("e/a.txt")).unwrap();
        assert_eq!((md.created().unwrap(), md.modified().unwrap()), (old, old));
        assert_eq!(get_attrs(&p("e/a.txt")), [true, false, true, false]);
        assert_eq!(read(p("e/a.txt:note")).unwrap(), b"beside");
        assert!(get_attrs(&p("e"))[2] && std::fs::metadata(p("e")).unwrap().created().unwrap() == old);
        // a protected target is asked about although everything else is replaced, and stays as it was
        let plan = || Plan { over: 1, ..Default::default() };
        write(p("n"), "new").unwrap();
        let mut j = Job::copy_plan("t", vec![(p("n"), p("e/a.txt"))], true, plan());
        assert_eq!(run(&mut j), Some(1));
        j.answer(false, false);
        run(&mut j);
        assert_eq!(get_attrs(&p("e/a.txt")), [true, false, true, false]);
        let mut j = Job::copy_plan("t", vec![(p("n"), p("e/a.txt"))], true, plan());
        run(&mut j);
        j.answer(true, false);
        assert_eq!((run(&mut j), read(p("e/a.txt")).unwrap(), p("n").exists()), (None, b"new".to_vec(), false));
        // a write-protected original of a move that copies goes as well
        assert!(unlink(&p("d/a.txt")).is_ok());
        for n in ["d", "e"] {
            set_attrs(&p(n), [Some(false), None, Some(false), None]).unwrap();
        }
    }

    /// A move between two real drives, where the build folder and the temp folder lie on different ones.
    #[cfg(windows)]
    #[test]
    fn a_move_to_another_drive_takes_everything_along() {
        let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
        let (Ok(a), b) = (tempfile::tempdir_in(here), tempfile::tempdir().unwrap()) else { return };
        if same_dev(a.path(), b.path()) {
            return;
        }
        let (s, d) = (a.path().join("s"), b.path().join("d"));
        std::fs::create_dir_all(s.join("sub")).unwrap();
        write(s.join("sub/x"), vec![1; 300 << 10]).unwrap();
        write(s.join("sub/x:note"), "beside").unwrap();
        set_attrs(&s.join("sub/x"), [Some(true), None, Some(true), None]).unwrap();
        let mut j = Job::copy("t", vec![(s.clone(), d.clone())], true);
        j.conf.verify = true;
        assert_eq!((run(&mut j), &j.errors), (None, &vec![]), "{}", j.err_text);
        assert!(!s.exists());
        assert_eq!(
            (read(d.join("sub/x")).unwrap().len(), read(d.join("sub/x:note")).unwrap()),
            (300 << 10, b"beside".to_vec())
        );
        assert_eq!(get_attrs(&d.join("sub/x")), [true, true, true, false]);
        set_attrs(&d.join("sub/x"), [Some(false), None, None, None]).unwrap();
    }

    /// A move between two real drives: the memory drive and the one with the temp folder.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_move_to_another_drive_takes_everything_along() {
        use std::ffi::{c_char, c_int, c_void, CString};
        use std::os::unix::{ffi::OsStrExt, fs::symlink, fs::PermissionsExt};
        extern "C" {
            fn setxattr(p: *const c_char, n: *const c_char, v: *const c_void, size: usize, flags: c_int) -> c_int;
            fn getxattr(p: *const c_char, n: *const c_char, v: *mut c_void, size: usize) -> isize;
        }
        let (Ok(a), b) = (tempfile::tempdir_in("/dev/shm"), tempfile::tempdir().unwrap()) else { return };
        if same_dev(a.path(), b.path()) {
            return;
        }
        let (s, d) = (a.path().join("s"), b.path().join("d"));
        std::fs::create_dir_all(s.join("sub")).unwrap();
        write(s.join("sub/run.sh"), vec![1; 300 << 10]).unwrap();
        std::fs::set_permissions(s.join("sub/run.sh"), std::fs::Permissions::from_mode(0o750)).unwrap();
        symlink("run.sh", s.join("sub/link")).unwrap();
        symlink("nowhere", s.join("dead")).unwrap();
        let c = |p: &Path| CString::new(p.as_os_str().as_bytes()).unwrap();
        // SAFETY: all strings end with a zero, the sizes are those of the buffers
        let marked = unsafe {
            setxattr(c(&s.join("sub/run.sh")).as_ptr(), c"user.note".as_ptr(), b"hello".as_ptr().cast(), 5, 0) == 0
        };
        let mut j = Job::copy("t", vec![(s.clone(), d.clone())], true);
        j.conf.verify = true;
        assert_eq!((run(&mut j), &j.errors), (None, &vec![]), "{}", j.err_text);
        assert!(!s.exists() && names(a.path()).is_empty());
        assert_eq!(read(d.join("sub/link")).unwrap(), vec![1; 300 << 10]);
        assert_eq!(std::fs::metadata(d.join("sub/run.sh")).unwrap().permissions().mode() & 0o777, 0o750);
        assert_eq!(std::fs::read_link(d.join("dead")).unwrap(), Path::new("nowhere"));
        if marked {
            let mut v = [0u8; 5];
            // SAFETY: as above
            let n =
                unsafe { getxattr(c(&d.join("sub/run.sh")).as_ptr(), c"user.note".as_ptr(), v.as_mut_ptr().cast(), 5) };
            assert_eq!((n, &v), (5, b"hello"));
        } else {
            eprintln!("this drive takes no extended attributes");
        }
    }
}
