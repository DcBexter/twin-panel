//! Copies between this computer and servers, file by file: what happens to files that exist is asked, broken
//! copies go on where they stopped, files keep their time, and the speed limit of the transfers holds.
use super::{copydlg, extra, ftp, ftplink::Link, mech, more, tools, tr, wire, App, Arc, Dlg, Duration, Instant, Mutex};
use super::{egui, Path, PathBuf};
use crate::raw::Raw;
use ftp::{split_path, Item};
use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};

/// Folders nested deeper than this on a server are not followed (a server may answer anything).
pub const DEPTH: usize = 64;
/// Before a copy goes on, this many bytes at the joint are compared.
const TAIL: u64 = 4096;
/// More messages than this do not fit a window.
const SHOWN: usize = 12;
/// For `ftp_kit`: go on with what is there, beyond the choices of the copy window.
pub const RESUME: usize = 100;

/// Size and time (Unix seconds, 0 = not known) of a file.
#[derive(Clone, Copy, Default)]
pub struct Side {
    pub size: u64,
    pub time: i64,
}

pub enum Answer {
    /// `true` = for all that follow, too
    Over(bool),
    Skip(bool),
    Resume(bool),
    /// this one and all that follow: only when the source is newer
    Newer,
    Rename(String),
    Cancel,
}

/// What a copy found in the place of a file.
pub struct Clash {
    pub from: String,
    pub to: String,
    pub new: Side,
    pub old: Side,
    /// only what an earlier download left lies there, not the file itself
    pub part: bool,
    pub resume: bool,
    /// why the last answer did not work
    pub why: &'static str,
}

pub struct Question {
    clash: Clash,
    name: String,
    reply: Sender<Answer>,
    stop: tools::Stop,
}

/// The questions of all copies that run; the window shows the first.
pub type Asks = Arc<Mutex<VecDeque<Question>>>;

#[derive(Clone, Copy)]
pub enum Rule {
    Over,
    Skip,
    Resume,
    Newer,
}

/// What a copy takes along from the window.
#[derive(Clone, Default)]
pub struct Kit {
    pub de: bool,
    asks: Asks,
    /// kB/s, 0 = no limit; follows the setting while copies run
    rate: Arc<AtomicU32>,
    rule: Option<Rule>,
    /// only files of this kind (the pattern of the copy window)
    only: String,
    /// F6: what arrived whole goes at its source
    pub mv: bool,
    /// uploads get their name only when they are whole
    stage: bool,
    /// from server to server without a detour through this computer
    fxp: bool,
}

/// What to do with a file that exists.
enum Step {
    Over,
    Skip,
    Resume,
    Rename(String),
}

/// One copy at work in its thread.
pub struct Flow<'a> {
    pub kit: Kit,
    pub stop: &'a tools::Stop,
    pub note: &'a Mutex<String>,
    done: Cell<u64>,
    total: u64,
    /// what did not work; the copy goes on with the next file
    pub errs: Vec<String>,
    /// the target folders on the server, as far as this copy has seen them
    here: HashMap<String, Vec<Item>>,
    /// the targets written so far, in small letters: "A" and "a" of a server can be one file at the target
    made: HashSet<String>,
}

/// Reads or writes for a copy: counts for the display, keeps to the speed limit and ends when the copy is stopped.
pub struct Meter<'a, T> {
    io: T,
    flow: &'a Flow<'a>,
    name: String,
    told: Instant,
}

pub fn cancelled() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "cancelled")
}

/// The unfinished form of a download: it gets its name when it is complete.
pub fn part_of(to: &Path) -> PathBuf {
    let mut p = to.as_os_str().to_owned();
    p.push(".part");
    p.into()
}

/// A name that is one step of a path on a server, and nothing else.
pub fn server_name(n: &str) -> bool {
    !matches!(n, "" | "." | "..") && !n.contains('/') && !n.chars().any(char::is_control)
}

fn len(p: &Path) -> u64 {
    fs::metadata(p).map_or(0, |m| m.len())
}

pub fn unix(t: io::Result<std::time::SystemTime>) -> i64 {
    t.map_or(0, |t| chrono::DateTime::<chrono::Utc>::from(t).timestamp())
}

/// One entry of the folder `path` (`rel` below the root of the walk): noted, and a folder is walked later.
fn take(
    it: Item,
    (path, rel, depth): (&str, &str, usize),
    todo: &mut Vec<(String, usize)>,
    found: &mut Vec<(String, Item)>,
    errs: &mut Vec<String>,
) {
    if !server_name(&it.name) {
        errs.push(format!("{path}: {:?}", it.name));
        return;
    }
    let rel = if rel.is_empty() { it.name.clone() } else { format!("{rel}/{}", it.name) };
    if it.is_dir && it.link.is_none() {
        match depth < DEPTH {
            true => todo.push((rel.clone(), depth + 1)),
            false => errs.push(format!("{path}: > {DEPTH}")),
        }
    }
    found.push((rel, it));
}

/// Everything below the folder `root` of a server: paths relative to it, parents before what is in them.
/// Links are listed but not followed, so the walk ends and stays where it began. What could not be read comes
/// back as messages. This is also what searching or comparing a server needs.
pub fn tree(link: &Link, root: &str, stop: &tools::Stop, note: &Mutex<String>) -> io::Result<Tree> {
    let (mut found, mut errs) = (Vec::new(), Vec::new());
    let mut todo = vec![(String::new(), 0)];
    while let Some((rel, depth)) = todo.pop() {
        let path = if rel.is_empty() { root.to_string() } else { extra::rjoin(root, &rel) };
        extra::say(note, &path);
        let items = match link.run(stop, |c| c.list(&path)) {
            _ if stop.load(Relaxed) => return Err(cancelled()),
            Err(e) if link.is_closed() => return Err(e),
            Err(e) => {
                errs.push(format!("{path}: {e}"));
                continue;
            }
            Ok(v) => v,
        };
        for it in items {
            take(it, (&path, &rel, depth), &mut todo, &mut found, &mut errs);
        }
    }
    Ok((found, errs))
}

/// See `tree`: the entries, and what could not be read.
pub type Tree = (Vec<(String, Item)>, Vec<String>);

impl<T> Meter<'_, T> {
    /// How much may go through at once: with a limit about a tenth of a second's worth.
    fn cap(&self, n: usize) -> usize {
        match self.flow.kit.rate.load(Relaxed) as usize {
            0 => n,
            r => n.min((r * 1024 / 10).max(1)),
        }
    }

    fn check(&self) -> io::Result<()> {
        // not "Interrupted": that kind means "try again" to the transfer loops
        match self.flow.stop.load(Relaxed) {
            true => Err(io::Error::other("cancelled")),
            false => Ok(()),
        }
    }

    fn moved(&mut self, n: usize) {
        let f = self.flow;
        f.done.set(f.done.get() + n as u64);
        if self.told.elapsed() > Duration::from_millis(100) {
            self.told = Instant::now();
            extra::say(f.note, format!("{} %   {}", f.done.get() * 100 / f.total.max(f.done.get()).max(1), self.name));
        }
        let rate = f.kit.rate.load(Relaxed);
        if rate > 0 {
            std::thread::sleep(Duration::from_secs_f64(n as f64 / (rate as f64 * 1024.0)));
        }
    }
}

impl<T: Read> Read for Meter<'_, T> {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.check()?;
        let n = self.cap(b.len());
        let n = self.io.read(&mut b[..n])?;
        self.moved(n);
        Ok(n)
    }
}

impl<T: Write> Write for Meter<'_, T> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.check()?;
        let n = self.io.write(&b[..self.cap(b.len())])?;
        self.moved(n);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.io.flush()
    }
}

impl<T: Seek> Seek for Meter<'_, T> {
    fn seek(&mut self, p: SeekFrom) -> io::Result<u64> {
        self.io.seek(p)
    }
}

impl Kit {
    pub fn flow<'a>(self, stop: &'a tools::Stop, note: &'a Mutex<String>) -> Flow<'a> {
        Flow {
            kit: self,
            stop,
            note,
            done: Cell::new(0),
            total: 0,
            errs: vec![],
            here: HashMap::new(),
            made: HashSet::new(),
        }
    }
}

impl Flow<'_> {
    pub fn meter<'f, T>(&'f self, io: T, name: &str) -> Meter<'f, T> {
        Meter { io, flow: self, name: name.to_string(), told: Instant::now() - Duration::from_secs(1) }
    }

    /// The next part of the copy has this many bytes.
    pub fn begin(&mut self, total: u64) {
        self.done.set(0);
        self.total = total;
    }

    /// The end of the copy: what did not work, as one message.
    pub fn end(self) -> io::Result<()> {
        if self.errs.is_empty() {
            return Ok(());
        }
        let mut text = self.errs[..self.errs.len().min(SHOWN)].join("\n");
        if self.errs.len() > SHOWN {
            text += &format!("\n... (+{})", self.errs.len() - SHOWN);
        }
        Err(io::Error::other(text))
    }

    /// Notes what went wrong with one file. Err = there is no sense in going on.
    pub fn each(&mut self, name: &str, link: Option<&Link>, res: io::Result<()>) -> io::Result<()> {
        if self.stop.load(Relaxed) {
            return Err(cancelled());
        }
        match res {
            Err(e) if link.is_some_and(Link::is_closed) || e.kind() == io::ErrorKind::StorageFull => Err(e),
            Err(e) => {
                self.errs.push(format!("{name}: {e}"));
                Ok(())
            }
            Ok(()) => Ok(()),
        }
    }

    /// What to do with a file that exists: as the person said for all, else as they say now.
    /// One that this copy wrote itself is never replaced without a question of its own.
    fn clash(&mut self, mut c: Clash) -> io::Result<Step> {
        let mut again = self.made.contains(&c.to.to_lowercase());
        c.resume &= !again;
        loop {
            // lists give minutes only, so a difference below one is none
            let newer = (c.new.time != 0 && c.old.time != 0).then(|| c.new.time > c.old.time + 60);
            let answer = match (self.kit.rule, newer) {
                // a piece of an earlier download is asked about in any case, unless it goes on
                (Some(Rule::Resume), _) if c.resume => return Ok(Step::Resume),
                (Some(Rule::Resume), _) if !c.part && c.old.size == c.new.size => return Ok(Step::Skip),
                (Some(Rule::Over), _) if !c.part && !again => return Ok(Step::Over),
                (Some(Rule::Skip), _) if !c.part => return Ok(Step::Skip),
                (Some(Rule::Newer), Some(newer)) if !c.part && !again => {
                    return Ok(if newer { Step::Over } else { Step::Skip })
                }
                _ => self.ask(&mut c)?,
            };
            let mut all = |on: bool, rule: Rule| {
                if on {
                    self.kit.rule = Some(rule);
                }
            };
            match answer {
                Answer::Over(on) => {
                    all(on, Rule::Over);
                    return Ok(Step::Over);
                }
                Answer::Skip(on) => {
                    all(on, Rule::Skip);
                    return Ok(Step::Skip);
                }
                Answer::Resume(on) => {
                    all(on, Rule::Resume);
                    return Ok(Step::Resume);
                }
                Answer::Newer => {
                    all(true, Rule::Newer);
                    again = false;
                }
                Answer::Rename(n) => return Ok(Step::Rename(n)),
                Answer::Cancel => {
                    self.stop.store(true, Relaxed);
                    return Err(cancelled());
                }
            }
        }
    }

    /// Puts the question to the window and waits for the answer.
    fn ask(&self, c: &mut Clash) -> io::Result<Answer> {
        let (reply, rx) = channel();
        let name = split_path(&c.to.replace('\\', "/")).1.to_string();
        let clash = Clash { from: c.from.clone(), to: c.to.clone(), ..*c };
        c.why = "";
        let q = Question { clash, name, reply, stop: self.stop.clone() };
        self.kit.asks.lock().unwrap_or_else(|p| p.into_inner()).push_back(q);
        loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(a) => return Ok(a),
                Err(RecvTimeoutError::Timeout) if !self.stop.load(Relaxed) => {}
                Err(_) => return Err(cancelled()),
            }
        }
    }

    /// The last bytes of a piece are the same here and there. A server that does not show them counts as "no".
    fn joins(&self, link: &Link, remote: &str, local: &mut File, have: u64) -> io::Result<bool> {
        let from = have - have.min(TAIL);
        let (mut there, mut here) = (Vec::new(), Vec::new());
        let got = link.run(self.stop, |c| c.get_at(remote, &mut there, Some(have), from));
        if let Err(e) = got {
            return if link.is_closed() { Err(e) } else { Ok(false) };
        }
        local.seek(SeekFrom::Start(from))?;
        local.take(have - from).read_to_end(&mut here)?;
        Ok(there == here)
    }

    // ----- from a server -----

    /// Copies files and whole folders of a server to the paths beside them.
    pub fn down(&mut self, link: &Link, items: Vec<(String, Item, PathBuf)>) -> io::Result<()> {
        let (mut work, mut left) = (Vec::new(), Vec::new());
        for (from, it, to) in items {
            if !it.is_dir {
                work.push((from, it, to));
                continue;
            }
            if self.kit.mv && it.link.is_some() {
                // what it leads to lives elsewhere and must not be emptied
                self.errs.push(format!("{from}: {}", link_left(self.kit.de)));
                continue;
            }
            for (rel, i) in self.below(link, &from)? {
                // each step of the path is checked, so nothing lands outside of `to`
                if !rel.split('/').all(extra::ok_name) {
                    let bad = tr(self.kit.de, "Name hier nicht möglich", "name not possible here");
                    self.errs.push(format!("{from}/{rel}: {bad}"));
                    continue;
                }
                let target = rel.split('/').fold(to.clone(), |p, s| p.join(s));
                work.push((extra::rjoin(&from, &rel), i, target));
            }
            work.push((from, it, to));
        }
        work.retain(|w| self.wanted(&w.1));
        self.begin(work.iter().map(|w| w.1.size).sum());
        for (from, it, to) in work {
            let res = match it.is_dir {
                true => fs::create_dir_all(&to).map(|_| left.push(from.clone())),
                false => {
                    self.down_file(link, &from, it.clone(), to).and_then(|got| self.taken_down(link, &from, &it, got))
                }
            };
            self.each(&from, Some(link), res)?;
        }
        if self.kit.mv {
            self.empty_folders(link, left)?;
        }
        Ok(())
    }

    /// A move: the server's file goes once the copy here has the size the server names now. `got` = the bytes that
    /// arrived, None = the file was left out.
    fn taken_down(&mut self, link: &Link, from: &str, it: &Item, got: Option<u64>) -> io::Result<()> {
        let Some(got) = got.filter(|_| self.kit.mv) else { return Ok(()) };
        // a server without SIZE has only its listing to go by
        let sure = link.run(self.stop, |c| Ok(!c.as_text(from) && c.size(from).unwrap_or(it.size) == got))?;
        let_go(self.kit.de, sure, || link.run(self.stop, |c| c.delete(from)))
    }

    /// The folders of a move that came to be empty on the server, the deepest first. One that still holds something
    /// stays: some servers would delete it with all that is in it.
    fn empty_folders(&mut self, link: &Link, mut dirs: Vec<String>) -> io::Result<()> {
        dirs.sort_by_key(|d| std::cmp::Reverse(d.len()));
        for dir in dirs {
            let res = link.run(self.stop, |c| {
                c.forget();
                if !c.list(&dir)?.is_empty() {
                    return Ok(());
                }
                let _ = c.cwd("/"); // no server removes the folder it stands in
                c.rmdir(&dir)
            });
            self.each(&dir, Some(link), res)?;
        }
        Ok(())
    }

    /// The type filter: only fitting files, and then no folders without any.
    fn wanted(&self, it: &Item) -> bool {
        self.kit.only.is_empty() || (!it.is_dir && mech::wild(&self.kit.only, &it.name))
    }

    /// `tree` for a copy: links to folders are left out, and said so.
    fn below(&mut self, link: &Link, from: &str) -> io::Result<Vec<(String, Item)>> {
        let (mut items, errs) = tree(link, from, self.stop, self.note)?;
        self.errs.extend(errs);
        let left = link_left(self.kit.de);
        items.retain(|(rel, i)| {
            let ok = !i.is_dir || i.link.is_none();
            if !ok {
                self.errs.push(format!("{from}/{rel}: {left}"));
            }
            ok
        });
        Ok(items)
    }

    /// One file from a server to `to`. Returns its size here, None = it was left out.
    pub fn down_file(&mut self, link: &Link, from: &str, mut it: Item, to: PathBuf) -> io::Result<Option<u64>> {
        let time = link.run(self.stop, |c| {
            // the listing has the size of the link itself
            if it.link.is_some() {
                it.size = c.size(from).unwrap_or(0);
            }
            Ok(c.time(from, &it))
        })?;
        let text = link.run(self.stop, |c| Ok(c.as_text(from)))?;
        let new = Side { size: it.size, time };
        let mut joins = |f: &Self, file: &mut File, have: u64| f.joins(link, from, file, have);
        // the end of a piece says little about the rest: a source that is to go is fetched anew
        let resume = !text && !self.kit.mv;
        let Some((to, file, have)) = self.place(from, new, to, resume, &mut joins)? else { return Ok(None) };
        let mut got = 0;
        let res = self.fetch(link, from, &file, have).and_then(|_| {
            if self.kit.mv {
                File::options().write(true).open(&file)?.sync_all()?;
            }
            got = len(&file);
            match text || got >= it.size {
                true => Ok(()),
                false => Err(io::Error::new(io::ErrorKind::UnexpectedEof, format!("{got} < {}", it.size))),
            }
        });
        let res = finish(res, &file, &to, time);
        if res.is_ok() {
            self.made.insert(to.display().to_string().to_lowercase());
        }
        wire::log(4, res.is_err() as usize, &format!("FTP download: {from} -> {}", to.display()));
        res.map(|_| Some(got))
    }

    /// Settles where a download goes: its name, the file written first, and how much of it is there already.
    /// None = it is left out. `joins` compares the end of a piece with the server's file.
    pub fn place(
        &mut self,
        from: &str,
        new: Side,
        mut to: PathBuf,
        mut resume: bool,
        joins: &mut dyn FnMut(&Self, &mut File, u64) -> io::Result<bool>,
    ) -> io::Result<Option<(PathBuf, PathBuf, u64)>> {
        let de = self.kit.de;
        let mut why = "";
        to.parent().map(fs::create_dir_all).transpose()?;
        loop {
            let part = part_of(&to);
            let there = fs::symlink_metadata(&to).ok();
            if there.is_none() && fs::symlink_metadata(&part).is_err() {
                return Ok(Some((to, part, 0)));
            }
            let there = there.is_some();
            let (clash, piece) = download_clash(de, (from, new), (&to, &part), there, (resume, why))?;
            match (self.clash(clash)?, piece) {
                (Step::Skip, _) => return Ok(None),
                (Step::Resume, Some(p)) => {
                    let have = len(&p);
                    if joins(self, &mut File::open(&p)?, have)? {
                        self.done.set(self.done.get() + have);
                        return Ok(Some((to, p, have)));
                    }
                    (resume, why) = (false, no_fit(de));
                }
                (Step::Rename(n), _) if !extra::ok_name(&n) => why = tr(de, "Ungültiger Name", "Invalid name"),
                (Step::Rename(n), _) if fs::symlink_metadata(to.with_file_name(&n)).is_ok() => why = taken(de),
                (Step::Rename(n), _) => to = to.with_file_name(n),
                _ => return Ok(Some((to, part, 0))),
            }
        }
    }

    /// The bytes of a server's file behind the first `have` go to the end of `file`.
    fn fetch(&self, link: &Link, from: &str, file: &Path, have: u64) -> io::Result<()> {
        let f = match have {
            0 => File::create(file)?,
            _ => File::options().append(true).open(file)?,
        };
        let mut w = self.meter(io::BufWriter::new(f), from);
        link.run(self.stop, |c| c.get_at(from, &mut w, None, have))?;
        w.flush()
    }

    /// Deletes files and whole folders on a server. A link goes, not what it leads to.
    pub fn gone(&mut self, link: &Link, items: Vec<(String, Item)>) -> io::Result<()> {
        for (path, it) in items {
            let mut all = vec![(path.clone(), it.clone())];
            if it.is_dir && it.link.is_none() {
                let (below, errs) = tree(link, &path, self.stop, self.note)?;
                self.errs.extend(errs);
                all.extend(below.into_iter().map(|(rel, i)| (extra::rjoin(&path, &rel), i)));
            }
            // what is inside comes behind its folder in the list, and goes first
            for (path, it) in all.into_iter().rev() {
                extra::say(self.note, &path);
                let res = link.run(self.stop, |c| match it.is_dir && it.link.is_none() {
                    true => {
                        let _ = c.cwd("/"); // no server removes the folder it stands in
                        c.rmdir(&path)
                    }
                    false => c.delete(&path),
                });
                wire::log(4, res.is_err() as usize, &format!("FTP delete: {path}"));
                self.each(&path, Some(link), res)?;
            }
        }
        Ok(())
    }

    // ----- to a server -----

    /// Copies files and whole folders of this computer to the server paths beside them.
    pub fn up(&mut self, link: &Link, items: Vec<(PathBuf, String)>) -> io::Result<()> {
        let mut work = Vec::new();
        let mut todo: Vec<(PathBuf, String)> = items.into_iter().rev().collect();
        while let Some((from, to)) = todo.pop() {
            if self.stop.load(Relaxed) {
                return Err(cancelled());
            }
            extra::say(self.note, from.display());
            let res = self.up_look(&from, &to, &mut todo, &mut work);
            self.each(&from.text(), None, res)?;
        }
        self.begin(work.iter().filter_map(|w| w.2.map(|s| s.size)).sum());
        let mut left = Vec::new();
        for (from, to, side) in work {
            let name = from.text();
            let res = match side {
                None => self.make_dir(link, &to).map(|_| left.push(from)),
                Some(new) => self.up_file(link, &from, new, to),
            };
            self.each(&name, Some(link), res)?;
        }
        // a filter makes no empty folders on the server, so none go here
        if self.kit.mv && self.kit.only.is_empty() {
            for dir in left.iter().rev() {
                let _ = fs::remove_dir(dir); // one that still holds something stays
            }
        }
        Ok(())
    }

    /// One file of this computer to the server path `to`; a move deletes it once the server has all of it.
    fn up_file(&mut self, link: &Link, from: &Path, new: Side, to: String) -> io::Result<()> {
        let before = extra::stamp(from);
        let sent = self.send(link, (&from.display().to_string(), new), to, None, &mut |_| File::open(from))?;
        let Some(sure) = sent.filter(|_| self.kit.mv) else { return Ok(()) };
        // written to while it was on its way: the server has something else
        let same = before.is_some() && extra::stamp(from) == before;
        let_go(self.kit.de, sure && same, || fs::remove_file(from))
    }

    /// One thing to upload: a file goes to `work`, the content of a folder to `todo`.
    fn up_look(
        &mut self,
        from: &Path,
        to: &str,
        todo: &mut Vec<(PathBuf, String)>,
        work: &mut Vec<(PathBuf, String, Option<Side>)>,
    ) -> io::Result<()> {
        let de = self.kit.de;
        let meta = fs::symlink_metadata(from)?;
        if meta.file_type().is_symlink() {
            // it may point anywhere, also back up
            return Err(io::Error::other(tr(de, "Verweis ausgelassen", "link left out")));
        }
        if !meta.is_dir() {
            let name = from.file_name().unwrap_or_default().to_string_lossy();
            if self.kit.only.is_empty() || mech::wild(&self.kit.only, &name) {
                work.push((from.into(), to.into(), Some(Side { size: meta.len(), time: unix(meta.modified()) })));
            }
            return Ok(());
        }
        work.push((from.into(), to.into(), None));
        for e in fs::read_dir(from)? {
            let e = e?;
            match e.file_name().to_str().filter(|n| server_name(n)) {
                Some(n) => todo.push((e.path(), extra::rjoin(to, n))),
                None => {
                    self.errs.push(format!("{}: {}", e.path().display(), tr(de, "Ungültiger Name", "Invalid name")))
                }
            }
        }
        Ok(())
    }

    /// What the server has under this path.
    fn there(&mut self, link: &Link, path: &str) -> io::Result<Option<Item>> {
        let (dir, name) = split_path(path);
        if !self.here.contains_key(dir) {
            let items = link.run(self.stop, |c| {
                c.forget();
                c.list(dir)
            })?;
            self.here.insert(dir.to_string(), items);
        }
        let list = &self.here[dir];
        if let Some(i) = list.iter().find(|i| i.name == name) {
            return Ok(Some(i.clone()));
        }
        // hidden names are not listed, and to some servers "A" and "a" are the same
        if name.starts_with('.') || list.iter().any(|i| i.name.to_lowercase() == name.to_lowercase()) {
            let size = link.run(self.stop, |c| Ok(c.size(path).ok()))?;
            return Ok(size.map(|size| Item { name: name.into(), size, ..Default::default() }));
        }
        Ok(None)
    }

    /// Makes a folder on the server unless it is there.
    pub fn make_dir(&mut self, link: &Link, path: &str) -> io::Result<()> {
        if !self.kit.only.is_empty() {
            return Ok(()); // made when a fitting file comes
        }
        let (dir, name) = split_path(path);
        match self.there(link, path)? {
            Some(i) if i.is_dir => return Ok(()),
            Some(_) => return Err(io::Error::other(taken(self.kit.de))),
            None => {}
        }
        // a hidden folder is there although it is not listed
        link.run(self.stop, |c| c.mkdir(path).or_else(|e| c.cwd(path).map_err(|_| e)))?;
        self.here.entry(dir.to_string()).or_default().push(Item {
            name: name.into(),
            is_dir: true,
            ..Default::default()
        });
        Ok(())
    }

    /// The folders of a path that a filtered upload has not made yet.
    fn make_parents(&mut self, link: &Link, path: &str) -> io::Result<()> {
        if self.kit.only.is_empty() {
            return Ok(());
        }
        let dir = split_path(path).0.to_string();
        if self.here.contains_key(&dir) || link.run(self.stop, |c| Ok(c.cwd(&dir).is_ok()))? {
            return Ok(());
        }
        self.make_parents(link, &dir)?;
        link.run(self.stop, |c| c.mkdir(&dir))?;
        self.here.insert(dir, vec![]);
        Ok(())
    }

    /// One file to the server path `to`; `open` gives its content once that is needed, unless the server `other` that
    /// has the file can send it itself. Returns whether the server named the size that was sent, None = the file was
    /// left out.
    // By default the server's old file is replaced in place: that keeps its owner and rights, and a broken upload can
    // be resumed. Writing beside it first (`stage`) is a choice of the page "FTP".
    fn send(
        &mut self,
        link: &Link,
        (from, new): (&str, Side),
        to: String,
        other: Option<&Link>,
        open: &mut dyn FnMut(&mut Self) -> io::Result<File>,
    ) -> io::Result<Option<bool>> {
        self.make_parents(link, &to)?;
        let mut file = None;
        let Some((to, have)) = self.settle(link, (from, new), to, &mut file, open)? else { return Ok(None) };
        let (at, old) = self.stage(link, &to, have)?;
        let past = match other {
            Some(a) if have == 0 => self.straight(a, link, (from, new.size), &at)?,
            _ => false,
        };
        let res = match past {
            true => Ok(Some(true)),
            false => self.pour(link, from, (&at, have), file, open),
        };
        if new.time != 0 && res.is_ok() {
            link.run(self.stop, |c| {
                c.set_time(&at, new.time);
                Ok(())
            })?;
        }
        let res = if at == to { res } else { self.publish(link, &at, &to, old, res) };
        let (dir, name) = split_path(&to);
        match (&res, self.here.get_mut(dir)) {
            (Ok(_), Some(v)) => {
                self.made.insert(to.to_lowercase());
                v.retain(|i| i.name != name);
                v.push(Item { name: name.into(), size: new.size, mtime: new.time, ..Default::default() });
            }
            // what a broken upload left there is looked up again
            _ => drop(self.here.remove(dir)),
        }
        wire::log(4, res.is_err() as usize, &format!("FTP upload: {from} -> {to}"));
        res
    }

    /// The bytes of `file` (else of what `open` gives) behind the first `have` go to `at`. Returns whether the server
    /// has as many as were sent.
    fn pour(
        &mut self,
        link: &Link,
        from: &str,
        (at, have): (&str, u64),
        file: Option<File>,
        open: &mut dyn FnMut(&mut Self) -> io::Result<File>,
    ) -> io::Result<Option<bool>> {
        let mut f = match file {
            Some(f) => f,
            None => open(self)?,
        };
        self.done.set(self.done.get() + have);
        link.run(self.stop, |c| {
            let sent = c.put_at(at, &mut self.meter(&mut f, from), have)?;
            // a server that tells no sizes is believed; a move keeps its source then
            let sure = match c.size(at) {
                Ok(n) if n != sent && !c.as_text(at) => {
                    return Err(io::Error::new(io::ErrorKind::UnexpectedEof, format!("{n} != {sent}")))
                }
                n => n.is_ok_and(|n| n == sent),
            };
            Ok(Some(sure))
        })
    }

    /// Lets the server `a` send its file straight to `at` on the server `b`. False = it has to go through this
    /// computer: that is so unless the page "FTP" says otherwise, and from the first time on that the two servers do
    /// not do it or nobody can tell whether all of it arrived.
    fn straight(&mut self, a: &Link, b: &Link, (from, size): (&str, u64), at: &str) -> io::Result<bool> {
        // the speed limit only counts for what comes through here; one connection cannot play both servers
        if !self.kit.fxp || self.kit.rate.load(Relaxed) > 0 || std::ptr::eq(a, b) {
            return Ok(false);
        }
        // the ends of its lines are changed on the way; the next file may go straight again
        if a.run(self.stop, |c| Ok(c.as_text(from)))? || b.run(self.stop, |c| Ok(c.as_text(at)))? {
            return Ok(false);
        }
        extra::say(
            self.note,
            format!("{from}  ({})", tr(self.kit.de, "von Server zu Server", "from server to server")),
        );
        let res = a.run(self.stop, |x| {
            b.run(self.stop, |y| {
                ftp::direct(x, y, (from, at), self.stop)?;
                let (there, here) = (y.size(at)?, x.size(from).unwrap_or(size));
                match there == here {
                    true => Ok(()),
                    false => Err(io::Error::other(format!("{there} != {here}"))),
                }
            })
        });
        if self.stop.load(Relaxed) {
            return Err(cancelled());
        }
        if let Err(e) = res {
            if a.is_closed() || b.is_closed() {
                return Err(e);
            }
            self.kit.fxp = false;
            wire::log(4, 1, &format!("FTP {} -> {}: {e}", a.end, b.end));
            return Ok(false);
        }
        self.done.set(self.done.get() + size * 2);
        Ok(true)
    }

    /// The name an upload is written under, and the file it replaces: `to` itself, or a name beside it. It stays `to`
    /// where a new file in its place would lose something: the start of a resumed one, what a link leads to, rights
    /// the server will not set (a hidden file does not even show them).
    fn stage(&mut self, link: &Link, to: &str, have: u64) -> io::Result<(String, Option<Item>)> {
        let own = (to.to_string(), None);
        if !self.kit.stage || have > 0 {
            return Ok(own);
        }
        let old = self.there(link, to)?;
        let (dir, name) = split_path(to);
        if let Some(o) = &old {
            let listed = self.here.get(dir).is_some_and(|v| v.iter().any(|i| i.name == name));
            // the rights it has already: this changes nothing and tells whether the server can do it
            let keeps = |m: u32| link.run(self.stop, |c| Ok(c.chmod(to, m).is_ok()));
            if !listed || o.link.is_some() || !o.mode.map_or(Ok(true), keeps)? {
                return Ok(own);
            }
        }
        // the ending decides whether it travels as text, so it stays
        let ext = name.rsplit_once('.').map_or(String::new(), |x| format!(".{}", x.1));
        let any = std::hash::BuildHasher::hash_one(&std::collections::hash_map::RandomState::new(), to) as u32;
        Ok((extra::rjoin(dir, &format!("twin-{any:08x}{ext}")), old))
    }

    /// Gives the upload `at` its name, or takes it away when it failed.
    fn publish(
        &mut self,
        link: &Link,
        at: &str,
        to: &str,
        old: Option<Item>,
        res: io::Result<Option<bool>>,
    ) -> io::Result<Option<bool>> {
        let de = self.kit.de;
        let res = res.and_then(|sure| {
            let left = link.run(self.stop, |c| replace(c, at, to, old.as_ref(), de))?;
            self.errs.extend(left);
            Ok(sure)
        });
        if res.is_err() && !link.is_closed() {
            // also after a stop
            let _ = link.run(&tools::Stop::default(), |c| c.delete(at));
        }
        res
    }

    /// Settles where an upload goes and how much of it is there already. None = it is left out.
    fn settle(
        &mut self,
        link: &Link,
        (from, new): (&str, Side),
        mut to: String,
        file: &mut Option<File>,
        open: &mut dyn FnMut(&mut Self) -> io::Result<File>,
    ) -> io::Result<Option<(String, u64)>> {
        let de = self.kit.de;
        let mut why = "";
        // as in `down_file`: no source goes for a piece of which only the end was compared
        let mut resume = !self.kit.mv && !link.run(self.stop, |c| Ok(c.as_text(&to)))?;
        loop {
            let Some(mut old) = self.there(link, &to)? else { return Ok(Some((to, 0))) };
            let clash = self.upload_clash(link, (from, new), &to, &mut old, (resume, why))?;
            match self.clash(clash)? {
                Step::Skip => return Ok(None),
                Step::Over => return Ok(Some((to, 0))),
                Step::Resume => {
                    if self.joins_opened(link, &to, old.size, file, open)? {
                        return Ok(Some((to, old.size)));
                    }
                    (resume, why) = (false, no_fit(de));
                }
                Step::Rename(n) => match self.free_name_there(link, &to, &n)? {
                    Ok(other) => to = other,
                    Err(e) => why = e,
                },
            }
        }
    }

    /// What stands in the way of an upload to `to`: `old` is what the server has there.
    fn upload_clash(
        &mut self,
        link: &Link,
        (from, new): (&str, Side),
        to: &str,
        old: &mut Item,
        (resume, why): (bool, &'static str),
    ) -> io::Result<Clash> {
        if old.is_dir {
            return Err(io::Error::other(is_folder(self.kit.de)));
        }
        let time = link.run(self.stop, |c| {
            if old.link.is_some() {
                old.size = c.size(to).unwrap_or(0);
            }
            Ok(c.time(to, old))
        })?;
        Ok(Clash {
            from: from.to_string(),
            to: to.to_string(),
            new,
            old: Side { size: old.size, time },
            part: false,
            resume: resume && (1..new.size).contains(&old.size),
            why,
        })
    }

    /// Whether the `have` bytes at `to` are the start of the source, which is opened for this once.
    fn joins_opened(
        &mut self,
        link: &Link,
        to: &str,
        have: u64,
        file: &mut Option<File>,
        open: &mut dyn FnMut(&mut Self) -> io::Result<File>,
    ) -> io::Result<bool> {
        let f = match file {
            Some(f) => f,
            None => file.insert(open(self)?),
        };
        self.joins(link, to, f, have)
    }

    /// The path for the new name `n` beside `to`; the inner error says why that name will not do.
    fn free_name_there(&mut self, link: &Link, to: &str, n: &str) -> io::Result<Result<String, &'static str>> {
        let de = self.kit.de;
        if !server_name(n) {
            return Ok(Err(tr(de, "Ungültiger Name", "Invalid name")));
        }
        let other = extra::rjoin(split_path(to).0, n);
        Ok(match self.there(link, &other)? {
            Some(_) => Err(taken(de)),
            None => Ok(other),
        })
    }

    /// Copies from one server to another (or the same) by way of a file on this computer, or directly (`straight`).
    pub fn across(&mut self, a: &Link, b: &Link, items: Vec<(String, Item, String)>) -> io::Result<()> {
        let mut work = Vec::new();
        for (from, it, to) in items {
            if a.end.eq_ignore_ascii_case(&b.end) && format!("{to}/").starts_with(&format!("{from}/")) {
                let own = tr(self.kit.de, "Quelle und Ziel sind gleich", "source and target are the same");
                self.errs.push(format!("{from}: {own}"));
                continue;
            }
            work.push((from.clone(), it.clone(), to.clone()));
            if it.is_dir {
                let below = self.below(a, &from)?;
                work.extend(below.into_iter().map(|(r, i)| (extra::rjoin(&from, &r), i, extra::rjoin(&to, &r))));
            }
        }
        work.retain(|w| self.wanted(&w.1));
        self.begin(work.iter().map(|w| w.1.size * 2).sum()); // each byte comes and goes
        for (from, it, to) in work {
            let res = match it.is_dir {
                true => self.make_dir(b, &to),
                false => self.across_file(a, b, &from, it, to).map(|_| ()),
            };
            self.each(&from, Some(if a.is_closed() { a } else { b }), res)?;
        }
        Ok(())
    }

    fn across_file(&mut self, a: &Link, b: &Link, from: &str, mut it: Item, to: String) -> io::Result<Option<bool>> {
        let time = a.run(self.stop, |c| {
            if it.link.is_some() {
                it.size = c.size(from).unwrap_or(0);
            }
            Ok(c.time(from, &it))
        })?;
        let text = a.run(self.stop, |c| Ok(c.as_text(from)))?;
        self.send(b, (from, Side { size: it.size, time }), to, Some(a), &mut |f| {
            let between = tempfile::NamedTempFile::new()?;
            f.fetch(a, from, between.path(), 0)?;
            let got = len(between.path());
            if !text && got < it.size {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, format!("{got} < {}", it.size)));
            }
            between.reopen()
        })
    }
}

/// What stands in the way of a download to `to`, and the piece it could go on with. `there`: the file itself
/// lies there, not only its unfinished form.
fn download_clash(
    de: bool,
    (from, new): (&str, Side),
    (to, part): (&Path, &PathBuf),
    there: bool,
    (resume, why): (bool, &'static str),
) -> io::Result<(Clash, Option<PathBuf>)> {
    if to.is_dir() || part.is_dir() {
        return Err(io::Error::other(is_folder(de)));
    }
    // a whole piece only lacks its name; a whole file needs nothing
    let fits = |p: &Path| p.is_file() && len(p) > 0 && len(p) < new.size + (p == part.as_path()) as u64;
    let piece = [part.as_path(), to].into_iter().find(|p| p.is_file()).filter(|p| fits(p)).map(Path::to_path_buf);
    let shown = if there { to } else { part.as_path() };
    let m = fs::metadata(shown);
    let old = m.map_or(Side::default(), |m| Side { size: m.len(), time: unix(m.modified()) });
    let clash = Clash {
        from: from.to_string(),
        to: shown.display().to_string(),
        new,
        old,
        part: !there,
        resume: resume && piece.is_some(),
        why,
    };
    Ok((clash, piece))
}

/// The end of a download: a complete file gets its time and its name; an empty rest of a failed one goes.
pub fn finish(res: io::Result<()>, file: &Path, to: &Path, time: i64) -> io::Result<()> {
    if res.is_err() {
        if len(file) == 0 {
            let _ = fs::remove_file(file);
        }
        return res;
    }
    if let Some(t) = u64::try_from(time).ok().filter(|t| *t > 0) {
        // a file system without times still has the content
        let when = std::time::UNIX_EPOCH + Duration::from_secs(t);
        let _ = File::options().write(true).open(file).and_then(|f| f.set_modified(when));
    }
    match file == to {
        true => Ok(()),
        false => fs::rename(file, to),
    }
}

/// Renames the whole upload `at` to `to`. The file `old` there gives way only for the moment of the renaming, and
/// comes back when that fails. Returns what is to be told although it went well.
fn replace(c: &mut ftp::Ftp, at: &str, to: &str, old: Option<&Item>, de: bool) -> io::Result<Option<String>> {
    if let Some(m) = old.and_then(|o| o.mode) {
        c.chmod(at, m)?;
    }
    match c.rename(at, to) {
        // most servers replace what is there
        Err(_) if old.is_some() => {}
        res => return res.map(|_| None),
    }
    let aside = format!("{at}.old");
    let named = || format!("{} {aside}", tr(de, "Die alte Datei heißt jetzt", "The old file is now called"));
    c.rename(to, &aside)?;
    if let Err(e) = c.rename(at, to) {
        return Err(match c.rename(&aside, to) {
            Ok(()) => e,
            Err(_) => io::Error::other(format!("{e}. {}", named())),
        });
    }
    Ok(c.delete(&aside).err().map(|e| format!("{to}: {e}. {}", named())))
}

/// The end of a move of one file: the source goes when the target is known to be whole, else it stays and that is said.
fn let_go(de: bool, sure: bool, go: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    if sure {
        return go();
    }
    Err(io::Error::other(tr(
        de,
        "Kopiert, aber die Größe am Ziel ließ sich nicht bestätigen. Die Quelle bleibt.",
        "Copied, but the size at the target could not be confirmed. The source stays.",
    )))
}

fn link_left(de: bool) -> &'static str {
    tr(de, "Verweis auf einen Ordner ausgelassen", "link to a folder left out")
}

fn is_folder(de: bool) -> &'static str {
    tr(de, "Dort liegt ein Ordner mit diesem Namen", "A folder of this name lies there")
}

fn taken(de: bool) -> &'static str {
    tr(de, "Name existiert bereits", "Name already exists")
}

fn no_fit(de: bool) -> &'static str {
    tr(
        de,
        "Fortsetzen geht nicht: Das vorhandene Stück passt nicht zur Quelle.",
        "It cannot go on: the piece there does not fit the source.",
    )
}

impl App {
    /// What a copy needs of the window; `over` is the choice of the copy window, `only` its type filter.
    pub fn ftp_kit(&self, over: usize, only: &str) -> Kit {
        self.x.ftp_rate.store(copydlg::rate(&self.set), Relaxed);
        Kit {
            de: self.de,
            asks: self.x.ftp_asks.clone(),
            rate: self.x.ftp_rate.clone(),
            // the choices servers do not have are asked about
            rule: match over {
                1 => Some(Rule::Over),
                2 => Some(Rule::Skip),
                3 => Some(Rule::Newer),
                RESUME => Some(Rule::Resume),
                _ => None,
            },
            only: only.to_string(),
            mv: false,
            stage: self.set.on("ftp.zwischenname"),
            fxp: self.set.on("ftp.direkt"),
        }
    }

    /// A copy waits for an answer.
    pub fn ftp_asks(&self) -> bool {
        self.x.ftp_asks.lock().is_ok_and(|q| q.iter().any(|q| !q.stop.load(Relaxed)))
    }

    /// Shows the question of a copy that found a file in its way; true = it is on screen.
    pub fn ftp_question(&mut self, ctx: &egui::Context) -> bool {
        // a copy beside the window's work waits until the window is free for it
        if self.busy.is_none() && !matches!(self.dlg, Dlg::None) {
            return false;
        }
        let asks = self.x.ftp_asks.clone();
        let mut asks = asks.lock().unwrap_or_else(|p| p.into_inner());
        asks.retain(|q| !q.stop.load(Relaxed));
        let Some(q) = asks.front_mut() else { return false };
        if let Some(a) = question_ui(ctx, self.de, q, &self.opts.fmt) {
            if let Some(q) = asks.pop_front() {
                let _ = q.reply.send(a);
            }
        }
        true
    }
}

/// The window of one question; Some = the answer.
fn question_ui(ctx: &egui::Context, de: bool, q: &mut Question, fmt: &mech::Fmt) -> Option<Answer> {
    let c = &q.clash;
    let mut answer = None;
    let r = more::modal(ctx, "ftpask").show(ctx, |ui| {
        ui.set_width(460.0);
        clash_files(ui, de, c, fmt);
        clash_buttons(ui, de, c, &mut answer);
        clash_rename(ui, de, &mut q.name, &mut answer);
        ui.separator();
        if more::buttons(ui, |ui| more::push(ui, tr(de, "Abbrechen", "Cancel"))) {
            answer = Some(Answer::Cancel);
        }
    });
    if r.should_close() {
        answer = Some(Answer::Cancel);
    }
    answer
}

/// What is asked about: the two files, and why the last answer did not work.
fn clash_files(ui: &mut egui::Ui, de: bool, c: &Clash, fmt: &mech::Fmt) {
    more::title(
        ui,
        match c.part {
            true => tr(de, "Ein angefangener Download liegt schon da", "A started download lies there already"),
            false => tr(de, "Die Datei existiert bereits", "The file already exists"),
        },
    );
    let side = |s: Side| format!("{} Bytes   {}", mech::thousands(s.size, fmt), ftp::date_text(s.time));
    for (what, name, s) in [(tr(de, "Vorhanden:", "Existing:"), &c.to, c.old), (tr(de, "Neu:", "New:"), &c.from, c.new)]
    {
        ui.label(what);
        ui.add(egui::Label::new(name.as_str()).truncate());
        ui.label(side(s));
    }
    if !c.why.is_empty() {
        ui.colored_label(ui.visuals().error_fg_color, c.why);
    }
}

/// The answers that are one click.
fn clash_buttons(ui: &mut egui::Ui, de: bool, c: &Clash, answer: &mut Option<Answer>) {
    let times = !c.part && c.new.time != 0 && c.old.time != 0;
    let rows = [
        [
            (true, tr(de, "Überschreiben", "Overwrite"), Answer::Over(false)),
            (true, tr(de, "Alle überschreiben", "Overwrite all"), Answer::Over(true)),
            (times, tr(de, "Nur neuere", "Newer only"), Answer::Newer),
        ],
        [
            (true, tr(de, "Überspringen", "Skip"), Answer::Skip(false)),
            (true, tr(de, "Alle überspringen", "Skip all"), Answer::Skip(true)),
            (c.resume, tr(de, "Fortsetzen", "Resume"), Answer::Resume(false)),
        ],
    ];
    for row in rows {
        ui.horizontal(|ui| {
            for (on, text, a) in row {
                if more::push_if(ui, on, text) {
                    *answer = Some(a);
                }
            }
        });
    }
    ui.horizontal(|ui| {
        if more::push_if(ui, c.resume, tr(de, "Alle fortsetzen", "Resume all")) {
            *answer = Some(Answer::Resume(true));
        }
    });
}

/// The field for another name.
fn clash_rename(ui: &mut egui::Ui, de: bool, name: &mut String, answer: &mut Option<Answer>) {
    ui.horizontal(|ui| {
        ui.label(tr(de, "Neuer Name:", "New name:"));
        ui.add(egui::TextEdit::singleline(name).desired_width(220.0));
        if more::push(ui, tr(de, "Umbenennen", "Rename")) {
            *answer = Some(Answer::Rename(name.trim().to_string()));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_speed_limit_holds_and_a_stop_ends_the_copy() {
        let rate = Arc::new(AtomicU32::new(100));
        let kit = Kit { rate: rate.clone(), ..Default::default() };
        let (stop, note) = (tools::Stop::default(), Mutex::new(String::new()));
        let mut flow = kit.flow(&stop, &note);
        flow.begin(30 * 1024);
        let bytes = vec![7u8; 30 * 1024];
        let t = Instant::now();
        assert_eq!(io::copy(&mut flow.meter(&bytes[..], "x"), &mut io::sink()).unwrap(), 30 * 1024);
        assert!(t.elapsed() >= Duration::from_millis(290), "{:?}", t.elapsed());
        assert_eq!(flow.done.get(), 30 * 1024);
        rate.store(0, Relaxed);
        stop.store(true, Relaxed);
        assert!(io::copy(&mut flow.meter(&bytes[..], "x"), &mut io::sink()).is_err());
    }
}
