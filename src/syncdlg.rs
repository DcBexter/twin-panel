//! The window that synchronizes two folders, archives or server folders. "Vergleichen" lists the files and folders of both
//! sides with a direction per row; "Synchronisieren..." asks what to copy and delete, then runs
//! the job machinery (fsops::Job, or place::Haul beyond plain folders) and compares again.
use super::{
    cmpdlg, conf, egui, form, fsops, mech, more, names, pack, place, tools, tr, viewer, work, App, Dlg, Job, Ordering,
    Path, PathBuf,
};
use crate::more::Tip as _;
use crate::place::{at, Desk, Haul, Piece, Place};
use crate::raw::{self, Raw};
use egui::{pos2, vec2, Align2, Color32, Sense};
use rust_bausteine::look::{self, step};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::{Duration, UNIX_EPOCH};
use std::{fs, io};

// What a row does. The middle box of the row shows it: = → ← ≠ ×.
const EQ: u8 = 0;
/// copy left to right
const TO_R: u8 = 1;
/// copy right to left
const TO_L: u8 = 2;
/// nothing (≠): the row is excluded
const SKIP: u8 = 3;
/// delete on the right
const DEL_R: u8 = 4;
/// delete the file on the left (only from the row menu: a file that is on the left side)
const DEL_L: u8 = 5;

/// the saved settings of the window: name, left folder, right folder, mask, the five boxes as 0 or 1
const SETS: &str = "syncsets";

/// What the comparison looks at. The same folders and options give the same list.
#[derive(Clone, Default)]
pub struct Opts {
    pub sub: bool,
    pub empty: bool,
    pub content: bool,
    pub nodate: bool,
    pub asym: bool,
    /// the wildcard pattern of the file filter ("include | exclude", as everywhere)
    pub mask: String,
    /// the names (lower case) marked in the panels; None = everything
    pub only: Option<HashSet<String>>,
    /// the wildcard filter of the folder names, same syntax as the file mask; "" = all folders
    pub dirs: String,
}

/// One file or folder of a side, from the walk.
struct Item {
    rel: String,
    dir: bool,
    /// a folder without any entry
    empty: bool,
    size: u64,
    mtime: i64,
    path: PathBuf,
}

/// Size and time of a file on one side; None = it is not there.
type Side = Option<(u64, i64)>;

/// One row of the list: the relative path ('/' separated), the size and time of each side, the action.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub rel: String,
    pub dir: bool,
    pub l: Option<(u64, i64)>,
    pub r: Option<(u64, i64)>,
    pub act: u8,
}

impl Row {
    /// The file on the side copied from and on the side copied to; `right` = to the right.
    fn ends(&self, right: bool) -> (Side, Side) {
        if right {
            (self.l, self.r)
        } else {
            (self.r, self.l)
        }
    }

    /// The actions the middle box cycles through (the context menu offers the same ones).
    fn choices(&self, asym: bool) -> &'static [u8] {
        match (self.l.is_some(), self.r.is_some()) {
            _ if self.act == EQ => &[],
            (true, true) if asym => &[TO_R, SKIP],
            (true, true) => &[TO_R, TO_L, SKIP],
            (true, false) => &[TO_R, SKIP],
            _ if asym => &[SKIP, DEL_R],
            _ => &[TO_L, SKIP, DEL_R],
        }
    }
}

/// The next action of a row when its box is clicked.
fn next_act(row: &Row, asym: bool) -> u8 {
    let c = row.choices(asym);
    match c.iter().position(|&a| a == row.act) {
        Some(i) => c[(i + 1) % c.len()],
        None => c.first().copied().unwrap_or(row.act),
    }
}

fn sign(act: u8) -> &'static str {
    ["=", "→", "←", "≠", "×", "×←"][act as usize]
}

fn parent(rel: &str) -> &str {
    rel.rsplit_once('/').map_or("", |x| x.0)
}

fn key(it: &Item) -> (bool, String) {
    (it.dir, if cfg!(windows) { it.rel.to_lowercase() } else { it.rel.clone() })
}

/// Takes one entry of a listed folder; a subfolder to look into goes on the `todo`.
fn visit(
    e: &fs::DirEntry,
    rel: &str,
    o: &Opts,
    out: &mut Vec<Item>,
    todo: &mut Vec<(PathBuf, String)>,
) -> io::Result<()> {
    let name = e.file_name().text();
    if rel.is_empty() && o.only.as_ref().is_some_and(|s| !s.contains(&name.to_lowercase())) {
        return Ok(());
    }
    // an entry that cannot be read is an error, not a file the other side does not have
    let m = e.metadata()?;
    let path = e.path();
    let r = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
    if m.is_dir() {
        if mech::wild(&o.dirs, &name) {
            let empty = fs::read_dir(&path)?.next().is_none();
            if o.sub {
                todo.push((path.clone(), r.clone()));
            }
            out.push(Item { rel: r, dir: true, empty, size: 0, mtime: tools::secs(&m), path });
        }
    } else if mech::wild(&o.mask, &name) {
        out.push(Item { rel: r, dir: false, empty: false, size: m.len(), mtime: tools::secs(&m), path });
    }
    Ok(())
}

/// Lists a folder, with its subfolders when `o.sub`. The marks apply to its first level.
fn walk(dir: &Path, o: &Opts, stop: &tools::Stop, out: &mut Vec<Item>) -> io::Result<()> {
    // a list instead of a call per level: very deep folders would overflow the stack
    let mut todo = vec![(dir.to_path_buf(), String::new())];
    while let Some((dir, rel)) = todo.pop() {
        for e in fs::read_dir(dir)? {
            if stop.load(Ordering::Relaxed) {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
            }
            visit(&e?, &rel, o, out, &mut todo)?;
            if out.len() > tools::MAX_FILES {
                return Err(io::Error::other(tools::TOO_MANY));
            }
        }
    }
    Ok(())
}

/// Takes one entry of a folder of an archive or a server; a folder to look into goes on the `stack`.
fn take(
    e: fsops::Entry,
    dir: &str,
    o: &Opts,
    tmp: &Path,
    out: &mut Vec<Item>,
    stack: &mut Vec<(String, Option<usize>)>,
) {
    let marked = o.only.as_ref().is_none_or(|s| !dir.is_empty() || s.contains(&e.name.to_lowercase()));
    if !marked || !mech::wild(if e.is_dir { &o.dirs } else { &o.mask }, &e.name) {
        return;
    }
    let rel = if dir.is_empty() { e.name } else { format!("{dir}/{}", e.name) };
    // without subfolders one look tells whether the folder is empty
    if e.is_dir && (o.sub || o.empty) {
        stack.push((rel.clone(), Some(out.len())));
    }
    let path = place::at(tmp, &rel);
    out.push(Item { rel, dir: e.is_dir, empty: false, size: e.size, mtime: e.mtime, path });
}

/// Lists the files of one side; `tmp` is where those of an archive or a server come when their bytes are asked for.
fn read(p: &Place, o: &Opts, tmp: &Path, desk: &mut Desk) -> io::Result<Vec<Item>> {
    let mut out = Vec::new();
    if let Place::Dir(d) = p {
        walk(d, o, desk.stop, &mut out)?;
        return Ok(out);
    }
    let (mut stack, mut tree) = (vec![(String::new(), None)], None);
    while let Some((dir, item)) = stack.pop() {
        work::say(desk.note, &dir);
        let list = p.list(&dir, &mut tree, desk)?;
        if let Some(i) = item {
            let up: &mut Item = &mut out[i];
            up.empty = list.is_empty();
            if !o.sub {
                continue;
            }
        }
        for e in list {
            take(e, &dir, o, tmp, &mut out, &mut stack);
        }
        if out.len() > tools::MAX_FILES {
            return Err(io::Error::other(tools::TOO_MANY));
        }
    }
    Ok(out)
}

/// Runs the hauls behind the wait window, then the sides are compared again; or behind the panels.
// ponytail: there it begins at once, beside the queue; `App::line_up` is the way into it
fn run_hauls(app: &mut App, title: &'static str, hauls: Vec<Haul>, behind: bool) {
    app.at_desk(
        title,
        move |desk| hauls.iter().flat_map(|h| h.run(desk)).collect::<Vec<String>>(),
        move |app, errors| {
            app.reload();
            if let Some(w) = app.window::<SyncWin>().filter(|_| !behind) {
                w.again = true;
            }
            if !errors.is_empty() {
                app.show_job_errors(&errors, vec![]);
            }
        },
    );
    if behind {
        app.x.free = true;
        app.go_behind(true, 0);
        let de = app.de;
        if let Some(w) = app.window::<SyncWin>() {
            w.behind(de);
        }
    }
}

/// The same beside the window's own work, over connections of its own. Its end is told, and the panels read again, as
/// soon as no window is in front.
fn run_behind(app: &mut App, title: &'static str, mut hauls: Vec<Haul>) {
    let (kit, conf, how) = (app.ftp_kit(1, ""), app.pack_conf(), app.arc_how());
    let own = place::apart(&mut hauls);
    app.ftp_beside(title, move |stop, note| {
        let mut desk = Desk { kit, conf, how, seen: HashMap::new(), sent: false, stop, note };
        let mut errors: Vec<String> = hauls.iter().flat_map(|h| h.run(&mut desk)).collect();
        own.into_iter().for_each(super::ftplink::Link::close);
        if stop.load(Ordering::Relaxed) {
            errors.clear(); // stopped on request: nothing to report
        }
        let tell = move |app: &mut App| {
            if !errors.is_empty() {
                app.show_job_errors(&errors, vec![]);
            }
        };
        super::Out::Then(Box::new(move |app| app.ftp_work(title, |_, _| Ok(()), tell)))
    });
    let de = app.de;
    if let Some(w) = app.window::<SyncWin>() {
        w.behind(de);
    }
}

/// The action of a file that is on both sides.
fn both(x: &Item, y: &Item, o: &Opts, stop: &tools::Stop) -> io::Result<u8> {
    let bytes = x.size == y.size && (!o.content || same_content(x, y, stop)?);
    let same_t = o.nodate || tools::same_time(x.mtime, y.mtime, tools::HOUR_OFF.load(Ordering::Relaxed));
    Ok(if bytes && (same_t || o.content) {
        EQ
    } else if same_t {
        // same time, other content: nobody is newer, so nothing is decided
        if o.asym {
            TO_R
        } else {
            SKIP
        }
    } else if o.asym || x.mtime > y.mtime {
        TO_R
    } else {
        TO_L
    })
}

fn same_content(x: &Item, y: &Item, stop: &tools::Stop) -> io::Result<bool> {
    let open = |i: &Item| fs::File::open(&i.path).map(|f| pack::Halt(f, stop));
    fsops::same_data(open(x)?, open(y)?, &mut || Ok(()))
}

/// Pairs the files and empty folders of two places and sets the action of each row.
pub fn plan(l: &Place, r: &Place, o: &Opts, desk: &mut Desk) -> io::Result<Vec<Row>> {
    let tmp = crate::ftptemp::passing_dir(None)?;
    let (lt, rt) = (tmp.path().join("l"), tmp.path().join("r"));
    let lv = read(l, o, &lt, desk)?;
    let rv = read(r, o, &rt, desk)?;
    let rm: HashMap<(bool, String), &Item> = rv.iter().map(|y| (key(y), y)).collect();
    if o.content {
        // only files of one size can be the same: just those are taken out of an archive or off a server
        let same = |x: &Item| rm.get(&key(x)).copied().filter(|y| !x.dir && x.size == y.size);
        let (a, b): (Vec<&str>, Vec<&str>) =
            lv.iter().filter_map(|x| Some((x.rel.as_str(), same(x)?.rel.as_str()))).unzip();
        l.local(&a, &lt, desk)?;
        r.local(&b, &rt, desk)?;
    }
    let lk: HashSet<(bool, String)> = lv.iter().map(key).collect();
    let mut rows = left_rows(&lv, &rm, o, desk.stop)?;
    rows.extend(right_rows(&rv, &lk, o));
    rows.sort_by_cached_key(|x| (parent(&x.rel).to_lowercase(), names::leaf(&x.rel).to_lowercase(), x.rel.clone()));
    Ok(rows)
}

/// The rows of the left side: each listed entry, with the entry of the right side beside it.
fn left_rows(lv: &[Item], rm: &HashMap<(bool, String), &Item>, o: &Opts, stop: &tools::Stop) -> io::Result<Vec<Row>> {
    let mut rows = Vec::new();
    for x in lv {
        let y = rm.get(&key(x)).copied();
        // a folder is listed only when it is empty (on the side that has it, and on the other one if it has it)
        if x.dir && (!o.empty || !x.empty || y.is_some_and(|y| !y.empty)) {
            continue;
        }
        let act = match y {
            None => TO_R,
            Some(_) if x.dir => EQ,
            Some(y) => both(x, y, o, stop)?,
        };
        rows.push(Row {
            rel: x.rel.clone(),
            dir: x.dir,
            l: Some((x.size, x.mtime)),
            r: y.map(|y| (y.size, y.mtime)),
            act,
        });
    }
    Ok(rows)
}

/// The rows of the right side that the left side does not have.
fn right_rows(rv: &[Item], lk: &HashSet<(bool, String)>, o: &Opts) -> Vec<Row> {
    let mut rows = Vec::new();
    for y in rv {
        if lk.contains(&key(y)) || (y.dir && (!o.empty || !y.empty)) {
            continue;
        }
        let act = if o.asym { DEL_R } else { TO_L };
        rows.push(Row { rel: y.rel.clone(), dir: y.dir, l: None, r: Some((y.size, y.mtime)), act });
    }
    rows
}

/// The numbers of the status line (files only).
#[derive(Default, Debug, PartialEq)]
pub struct Tally {
    pub found: usize,
    pub same: usize,
    pub diff: usize,
    pub left: usize,
    pub right: usize,
}

pub fn tally(rows: &[Row]) -> Tally {
    let mut t = Tally::default();
    for x in rows.iter().filter(|x| !x.dir) {
        t.found += 1;
        match (x.l.is_some(), x.r.is_some(), x.act == EQ) {
            (true, true, true) => t.same += 1,
            (true, true, false) => t.diff += 1,
            (true, false, _) => t.left += 1,
            _ => t.right += 1,
        }
    }
    t
}

/// What the confirmation window offers: files and bytes per direction, folders and deletions on the right.
#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub struct Work {
    pub lr: usize,
    pub lr_bytes: u64,
    pub lr_dirs: usize,
    pub rl: usize,
    pub rl_bytes: u64,
    pub rl_dirs: usize,
    pub del: usize,
    pub del_dirs: usize,
    pub del_l: usize,
}

pub fn work(rows: &[Row]) -> Work {
    let mut w = Work::default();
    for x in rows {
        match (x.act, x.dir) {
            (TO_R, false) => {
                w.lr += 1;
                w.lr_bytes += x.l.map_or(0, |v| v.0);
            }
            (TO_R, true) => w.lr_dirs += 1,
            (TO_L, false) => {
                w.rl += 1;
                w.rl_bytes += x.r.map_or(0, |v| v.0);
            }
            (TO_L, true) => w.rl_dirs += 1,
            (DEL_R, false) => w.del += 1,
            (DEL_R, true) => w.del_dirs += 1,
            (DEL_L, _) => w.del_l += 1,
            _ => {}
        }
    }
    w
}

fn stamp(t: i64, f: &mech::Fmt) -> String {
    let plain = chrono::DateTime::from_timestamp(t, 0)
        .map(|d| d.with_timezone(&chrono::Local).format("%d.%m.%Y %H:%M:%S").to_string())
        .unwrap_or_default();
    mech::date_text(t, &plain, f)
}

/// A click on a row, applied after the list is drawn.
enum Click {
    /// row, ctrl, shift
    Select(usize, bool, bool),
    /// the box of the row goes on to its next action
    Cycle(usize),
}

/// What the main window asked for this frame.
#[derive(Default)]
struct Acts {
    cmp: bool,
    swap: bool,
    reset: bool,
    /// saved settings to take over, to delete; the name for new ones is asked
    load: Option<String>,
    drop: Option<String>,
    save: bool,
    run: bool,
    close: bool,
    /// the folder tree for the left (0) or right (1) field
    pick: Option<usize>,
}

/// Where the confirmation window goes next.
pub enum Next {
    Stay,
    /// it closes; what it started without it says itself when it is done
    Close,
    /// a job runs in front of the panels: the sides are compared again after it
    Started,
    /// the job runs in the background
    Behind,
}

/// The folders above `to` that do not exist yet, topmost first. `seen` holds the folders looked at already: they are
/// there or in `out`, and so are the ones above them.
fn missing(to: &Path, seen: &mut HashSet<PathBuf>, out: &mut Vec<PathBuf>) {
    let mut chain = Vec::new();
    let mut p = to.parent();
    while let Some(d) = p.filter(|d| seen.insert(d.to_path_buf()) && !d.exists()) {
        chain.push(d.to_path_buf());
        p = d.parent();
    }
    out.extend(chain.into_iter().rev());
}

/// The target of a copy as typed: created when missing; a file in its place is refused.
fn target(text: &str, de: bool) -> Result<PathBuf, String> {
    let t = text.trim();
    if t.is_empty() {
        return Err(tr(de, "Bitte einen Zielordner angeben.", "Please give a target folder.").into());
    }
    let p = raw::path(t);
    if p.exists() && !p.is_dir() {
        return Err(format!("{} {}", t, tr(de, "ist kein Ordner.", "is not a folder.")));
    }
    fs::create_dir_all(&p).map_err(|e| format!("{t}: {e}"))?;
    Ok(p)
}

/// The window "Synchronisieren": what is copied and deleted, and where the copies go.
pub struct Run {
    rows: Vec<Row>,
    l: Place,
    r: Place,
    work: Work,
    to_r: String,
    to_l: String,
    cp_r: bool,
    cp_l: bool,
    del: bool,
    del_dirs: bool,
    del_l: bool,
    ask: bool,
    verify: bool,
    /// the access rights go along (Windows; elsewhere they always do)
    ntfs: bool,
    pick: form::Pick,
    pick_at: usize,
    err: String,
}

impl Run {
    /// `names`: the two sides as their fields show them.
    fn new(rows: Vec<Row>, (l, r): (Place, Place), names: [String; 2], ntfs: bool) -> Run {
        let work = work(&rows);
        let [to_l, to_r] = names;
        Run {
            rows,
            l,
            r,
            work,
            to_r,
            to_l,
            cp_r: work.lr + work.lr_dirs > 0,
            cp_l: work.rl + work.rl_dirs > 0,
            del: work.del > 0,
            del_dirs: work.del_dirs > 0,
            del_l: work.del_l > 0,
            ask: true,
            verify: false,
            ntfs,
            pick: form::Pick::default(),
            pick_at: 0,
            err: String::new(),
        }
    }

    /// Starts the work of the boxes ticked: a job between two folders, else a run at the desk.
    fn go(&self, app: &mut App, behind: bool) -> Result<Next, String> {
        let de = app.de;
        let to_r = self.goal(app, self.cp_r, &self.to_r, &self.r)?;
        let to_l = self.goal(app, self.cp_l, &self.to_l, &self.l)?;
        let (Place::Dir(l), Place::Dir(r), Place::Dir(tl), Place::Dir(tr_)) = (&self.l, &self.r, &to_l, &to_r) else {
            // the two ways into the background differ: one has connections of its own, the other the queue's archives
            let has = |f: fn(&Place) -> bool| [&self.l, &self.r, &to_l, &to_r].into_iter().any(f);
            if behind && has(|p| matches!(p, Place::Arc(..))) && has(|p| matches!(p, Place::Ftp(..))) {
                let text = tr(
                    de,
                    "Zwischen Server und Archiv geht das nicht im Hintergrund.",
                    "Not in the background between a server and an archive.",
                );
                return Err(text.into());
            }
            let asked = self.haul(app, to_l, to_r, behind);
            return Ok(if behind && !asked { Next::Behind } else { Next::Close });
        };
        let Some(job) = self.build(app, [l, r], [tl, tr_]) else { return Ok(Next::Close) };
        app.queue = behind;
        app.start(job);
        Ok(if behind { Next::Behind } else { Next::Started })
    }

    /// The place the copies of one direction go to: the one typed, or the side itself when nothing goes there.
    fn goal(&self, app: &App, on: bool, text: &str, side: &Place) -> Result<Place, String> {
        if !on {
            return Ok(side.clone());
        }
        let to = match Place::parse(app, text) {
            Some(p) => p,
            None => Place::Dir(target(text, app.de)?),
        };
        if !to.writable(app) {
            let no =
                tr(app.de, "In dieses Archiv kann nicht geschrieben werden.", "This archive cannot be written to.");
            return Err(format!("{text}: {no}"));
        }
        Ok(to)
    }

    /// The job for the boxes ticked, between the folders `sides` with the copies going to `goals`
    /// (left, right); None when nothing is left to do.
    fn build(&self, app: &App, sides: [&Path; 2], goals: [&Path; 2]) -> Option<Job> {
        let mut items = Vec::new();
        if self.cp_r {
            items.extend(self.copies(TO_R, sides[0], goals[1]));
        }
        if self.cp_l {
            items.extend(self.copies(TO_L, sides[1], goals[0]));
        }
        let mut dels: Vec<PathBuf> = self.deleted(true).map(|x| at(sides[1], &x.rel)).collect();
        dels.extend(self.deleted(false).map(|x| at(sides[0], &x.rel)));
        if items.is_empty() && dels.is_empty() {
            return None;
        }
        let (mut seen, mut dirs) = (HashSet::new(), Vec::new());
        for (_, to) in &items {
            missing(to, &mut seen, &mut dirs);
        }
        let mut job = Job::copy(tr(app.de, "Ordner abgleichen", "Match folders"), items, false);
        // the folders the copies need come first, topmost first
        for d in dirs.into_iter().rev() {
            job.tasks.push_front(fsops::Task::MkDir(d));
        }
        job.tasks.extend(dels.into_iter().map(|path| fsops::Task::Delete { path, trash: app.opts.trash }));
        // the job counts from here: folders, copies and deletions in one run
        job.total = job.tasks.len();
        job.plan.ntfs = self.ntfs && cfg!(windows);
        job.sync = Some((self.ask, self.verify));
        Some(job)
    }

    /// The copies and deletions of one direction (`right` = to the right) that go to `goal`;
    /// `old` gets what would be replaced there.
    fn haul_way(
        &self,
        right: bool,
        goal: Place,
        conf: fsops::JobConf,
        trash: bool,
        hauls: &mut Vec<Haul>,
        old: &mut Vec<String>,
    ) {
        let (on, act, from, side, name) = if right {
            (self.cp_r, TO_R, &self.l, &self.r, &self.to_r)
        } else {
            (self.cp_l, TO_L, &self.r, &self.l, &self.to_l)
        };
        let piece = |x: &Row, side: Option<(u64, i64)>| Piece {
            rel: x.rel.clone(),
            dir: x.dir,
            mtime: side.map_or(0, |s| s.1),
        };
        let rows: Vec<&Row> = self.rows.iter().filter(|x| on && x.act == act).collect();
        let there = |x: &&&Row| match &goal {
            Place::Dir(d) => at(d, &x.rel).exists(),
            g => g != side || x.ends(right).1.is_some(),
        };
        old.extend(rows.iter().filter(|x| !x.dir).filter(there).map(|x| format!("{name}: {}", x.rel)));
        let files = rows.iter().map(|x| piece(x, x.ends(right).0)).collect();
        let del: Vec<Piece> = self.deleted(right).map(|x| piece(x, None)).collect();
        let haul = |to: Place, files, del| Haul { from: from.clone(), to, files, del, trash, conf };
        if goal == *side {
            hauls.push(haul(goal, files, del));
        } else {
            // the copies go elsewhere, the deletions stay on the side compared
            hauls.push(haul(goal, files, Vec::new()));
            hauls.push(haul(side.clone(), Vec::new(), del));
        }
    }

    /// The work where a side is an archive or on the server: after one question for everything that
    /// is replaced it runs behind the wait window, then the sides are compared again; or beside everything
    /// else (`behind`). Returns whether it was asked.
    fn haul(&self, app: &mut App, to_l: Place, to_r: Place, behind: bool) -> bool {
        let de = app.de;
        let conf = fsops::JobConf {
            verify: self.verify,
            // one question was asked before; a file that cannot be written is an error at the end
            ask_overwrite: false,
            ask_readonly: false,
            ask_hidden: false,
            ask_nonempty: false,
            ..app.job_conf()
        };
        let mut hauls = Vec::new();
        let mut old: Vec<String> = Vec::new();
        self.haul_way(true, to_r, conf, app.opts.trash, &mut hauls, &mut old);
        self.haul_way(false, to_l, conf, app.opts.trash, &mut hauls, &mut old);
        hauls.retain(|h| !h.files.is_empty() || !h.del.is_empty());
        let title = tr(de, "Ordner abgleichen", "Match folders");
        let ftp = [&self.l, &self.r].into_iter().any(|p| matches!(p, Place::Ftp(..)))
            || hauls.iter().any(|h| matches!(h.to, Place::Ftp(..)));
        let go = move |app: &mut App| match behind && ftp {
            true => run_behind(app, title, hauls),
            false => run_hauls(app, title, hauls, behind),
        };
        let asked = self.ask && !old.is_empty();
        app.ask_replace(if asked { old } else { Vec::new() }, Box::new(go));
        asked
    }

    /// The copies of the rows with `act`: from the folder `from` into `to`.
    fn copies<'a>(&'a self, act: u8, from: &'a Path, to: &'a Path) -> impl Iterator<Item = (PathBuf, PathBuf)> + 'a {
        self.rows.iter().filter(move |x| x.act == act).map(move |x| (at(from, &x.rel), at(to, &x.rel)))
    }

    /// The rows that are deleted on the right or the left side, when their box is ticked.
    fn deleted(&self, right: bool) -> impl Iterator<Item = &Row> {
        self.rows.iter().filter(move |x| match x.act {
            DEL_R => right && if x.dir { self.del_dirs } else { self.del },
            DEL_L => !right && self.del_l,
            _ => false,
        })
    }

    /// The folder chosen in the tree goes into the target field the tree was opened for.
    fn take_folder(&mut self, app: &App, ctx: &egui::Context, enter: bool) {
        let Some(d) = self.pick.show(app, ctx, enter) else {
            return;
        };
        let s = d.text();
        if self.pick_at == 0 {
            self.to_r = s;
        } else {
            self.to_l = s;
        }
    }

    /// Opens the folder tree for target field `i`.
    fn open_tree(&mut self, app: &App, i: usize) {
        let at = if i == 0 { self.to_r.clone() } else { self.to_l.clone() };
        self.pick.open(app, Path::new(at.trim()));
        self.pick_at = i;
    }

    /// Saves the NTFS box when it was changed.
    fn keep_ntfs(&self, app: &mut App) {
        let v = if self.ntfs { "1" } else { "" };
        if app.set.free("sync.ntfs") != v {
            app.set.set_free("sync.ntfs", v);
            app.save_conf();
        }
    }

    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> Next {
        let de = app.de;
        let fmt = app.opts.fmt;
        let w = self.work;
        self.take_folder(app, ctx, enter);
        let hist = [form::history(&app.set, "sync.to_r"), form::history(&app.set, "sync.to_l")];
        let labels = run_labels(&w, de, &fmt);
        let mut c = RunClicks::default();
        let closed = form::window(ctx, "sync-run", tr(de, "Synchronisieren", "Synchronize"), 460.0, |ui| {
            self.run_ui(ui, w, &labels, &hist, de, &mut c);
        });
        if let Some(i) = c.open {
            self.open_tree(app, i);
        }
        if closed || c.cancel {
            return Next::Close;
        }
        if c.go || c.behind {
            self.keep_ntfs(app);
            match self.go(app, c.behind) {
                Ok(next) => return next,
                Err(e) => self.err = e,
            }
        }
        Next::Stay
    }

    /// The body of the window: the two directions, the deletions, the options and the buttons.
    fn run_ui(
        &mut self,
        ui: &mut egui::Ui,
        w: Work,
        labels: &RunLabels,
        hist: &[Vec<String>; 2],
        de: bool,
        c: &mut RunClicks,
    ) {
        let en_r = w.lr + w.lr_dirs > 0;
        if side_ui(ui, &mut self.cp_r, en_r, &labels.lr, &mut self.to_r, &hist[0], "sync-run-r") {
            c.open = Some(0);
        }
        let en_l = w.rl + w.rl_dirs > 0;
        if side_ui(ui, &mut self.cp_l, en_l, &labels.rl, &mut self.to_l, &hist[1], "sync-run-l") {
            c.open = Some(1);
        }
        ui.add_space(step::XS);
        ui.add_enabled(w.del > 0, egui::Checkbox::new(&mut self.del, labels.del.as_str()));
        ui.add_enabled(w.del_l > 0, egui::Checkbox::new(&mut self.del_l, labels.del_l.as_str()));
        ui.add_enabled(
            w.del_dirs > 0,
            egui::Checkbox::new(
                &mut self.del_dirs,
                tr(de, "Rechts leere Ordner entfernen", "Remove empty folders on the right"),
            ),
        );
        ui.separator();
        ui.checkbox(&mut self.ask, tr(de, "Vor dem Ersetzen fragen", "Ask before replacing"));
        ui.checkbox(&mut self.verify, tr(de, "Verifizieren", "Verify"));
        if cfg!(windows) {
            ui.checkbox(
                &mut self.ntfs,
                tr(
                    de,
                    "Zugriffsrechte übernehmen (NTFS, eventuell nur als Administrator)",
                    "Take over access rights (NTFS, perhaps as administrator only)",
                ),
            );
        }
        more::wrong(ui, de, &self.err);
        more::buttons(ui, |ui| {
            c.go = more::push(ui, "OK");
            c.behind = more::push(ui, tr(de, "Hintergrund", "Background"));
            c.cancel = more::push(ui, tr(de, "Abbrechen", "Cancel"));
        });
    }
}

/// The clicks of the window "Synchronisieren" in one frame.
#[derive(Default)]
struct RunClicks {
    go: bool,
    /// the job goes to the background queue
    behind: bool,
    cancel: bool,
    /// the ">>" of the folder at this index (0 = right, 1 = left) was clicked
    open: Option<usize>,
}

/// The texts of the boxes that say what is copied and deleted.
struct RunLabels {
    lr: String,
    rl: String,
    del: String,
    del_l: String,
}

fn run_labels(w: &Work, de: bool, fmt: &mech::Fmt) -> RunLabels {
    let size = |n: u64| mech::thousands(n, fmt);
    RunLabels {
        lr: format!(
            "{}: {} {} {}, {} {} Bytes",
            tr(de, "Von links nach rechts", "From left to right"),
            tr(de, "Kopiere", "Copy"),
            w.lr,
            tr(de, "Datei(en)", "file(s)"),
            tr(de, "totale Größe:", "total size:"),
            size(w.lr_bytes)
        ),
        rl: format!(
            "{}: {} {} {}, {} {} Bytes",
            tr(de, "Von rechts nach links", "From right to left"),
            tr(de, "Kopiere", "Copy"),
            w.rl,
            tr(de, "Datei(en)", "file(s)"),
            tr(de, "totale Größe:", "total size:"),
            size(w.rl_bytes)
        ),
        del: format!(
            "{}: {} {} {}",
            tr(de, "Rechts", "Right"),
            w.del,
            tr(de, "Datei(en)", "file(s)"),
            tr(de, "löschen", "delete")
        ),
        del_l: format!(
            "{}: {} {} {}",
            tr(de, "Links", "Left"),
            w.del_l,
            tr(de, "Datei(en)", "file(s)"),
            tr(de, "löschen", "delete")
        ),
    }
}

/// One direction of the copy: its box, and the folder the copies go to. True when its ">>" is clicked.
fn side_ui(
    ui: &mut egui::Ui,
    on: &mut bool,
    en: bool,
    label: &str,
    to: &mut String,
    hist: &[String],
    id: &str,
) -> bool {
    ui.add_enabled(en, egui::Checkbox::new(on, label));
    let mut open = false;
    ui.horizontal(|ui| {
        ui.add_space(step::XL);
        ui.add_enabled_ui(*on && en, |ui| {
            form::field(ui, id, label, to, hist, 340.0);
            open = ui.button(">>").clicked();
        });
    });
    open
}

/// The window itself: folders, options, the filter, the list.
pub struct SyncWin {
    l: String,
    r: String,
    mask: String,
    sub: bool,
    empty: bool,
    content: bool,
    nodate: bool,
    asym: bool,
    only: bool,
    /// the folder filter, see `Opts::dirs`
    dirs: String,
    /// the filters → = ≠ ← doppelte einzelne: a row is listed when its symbol and its sides are on
    show: [bool; 6],
    rows: Vec<Row>,
    done: bool,
    /// the folders and options the list was made with
    from: (Place, Place),
    asym_run: bool,
    sel: BTreeSet<usize>,
    anchor: Option<usize>,
    err: String,
    pick: form::Pick,
    pick_at: usize,
    run: Option<Run>,
    /// the list is made again on the next frame (after a run)
    again: bool,
    /// the name of the settings to save while it is typed
    naming: Option<String>,
    /// a file to show or compare, asked for by the row menu or a key: the row and what to open
    look_at: Option<(usize, Look)>,
    /// the row whose files get a new name, and the name typed
    renaming: Option<(usize, String)>,
    /// the list scrolls to this row
    jump: Option<usize>,
}

/// What a row opens: its left file, its right file, both one after the other in the viewer, or both in the comparison.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Look {
    Left,
    Right,
    Pair,
    Compare,
}

/// Whether the row has the file (not a folder) that `k` needs.
fn look_ok(x: &Row, k: Look) -> bool {
    !x.dir
        && match k {
            Look::Left => x.l.is_some(),
            Look::Right => x.r.is_some(),
            Look::Pair | Look::Compare => x.l.is_some() && x.r.is_some(),
        }
}

impl SyncWin {
    /// The window with the two folders of the panels.
    pub fn new(app: &App) -> SyncWin {
        SyncWin {
            l: Place::shown(app, 0),
            r: Place::shown(app, 1),
            mask: "*.*".into(),
            sub: false,
            empty: false,
            content: false,
            nodate: false,
            asym: false,
            only: false,
            dirs: "*.*".into(),
            show: [true; 6],
            rows: vec![],
            done: false,
            from: (Place::Dir(PathBuf::new()), Place::Dir(PathBuf::new())),
            asym_run: false,
            sel: BTreeSet::new(),
            anchor: None,
            err: String::new(),
            pick: form::Pick::default(),
            pick_at: 0,
            run: None,
            again: false,
            naming: None,
            look_at: None,
            renaming: None,
            jump: None,
        }
    }

    /// Takes over the settings saved under `name`; false = there are none.
    fn load(&mut self, set: &conf::Settings, name: &str) -> bool {
        let Some(x) = set.recs(SETS).into_iter().find(|x| x[0].eq_ignore_ascii_case(name)) else {
            return false;
        };
        let f = |n: usize| x.get(n).cloned().unwrap_or_default();
        (self.l, self.r, self.mask) = (f(1), f(2), f(3));
        let on: Vec<bool> = f(4).bytes().map(|b| b == b'1').chain(std::iter::repeat(false)).take(5).collect();
        (self.sub, self.empty, self.content, self.nodate, self.asym) = (on[0], on[1], on[2], on[3], on[4]);
        // the folder filter came with later versions: a record without it keeps every folder
        self.dirs = Some(f(5)).filter(|d| !d.is_empty()).unwrap_or_else(|| "*.*".into());
        self.forget();
        true
    }

    /// Saves the folders, the mask and the boxes under `name`, in place of settings of that name.
    fn store(&self, set: &mut conf::Settings, name: &str) {
        let flags: String = [self.sub, self.empty, self.content, self.nodate, self.asym]
            .iter()
            .map(|b| if *b { '1' } else { '0' })
            .collect();
        let rec = vec![name.to_string(), self.l.clone(), self.r.clone(), self.mask.clone(), flags, self.dirs.clone()];
        let mut recs = set.recs(SETS);
        match recs.iter_mut().find(|x| x[0].eq_ignore_ascii_case(name)) {
            Some(x) => *x = rec,
            None => recs.push(rec),
        }
        set.set_recs(SETS, &recs);
    }

    /// Starts the comparison in a thread; the list comes back through `Out::Then`.
    fn compare(&mut self, app: &mut App) {
        let de = app.de;
        self.err.clear();
        let (Some(l), Some(r)) = (Place::parse(app, &self.l), Place::parse(app, &self.r)) else {
            self.err = tr(
                de,
                "Jede Seite muss ein vorhandener Ordner, ein Archiv oder ein Ordner des verbundenen FTP-Servers sein.",
                "Each side must be an existing folder, an archive or a folder of the FTP server you are connected to.",
            )
            .into();
            return;
        };
        let real = |p: &Place| match p {
            Place::Dir(d) => fs::canonicalize(d).map_or_else(|_| p.clone(), Place::Dir),
            _ => p.clone(),
        };
        if real(&l) == real(&r) {
            self.err = tr(de, "Links und rechts ist derselbe Ordner.", "Left and right are the same folder.").into();
            return;
        }
        form::remember(&mut app.set, "sync.l", &self.l);
        form::remember(&mut app.set, "sync.r", &self.r);
        form::remember(&mut app.set, "sync.mask", &self.mask);
        app.save_conf();
        // the marks of both panels count; "Nur markierte" with nothing marked is no restriction
        let marks: HashSet<String> = app
            .panels
            .iter()
            .flat_map(|p| p.entries.iter().filter(|e| e.selected).map(|e| e.name.to_lowercase()))
            .collect();
        let o = Opts {
            sub: self.sub,
            empty: self.empty,
            content: self.content,
            nodate: self.nodate,
            asym: self.asym,
            mask: self.mask.clone(),
            only: (self.only && !marks.is_empty()).then_some(marks),
            dirs: self.dirs.clone(),
        };
        self.from = (l.clone(), r.clone());
        self.asym_run = self.asym;
        self.forget();
        let title = tr(de, "Verzeichnisse vergleichen", "Compare directories");
        app.with_places(&[l.clone(), r.clone()], move |app: &mut App| {
            app.at_desk(
                title,
                move |desk| {
                    // a stop is told by the button, whatever error it led to
                    plan(&l, &r, &o, desk).map_err(|e| match desk.halted() {
                        Err(_) => tr(de, "Vergleich abgebrochen.", "Comparison stopped.").to_string(),
                        Ok(()) => e.to_string(),
                    })
                },
                |app, res| {
                    if let Some(w) = app.window::<SyncWin>() {
                        w.finish(res);
                    }
                },
            );
        });
    }

    /// The list is no longer the one of the folders in the fields (after a change of folder).
    fn forget(&mut self) {
        self.rows.clear();
        self.done = false;
        self.sel.clear();
        self.anchor = None;
    }

    fn finish(&mut self, res: Result<Vec<Row>, String>) {
        match res {
            Ok(rows) => (self.rows, self.done, self.err) = (rows, true, String::new()),
            Err(e) => self.err = e,
        }
    }

    /// Whether the row passes the filters "Anzeigen".
    fn shown(&self, i: usize) -> bool {
        let x = &self.rows[i];
        let kind = match x.act {
            EQ => 1,
            TO_R => 0,
            SKIP => 2,
            _ => 3,
        };
        let side = if x.l.is_some() && x.r.is_some() { 4 } else { 5 };
        self.show[kind] && self.show[side]
    }

    /// Selects with a click: plain, Ctrl toggles, Shift takes the rows from the anchor on.
    fn select(&mut self, i: usize, ctrl: bool, shift: bool, vis: &[usize]) {
        let anchor = self.anchor.and_then(|a| vis.iter().position(|&v| v == a));
        let at = vis.iter().position(|&v| v == i);
        match (shift, ctrl, anchor, at) {
            (true, _, Some(a), Some(b)) => self.sel = vis[a.min(b)..=a.max(b)].iter().copied().collect(),
            (_, true, _, _) => {
                if !self.sel.remove(&i) {
                    self.sel.insert(i);
                }
                self.anchor = Some(i);
            }
            _ => {
                self.sel = BTreeSet::from([i]);
                self.anchor = Some(i);
            }
        }
    }

    fn main_ui(&mut self, ui: &mut egui::Ui, acts: &mut Acts, f: &MainFrame) {
        ui.horizontal(|ui| self.folder_row(ui, acts, f));
        ui.horizontal_top(|ui| {
            self.compare_column(ui, acts, f.de, f.marked);
            self.option_column(ui, f.de);
            self.filter_column(ui, f.de);
            self.run_column(ui, acts, f.de);
        });
        ui.separator();
        self.list_ui(ui, f.de, f.fmt);
        more::wrong(ui, f.de, &self.err);
        ui.label(self.summary(f.de));
    }

    /// The folder row: the saved settings, the left folder, the mask, the right folder.
    fn folder_row(&mut self, ui: &mut egui::Ui, acts: &mut Acts, f: &MainFrame) {
        let star = look::menu_button(ui, "⭐", |ui| saved_menu(ui, acts, f.de, f.sets));
        star.response.tip(tr(f.de, "Gespeicherte Einstellungen", "Saved settings"));
        form::field(ui, "sync-l", tr(f.de, "Linker Ordner", "Left folder"), &mut self.l, &f.hist[0], 200.0);
        if ui.button(">>").tip(tr(f.de, "Ordner wählen", "Choose a folder")).clicked() {
            acts.pick = Some(0);
        }
        form::field(ui, "sync-mask", tr(f.de, "Dateifilter", "File filter"), &mut self.mask, &f.hist[2], 100.0);
        if ui
            .button("1x")
            .tip(tr(f.de, "Ordner links und rechts tauschen", "Swap the left and right folders"))
            .clicked()
        {
            acts.swap = true;
        }
        form::field(ui, "sync-r", tr(f.de, "Rechter Ordner", "Right folder"), &mut self.r, &f.hist[1], 200.0);
        if ui.button(">>").tip(tr(f.de, "Ordner wählen", "Choose a folder")).clicked() {
            acts.pick = Some(1);
        }
    }

    /// The compare button, the box for the marked files and the empty folders box.
    fn compare_column(&mut self, ui: &mut egui::Ui, acts: &mut Acts, de: bool, marked: bool) {
        ui.vertical(|ui| {
            if ui.add_sized([110.0, 21.0], egui::Button::new(tr(de, "Vergleichen", "Compare"))).clicked() {
                acts.cmp = true;
            }
            ui.add_enabled(
                marked,
                egui::Checkbox::new(
                    &mut self.only,
                    tr(de, "Nur markierte (im Hauptfenster)", "Only marked (in the main window)"),
                ),
            );
            ui.checkbox(&mut self.empty, tr(de, "Ordner ohne Inhalt", "Folders without content"));
        });
    }

    /// The comparison options.
    fn option_column(&mut self, ui: &mut egui::Ui, de: bool) {
        ui.vertical(|ui| {
            ui.checkbox(&mut self.asym, tr(de, "Asymmetrisch", "Asymmetric"));
            ui.checkbox(&mut self.sub, tr(de, "Unterverzeichnisse", "Subfolders"));
            ui.checkbox(&mut self.content, tr(de, "nach Inhalt", "by content"));
            ui.checkbox(&mut self.nodate, tr(de, "Zeit nicht beachten", "Take no notice of the time"));
            ui.label(tr(de, "Ordner-Filter:", "Folder filter:"));
            form::field(ui, "sync-dirs", tr(de, "Ordner-Filter", "Folder filter"), &mut self.dirs, &[], 150.0).tip(tr(
                de,
                "Nur Ordner mit diesem Namen (Platzhalter), wie der Dateifilter",
                "Only folders with this name (wildcards), like the file filter",
            ));
        });
    }

    /// The toggles of the rows to show: by action, and by side.
    fn filter_column(&mut self, ui: &mut egui::Ui, de: bool) {
        ui.vertical(|ui| {
            ui.label(tr(de, "Anzeigen:", "Show:"));
            ui.horizontal(|ui| {
                let names = [
                    (tr(de, "Nach rechts kopieren", "Copy to the right"), "→"),
                    (tr(de, "Gleiche", "Equal"), "="),
                    (tr(de, "Verschiedene", "Different"), "≠"),
                    (tr(de, "Nach links kopieren", "Copy to the left"), "←"),
                ];
                for (k, (hint, s)) in names.into_iter().enumerate() {
                    if ui.add_sized([32.0, 22.0], egui::Button::new(s).selected(self.show[k])).tip(hint).clicked() {
                        self.show[k] = !self.show[k];
                    }
                }
            });
            ui.horizontal(|ui| {
                for (k, s) in [(4, tr(de, "doppelte", "both sides")), (5, tr(de, "einzelne", "one side"))] {
                    if ui.add_sized([100.0, 22.0], egui::Button::new(s).selected(self.show[k])).clicked() {
                        self.show[k] = !self.show[k];
                    }
                }
            });
        });
    }

    /// The buttons that start the synchronization and close the window.
    fn run_column(&self, ui: &mut egui::Ui, acts: &mut Acts, de: bool) {
        ui.vertical(|ui| {
            let todo = self.done
                && (0..self.rows.len())
                    .any(|i| self.shown(i) && matches!(self.rows[i].act, TO_R | TO_L | DEL_R | DEL_L));
            let run = egui::Button::new(tr(de, "Synchronisieren...", "Synchronize..."));
            if ui.add_enabled(todo, run.wrap_mode(egui::TextWrapMode::Extend)).clicked() {
                acts.run = true;
            }
            if more::push(ui, tr(de, "Schließen", "Close")) {
                acts.close = true;
            }
        });
    }

    /// The status line: the counts of the comparison, or the hint to start it.
    fn summary(&self, de: bool) -> String {
        if !self.done {
            return tr(de, "Zum Starten bitte 'Vergleichen' drücken", "Press 'Compare' to start").to_string();
        }
        let t = tally(&self.rows);
        format!(
            "{} {}  ({}: {}, {}: {}, {}: {}, {}: {})",
            tr(de, "Gefundene Dateien:", "Files found:"),
            t.found,
            tr(de, "Gleiche", "Equal"),
            t.same,
            tr(de, "Verschiedene", "Different"),
            t.diff,
            tr(de, "Einzelne links", "Only left"),
            t.left,
            tr(de, "Einzelne rechts", "Only right"),
            t.right
        )
    }

    /// Folder titles and rows as one list of lines of equal height.
    fn lines(&self, vis: &[usize]) -> Vec<Line> {
        let mut lines = vec![];
        let mut cur = "";
        for &i in vis {
            let p = parent(&self.rows[i].rel);
            if p != cur {
                cur = p;
                if !p.is_empty() {
                    lines.push(Line::Group(p.to_string()));
                }
            }
            lines.push(Line::Row(i));
        }
        lines
    }

    /// The header and the rows; a click changes the selection or the action of a row.
    fn list_ui(&mut self, ui: &mut egui::Ui, de: bool, fmt: mech::Fmt) {
        let vis: Vec<usize> = (0..self.rows.len()).filter(|&i| self.shown(i)).collect();
        let asym = self.asym_run;
        let modi = ui.input(|i| i.modifiers);
        let lines = self.lines(&vis);
        let mut out = ListOut::default();
        let mut area = egui::ScrollArea::vertical().max_height(300.0).auto_shrink([false, false]);
        let jump = self.jump.take().and_then(|j| lines.iter().position(|l| matches!(l, Line::Row(i) if *i == j)));
        more::sheet(ui, |ui| {
            let h = ui.spacing().interact_size.y;
            if let Some(n) = jump {
                area = area.vertical_scroll_offset((n as f32 * h - 140.0).max(0.0));
            }
            let cols = |w: f32| {
                let nm = ((w - 2.0 * (COL_SIZE + COL_DATE) - COL_SIGN) / 2.0).max(40.0);
                Cols { w, nm, h, fmt, asym, de, modi }
            };
            let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
            more::heads(ui, head);
            // only the visible lines are laid out; the heads stand over the columns also beside a scroll bar
            let w = area.show_rows(ui, h, lines.len(), |ui, range| {
                let k = cols(ui.available_width());
                for line in &lines[range] {
                    match line {
                        Line::Group(p) => group_title(ui, &k, p),
                        Line::Row(i) => self.row_ui(ui, &k, *i, &mut out),
                    }
                }
                k.w
            });
            header_row(&mut ui.new_child(egui::UiBuilder::new().max_rect(head)), &cols(w.inner));
        });
        self.apply_list(out, &vis, asym);
    }

    /// One row: the name and the sizes of both sides, the action between them. Clicks go to `out`.
    fn row_ui(&self, ui: &mut egui::Ui, k: &Cols, i: usize, out: &mut ListOut) {
        let x = &self.rows[i];
        let sel = self.sel.contains(&i);
        let col = row_color(x, ui);
        let name = names::leaf(&x.rel);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let h = k.h;
            let a = cell(ui, k.nm, h, if x.l.is_some() { name } else { "" }, col, false, sel);
            let b = cell(ui, COL_SIZE, h, &size_text(x, x.l, &k.fmt), col, true, sel);
            let c = cell(ui, COL_DATE, h, &date_text(x.l, &k.fmt), col, false, sel);
            let s = ui.add_enabled(x.act != EQ, egui::Button::new(sign(x.act)).min_size(vec2(COL_SIGN, h)));
            if s.clicked() {
                out.clicks.push(Click::Cycle(i));
            }
            let d = cell(ui, COL_DATE, h, &date_text(x.r, &k.fmt), col, false, sel);
            let e = cell(ui, COL_SIZE, h, &size_text(x, x.r, &k.fmt), col, true, sel);
            let f = cell(ui, k.nm, h, if x.r.is_some() { name } else { "" }, col, false, sel);
            let rr = a.union(b).union(c).union(d).union(e).union(f);
            if rr.clicked() {
                out.clicks.push(Click::Select(i, k.modi.ctrl || k.modi.command, k.modi.shift));
            } else if rr.secondary_clicked() && !self.sel.contains(&i) {
                out.clicks.push(Click::Select(i, false, false));
            }
            look::context_menu(&rr, |ui| self.row_menu(ui, k, out));
        });
    }

    /// The menu of a row: the actions the selected rows can take.
    fn row_menu(&self, ui: &mut egui::Ui, k: &Cols, out: &mut ListOut) {
        let de = k.de;
        let items = [
            (TO_R, tr(de, "→ Links nach Rechts", "→ Left to right")),
            (TO_L, tr(de, "← Rechts nach Links", "← Right to left")),
            (DEL_R, tr(de, "× Rechts löschen", "× Delete on the right")),
            (DEL_L, tr(de, "×← Links löschen", "×← Delete on the left")),
            (SKIP, tr(de, "≠ Nichts tun (ausschließen)", "≠ Do nothing (exclude)")),
        ];
        for (act, label) in items {
            let ok = self.sel.iter().any(|&j| self.offers(j, act, k.asym));
            if ui.add_enabled(ok, egui::Button::new(label)).clicked() {
                out.menu = Some(act);
                ui.close();
            }
        }
        ui.separator();
        let looks = [
            (Look::Left, tr(de, "Linke Datei anzeigen (F3)", "View the left file (F3)")),
            (Look::Right, tr(de, "Rechte Datei anzeigen", "View the right file")),
            (Look::Pair, tr(de, "Beide nacheinander anzeigen (Umschalt+F3)", "View one after the other (Shift+F3)")),
            (Look::Compare, tr(de, "Inhalte vergleichen (F4)", "Compare by content (F4)")),
        ];
        for (look, label) in looks {
            let ok = self.sel.iter().any(|&j| look_ok(&self.rows[j], look));
            if ui.add_enabled(ok, egui::Button::new(label)).clicked() {
                out.look = Some(look);
                ui.close();
            }
        }
        ui.separator();
        let name = tr(de, "Umbenennen (F6)", "Rename (F6)");
        if ui.add_enabled(self.can_rename().is_some(), egui::Button::new(name)).clicked() {
            out.rename = true;
            ui.close();
        }
        let ok = self.from.0.is_dir() && self.sel.iter().any(|&j| self.late(j));
        let name = tr(de, "Zeit links auf die von rechts setzen", "Give the left files the time of the right ones");
        if ui.add_enabled(ok, egui::Button::new(name)).clicked() {
            out.time = true;
            ui.close();
        }
    }

    /// Row `i` holds a file of the same size but another time on both sides, as after an upload to a
    /// server that keeps no times.
    fn late(&self, i: usize) -> bool {
        let x = &self.rows[i];
        x.act != EQ && matches!((x.l, x.r), (Some(l), Some(r)) if l.0 == r.0)
    }

    /// The left files of the chosen rows get the time of the right ones: then both sides are equal.
    fn take_times(&mut self) {
        let Place::Dir(l) = self.from.0.clone() else { return };
        let late: Vec<usize> = self.sel.iter().copied().filter(|&i| self.late(i)).collect();
        for i in late {
            let x = self.rows[i].clone();
            let Some(secs) = x.r.and_then(|r| u64::try_from(r.1).ok()) else { continue };
            let done = fsops::set_mtime(&at(&l, &x.rel), UNIX_EPOCH + Duration::from_secs(secs));
            match done {
                Ok(()) => self.rows[i] = Row { l: x.r, act: EQ, ..x },
                Err(e) => self.err = format!("{}: {e}", x.rel),
            }
        }
    }

    /// The one chosen row: only one at a time gets another name.
    fn can_rename(&self) -> Option<usize> {
        self.sel.first().copied().filter(|_| self.sel.len() == 1)
    }

    /// The window for the new name of a row; both files of it get the name.
    fn rename_ui(&mut self, app: &mut App, ctx: &egui::Context, enter: bool, de: bool, had: bool) {
        let Some((i, mut name)) = self.renaming.take() else { return };
        let (mut ok, mut cancel) = (enter && had, false);
        let shut = form::window(ctx, "sync-rename", tr(de, "Umbenennen", "Rename"), 340.0, |ui| {
            ui.label(tr(de, "Neuer Name, auf beiden Seiten:", "New name, on both sides:"));
            let te = ui.add(egui::TextEdit::singleline(&mut name).desired_width(320.0));
            if !had {
                te.request_focus();
            }
            more::buttons(ui, |ui| {
                ok |= more::push(ui, "OK");
                cancel = more::push(ui, tr(de, "Abbrechen", "Cancel"));
            });
        });
        let new = name.trim();
        if ok && !new.is_empty() {
            if new.contains('/') || crate::renamer::bad_name(new) {
                self.err = tr(de, "Dieser Name geht nicht.", "This name is not possible.").into();
            } else {
                self.rename(app, i, new);
            }
        } else if !shut && !cancel {
            self.renaming = Some((i, name));
        }
    }

    fn rename(&mut self, app: &mut App, i: usize, new: &str) {
        let x = &self.rows[i];
        let old = x.rel.clone();
        let rel = old.rsplit_once('/').map_or_else(|| new.to_string(), |(p, _)| format!("{p}/{new}"));
        let sides: Vec<Place> = [(&self.from.0, x.l), (&self.from.1, x.r)]
            .into_iter()
            .filter(|s| s.1.is_some())
            .map(|s| s.0.clone())
            .collect();
        let to = rel.clone();
        app.at_desk(
            tr(app.de, "Umbenennen", "Rename"),
            move |desk| {
                for (i, p) in sides.iter().enumerate() {
                    if let Err(e) = p.rename(&old, &to, desk) {
                        // both or none: the other side takes its old name again
                        let back = sides[..i].iter().find_map(|p| p.rename(&to, &old, desk).err());
                        return Some([Some(e), back].into_iter().flatten().map(|e| e.to_string()).collect::<String>());
                    }
                }
                None
            },
            move |app, err| {
                app.reload();
                let Some(w) = app.window::<SyncWin>() else { return };
                match err {
                    Some(e) => w.err = e,
                    None => w.rows[i].rel = rel,
                }
            },
        );
    }

    /// Whether row `i` can take `act` from its menu: the box cycle, or a left deletion.
    fn offers(&self, i: usize, act: u8, asym: bool) -> bool {
        let x = &self.rows[i];
        match act {
            DEL_L => x.l.is_some(),
            DEL_R => x.r.is_some(),
            _ => x.choices(asym).contains(&act),
        }
    }

    /// Applies what the list collected: the selection and the cycling of rows, then the chosen action.
    fn apply_list(&mut self, out: ListOut, vis: &[usize], asym: bool) {
        for c in out.clicks {
            match c {
                Click::Select(i, ctrl, shift) => self.select(i, ctrl, shift, vis),
                Click::Cycle(i) => self.rows[i].act = next_act(&self.rows[i], asym),
            }
        }
        if let Some(act) = out.menu {
            self.give(act);
        }
        if out.time {
            self.take_times();
        }
        if out.rename {
            self.ask_name();
        }
        if let Some(k) = out.look {
            self.look_at = self.sel.iter().copied().find(|&j| look_ok(&self.rows[j], k)).map(|j| (j, k));
        }
    }

    /// The chosen rows that can take `act` get it.
    fn give(&mut self, act: u8) {
        for i in self.sel.clone() {
            if self.offers(i, act, self.asym_run) {
                self.rows[i].act = act;
            }
        }
    }

    fn ask_name(&mut self) {
        self.renaming = self.can_rename().map(|i| (i, names::leaf(&self.rows[i].rel).to_string()));
    }

    /// Opens the file of row `i` in the viewer, or the two files in the comparison. The window of the
    /// program comes to the front; this window waits behind it.
    fn open_look(&self, app: &mut App, i: usize, k: Look) {
        let rel = self.rows[i].rel.clone();
        let (l, r) = self.from.clone();
        let sides = match k {
            Look::Compare => return cmpdlg::open_places(app, (l, rel.clone()), (r, rel)),
            Look::Left => vec![l],
            Look::Right => vec![r],
            Look::Pair => vec![l, r],
        };
        let ftp = sides.iter().any(|p| matches!(p, Place::Ftp(..)));
        if !ftp {
            let files = sides.into_iter().map(|p| match p {
                Place::Arc(zip, pre) => viewer::Src::Zip(zip, format!("{pre}{rel}")),
                Place::Dir(d) => viewer::Src::File(at(&d, &rel)),
                Place::Ftp(..) => unreachable!("handled below"),
            });
            return show_files(app, files.collect());
        }
        app.at_desk(
            tr(app.de, "Datei lesen", "Reading the file"),
            move |desk| sides.iter().map(|p| p.head(&rel, desk)).collect::<io::Result<Vec<_>>>(),
            |app, res| match res {
                Ok(files) => show_files(app, files),
                Err(e) => app.show_job_errors(&[e.to_string()], vec![]),
            },
        );
    }

    /// Takes in the folder picked in the folder tree; a new folder forgets the comparison.
    fn take_folder_pick(&mut self, app: &App, ctx: &egui::Context, enter: bool) {
        if let Some(d) = self.pick.show(app, ctx, enter) {
            let s = d.text();
            if self.pick_at == 0 {
                self.l = s;
            } else {
                self.r = s;
            }
            self.forget();
        }
    }

    /// Loads the chosen settings, deletes the ones chosen to go, and asks for a name when saving.
    fn apply_saved(&mut self, app: &mut App, acts: &mut Acts) {
        if let Some(n) = acts.load.take() {
            self.load(&app.set, &n);
        }
        if let Some(n) = acts.drop.take() {
            let mut recs = app.set.recs(SETS);
            recs.retain(|x| x[0] != n);
            app.set.set_recs(SETS, &recs);
            app.save_conf();
        }
        if acts.save {
            self.naming = Some(String::new());
        }
    }

    /// The window that asks the name of new settings, and saves the settings under it.
    fn naming_ui(&mut self, app: &mut App, ctx: &egui::Context, enter: bool, de: bool, had_name: bool) {
        let Some(name) = self.naming.as_mut().filter(|_| had_name) else { return };
        let (mut ok, mut cancel) = (enter, false);
        let shut = form::window(ctx, "sync-name", tr(de, "Einstellungen speichern", "Save settings"), 300.0, |ui| {
            ui.label(tr(de, "Name der Einstellungen:", "Name of the settings:"));
            let te = ui.add(egui::TextEdit::singleline(name).desired_width(280.0));
            if ui.memory(|m| m.focused().is_none()) {
                te.request_focus();
            }
            more::buttons(ui, |ui| {
                ok |= more::push(ui, "OK");
                cancel = more::push(ui, tr(de, "Abbrechen", "Cancel"));
            });
        });
        let name = name.trim().to_string();
        if ok && !name.is_empty() {
            self.store(&mut app.set, &name);
            app.save_conf();
        }
        if shut || cancel || (ok && !name.is_empty()) {
            self.naming = None;
        }
    }

    /// F3 and F4: which files of the marked rows are to be opened.
    fn look_keys(&mut self, ctx: &egui::Context) {
        use egui::{Key, Modifiers as M};
        let hit = |m: M, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        let look = if hit(M::SHIFT, Key::F3) {
            Some(Look::Pair)
        } else if hit(M::NONE, Key::F3) {
            Some(Look::Left)
        } else {
            hit(M::NONE, Key::F4).then_some(Look::Compare)
        };
        let Some(want) = look else {
            return;
        };
        let pick = |k: Look| self.sel.iter().copied().find(|&j| look_ok(&self.rows[j], k)).map(|j| (j, k));
        // without a left file the right one is shown
        self.look_at = pick(want).or_else(|| pick(Look::Right).filter(|_| want != Look::Compare));
    }

    /// Del: what only the left side has goes there, everything else on the right.
    fn delete_marked(&mut self) {
        for i in self.sel.clone() {
            self.rows[i].act = if self.rows[i].r.is_some() { DEL_R } else { DEL_L };
        }
    }

    /// Moves the selection `step` rows among those shown.
    fn step_sel(&mut self, step: i64, vis: &[usize]) {
        if step == 0 || vis.is_empty() {
            return;
        }
        let cur = self.anchor.and_then(|a| vis.iter().position(|&v| v == a));
        let to = cur.map_or(0, |c| (c as i64 + step).clamp(0, vis.len() as i64 - 1) as usize);
        self.select(vis[to], false, false, vis);
        self.jump = Some(vis[to]);
    }

    /// The keys of the list: F3 and F4 open files, F6 renames, the arrows move the selection, with
    /// Ctrl they give the direction; Space excludes, Del deletes.
    fn list_keys(&mut self, ctx: &egui::Context, vis: &[usize]) {
        use egui::{Key, Modifiers as M};
        let hit = |m: M, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        self.look_keys(ctx);
        if hit(M::NONE, Key::F6) {
            self.ask_name();
        }
        if ctx.memory(|m| m.focused().is_some()) {
            return;
        }
        let acts = [(M::CTRL, Key::ArrowRight, TO_R), (M::CTRL, Key::ArrowLeft, TO_L), (M::NONE, Key::Space, SKIP)];
        for (m, k, act) in acts {
            if hit(m, k) {
                self.give(act);
            }
        }
        if hit(M::NONE, Key::Delete) {
            self.delete_marked();
        }
        let step = hit(M::NONE, Key::ArrowDown) as i64 - hit(M::NONE, Key::ArrowUp) as i64;
        self.step_sel(step, vis);
    }

    /// The folder changes of the main window: a picked folder, reset, swap, compare, and the start of the run.
    fn apply_folder_acts(&mut self, app: &mut App, acts: &Acts, home: &[String; 2]) {
        if let Some(i) = acts.pick {
            let at = if i == 0 { self.l.clone() } else { self.r.clone() };
            self.pick.open(&*app, Path::new(at.trim()));
            self.pick_at = i;
        }
        if acts.reset {
            self.l = home[0].clone();
            self.r = home[1].clone();
            self.forget();
        }
        if acts.swap {
            std::mem::swap(&mut self.l, &mut self.r);
            self.forget();
        }
        if acts.cmp {
            self.compare(app);
        }
        if acts.run && self.run.is_none() {
            // what the filter hides is left alone
            let rows = (0..self.rows.len()).filter(|&i| self.shown(i)).map(|i| self.rows[i].clone()).collect();
            let ntfs = app.set.free("sync.ntfs") == "1";
            self.run = Some(Run::new(rows, self.from.clone(), [self.l.clone(), self.r.clone()], ntfs));
        }
    }

    /// The run goes on in the background: what was compared no longer counts.
    fn behind(&mut self, de: bool) {
        self.forget();
        self.err = tr(de, "Der Abgleich läuft im Hintergrund.", "The run goes on in the background.").into();
    }

    /// Shows the window "Synchronisieren" while it is open, and takes its result.
    fn show_run(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) {
        if let Some(run) = self.run.as_mut() {
            match run.show(app, ctx, enter) {
                Next::Stay => {}
                Next::Close => self.run = None,
                Next::Behind => {
                    self.run = None;
                    self.behind(app.de);
                }
                Next::Started => {
                    self.run = None;
                    self.again = true;
                }
            }
        }
    }
}

/// What the main window draws with, for one frame.
struct MainFrame<'a> {
    de: bool,
    fmt: mech::Fmt,
    hist: &'a [Vec<String>; 3],
    marked: bool,
    sets: &'a [String],
}

/// The menu of the saved settings: load, save, delete, and taking over the folders of the main window.
fn saved_menu(ui: &mut egui::Ui, acts: &mut Acts, de: bool, sets: &[String]) {
    for s in sets {
        if ui.button(s.as_str()).clicked() {
            acts.load = Some(s.clone());
            ui.close();
        }
    }
    if !sets.is_empty() {
        ui.separator();
    }
    if ui.button(tr(de, "Einstellungen speichern...", "Save settings...")).clicked() {
        acts.save = true;
        ui.close();
    }
    ui.add_enabled_ui(!sets.is_empty(), |ui| {
        look::menu_button(ui, tr(de, "Eintrag löschen", "Delete entry"), |ui| {
            for s in sets {
                if ui.button(s.as_str()).clicked() {
                    acts.drop = Some(s.clone());
                    ui.close();
                }
            }
        });
    });
    ui.separator();
    if ui.button(tr(de, "Ordner aus dem Hauptfenster übernehmen", "Take the folders of the main window")).clicked() {
        acts.reset = true;
        ui.close();
    }
}

/// Column widths and settings of the list, the same for every row of a frame.
struct Cols {
    w: f32,
    nm: f32,
    h: f32,
    fmt: mech::Fmt,
    asym: bool,
    de: bool,
    modi: egui::Modifiers,
}

/// A line of the compare list: a folder title, or the row with that index.
enum Line {
    Group(String),
    Row(usize),
}

/// What the list collected in one frame: clicks on its rows, and a choice from a row's menu.
#[derive(Default)]
struct ListOut {
    clicks: Vec<Click>,
    menu: Option<u8>,
    look: Option<Look>,
    rename: bool,
    /// the left files take the time of the right ones
    time: bool,
}

const COL_SIZE: f32 = 70.0;
const COL_DATE: f32 = 125.0;
const COL_SIGN: f32 = 34.0;

/// The header of the list: the columns of both sides, and the sign between them.
fn header_row(ui: &mut egui::Ui, k: &Cols) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let widths = [k.nm, COL_SIZE, COL_DATE, COL_SIGN, COL_DATE, COL_SIZE, k.nm];
        let heads = [
            tr(k.de, "Name", "Name"),
            tr(k.de, "Größe", "Size"),
            tr(k.de, "Datum", "Date"),
            "<=>",
            tr(k.de, "Datum", "Date"),
            tr(k.de, "Größe", "Size"),
            tr(k.de, "Name", "Name"),
        ];
        let strong = ui.visuals().strong_text_color();
        for (wd, t) in widths.iter().zip(heads) {
            cell(ui, *wd, k.h, t, strong, false, false);
        }
    });
}

/// The folder that the rows below belong to, drawn across the list.
fn group_title(ui: &mut egui::Ui, k: &Cols, p: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(k.w, k.h), Sense::hover());
    let txt = format!("{p}{}", std::path::MAIN_SEPARATOR);
    ui.painter().with_clip_rect(rect).text(
        rect.left_center() + vec2(4.0, 0.0),
        Align2::LEFT_CENTER,
        txt,
        egui::TextStyle::Body.resolve(ui.style()),
        ui.visuals().strong_text_color(),
    );
}

/// The color of a row: green only on the left, blue only on the right, red when it is to be changed.
fn row_color(x: &Row, ui: &egui::Ui) -> Color32 {
    let pal = look::pal(ui);
    match (x.l.is_some(), x.r.is_some()) {
        (true, false) => pal.good,
        (false, true) => pal.accent,
        _ if x.act != EQ => pal.danger,
        _ => ui.visuals().text_color(),
    }
}

/// The size shown for a side: folders say so, files show their bytes.
fn size_text(x: &Row, v: Option<(u64, i64)>, fmt: &mech::Fmt) -> String {
    match v {
        Some(_) if x.dir => "<DIR>".to_string(),
        Some((s, _)) => mech::thousands(s, fmt),
        None => String::new(),
    }
}

/// The date shown for a side.
fn date_text(v: Option<(u64, i64)>, fmt: &mech::Fmt) -> String {
    v.map_or(String::new(), |(_, t)| stamp(t, fmt))
}

/// One cell of a row: text in a fixed width, clickable. Right-aligned for the sizes.
fn cell(ui: &mut egui::Ui, w: f32, h: f32, text: &str, color: Color32, right: bool, sel: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());
    if sel {
        ui.painter().rect_filled(rect, 0.0, ui.visuals().selection.bg_fill);
    }
    let (align, x) =
        if right { (Align2::RIGHT_CENTER, rect.right() - 4.0) } else { (Align2::LEFT_CENTER, rect.left() + 4.0) };
    ui.painter().with_clip_rect(rect).text(
        pos2(x, rect.center().y),
        align,
        text,
        egui::TextStyle::Body.resolve(ui.style()),
        color,
    );
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
    resp
}

impl form::Tool for SyncWin {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        if std::mem::take(&mut self.again) {
            self.compare(app);
        }
        let de = app.de;
        let fmt = app.opts.fmt;
        let title = tr(de, "Ordner abgleichen", "Match folders");
        let had_run = self.run.is_some();
        self.take_folder_pick(app, ctx, enter);
        let marked = app.panels.iter().any(|p| p.entries.iter().any(|e| e.selected));
        let hist = [
            form::history(&app.set, "sync.l"),
            form::history(&app.set, "sync.r"),
            form::history(&app.set, "sync.mask"),
        ];
        let home = [Place::shown(app, 0), Place::shown(app, 1)];
        let mut acts = Acts::default();
        let sets: Vec<String> = app.set.recs(SETS).into_iter().map(|mut x| x.swap_remove(0)).collect();
        let had_name = self.naming.is_some();
        let had_new = self.renaming.is_some();
        if !had_run && !had_name && !had_new && !self.pick.is_open() {
            let vis: Vec<usize> = (0..self.rows.len()).filter(|&i| self.shown(i)).collect();
            self.list_keys(ctx, &vis);
        }
        let frame = MainFrame { de, fmt, hist: &hist, marked, sets: &sets };
        let closed = form::window(ctx, "sync", title, 660.0, |ui| self.main_ui(ui, &mut acts, &frame));
        self.apply_saved(app, &mut acts);
        self.naming_ui(app, ctx, enter, de, had_name);
        self.apply_folder_acts(app, &acts, &home);
        self.rename_ui(app, ctx, enter, de, had_new);
        if let Some((i, k)) = self.look_at.take() {
            // a window of the program takes the front: true keeps this one behind it
            self.open_look(app, i, k);
            return true;
        }
        // the main window's own close is ignored while the confirmation is in front
        let keep = !(closed && !had_run && !had_name && !had_new) && !acts.close;
        self.show_run(app, ctx, enter);
        keep
    }
}

/// The viewer over these files; the window waits behind it.
fn show_files(app: &mut App, files: Vec<viewer::Src>) {
    match viewer::Viewer::open(&app.set, files, 0) {
        Ok(v) => app.over_tool(Dlg::View(Box::new(v))),
        Err(e) => app.show_job_errors(&[e.to_string()], vec![]),
    }
}

/// Opens the window (the command "Ordner abgleichen").
/// `arg` is what was typed behind the command SYNCOPEN: the name of saved settings; with "=" in front
/// the comparison starts at once.
pub fn open(app: &mut App, arg: &str) {
    let mut w = SyncWin::new(app);
    let arg = arg.trim();
    let name = arg.trim_start_matches('=').trim();
    if !name.is_empty() && !w.load(&app.set, name) {
        return app.error(format!(
            "{}: {name}",
            tr(app.de, "Diese Einstellungen gibt es nicht", "There are no such settings")
        ));
    }
    w.again = arg.starts_with('=');
    app.tool(w);
}

/// The list the window shows, for the tests: relative path and action of each row.
#[cfg(test)]
pub fn list_of(dlg: &mut crate::Dlg) -> Option<Vec<(String, u8)>> {
    form::state::<SyncWin>(dlg).filter(|w| w.done).map(|w| w.rows.iter().map(|x| (x.rel.clone(), x.act)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::e2e::*;
    use crate::Dlg;
    use egui::{Key, Role};
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    fn stop() -> tools::Stop {
        Arc::new(AtomicBool::new(false))
    }

    fn opts() -> Opts {
        Opts { mask: "*.*".into(), ..Default::default() }
    }

    #[test]
    fn very_deep_folders_do_not_overflow_the_stack() {
        let t = tempfile::tempdir().unwrap();
        fsops::deep_folder(&t.path().join("a"));
        let mut out = vec![];
        walk(t.path(), &Opts { sub: true, ..opts() }, &stop(), &mut out).unwrap();
        assert_eq!(out.len() as u64, fsops::DEEP + 1);
    }

    fn set_time(p: &Path, secs: u64) {
        let t = UNIX_EPOCH + Duration::from_secs(1_600_000_000 + secs);
        fs::File::options().write(true).open(p).unwrap().set_modified(t).unwrap();
    }

    fn fill(dir: &Path, name: &str, n: usize) {
        fs::write(dir.join(name), vec![b'x'; n]).unwrap();
    }

    /// Two folders "l" and "r" below a fresh temp folder, which goes with the first value; `files` as in Rig
    /// ("x/" = folder, else the content).
    fn pair(files: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf, PathBuf) {
        let t = tempfile::Builder::new().prefix("twin-panel-syncdlg-").tempdir().unwrap();
        let base = t.path().to_path_buf();
        for (rel, content) in files {
            let p = rel.split('/').filter(|c| !c.is_empty()).fold(base.clone(), |p, c| p.join(c));
            if rel.ends_with('/') {
                fs::create_dir_all(&p).unwrap();
            } else {
                fs::create_dir_all(p.parent().unwrap()).unwrap();
                fs::write(&p, content).unwrap();
            }
        }
        fs::create_dir_all(base.join("l")).unwrap();
        fs::create_dir_all(base.join("r")).unwrap();
        (t, base.join("l"), base.join("r"))
    }

    fn desk(stop: &tools::Stop) -> Desk<'_> {
        static NOTE: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
        Desk {
            kit: Default::default(),
            conf: Default::default(),
            how: Default::default(),
            seen: Default::default(),
            sent: false,
            stop,
            note: &NOTE,
        }
    }

    fn planned(l: &Path, r: &Path, o: &Opts, stop: &tools::Stop) -> io::Result<Vec<Row>> {
        plan(&Place::Dir(l.into()), &Place::Dir(r.into()), o, &mut desk(stop))
    }

    /// Every folder of an archive comes from one look into it: the same rows as folder by folder, empty ones too.
    #[test]
    fn an_archive_lists_as_its_folders_do() {
        let (t, _, _) = pair(&[]);
        let zip = t.path().join("a.zip");
        let mut w = zip::ZipWriter::new(fs::File::create(&zip).unwrap());
        let how = zip::write::SimpleFileOptions::default();
        w.start_file("d/deep/x.txt", how).unwrap();
        w.add_directory("d", how).unwrap();
        w.add_directory("d/none", how).unwrap();
        w.start_file("d\\y.txt", how).unwrap();
        w.start_file("d//odd.txt", how).unwrap();
        w.start_file("top.txt", how).unwrap();
        w.finish().unwrap();
        let tree = fsops::ZipTree::read(&zip).unwrap();
        let row = |e: &fsops::Entry| (e.name.clone(), e.is_dir, e.size, e.mtime, e.date.clone(), e.order);
        for pre in ["", "d/", "d/deep/", "d/none/", "no/such/"] {
            let old = fsops::list_zip(&zip, pre).unwrap();
            assert_eq!(tree.list(pre).iter().map(row).collect::<Vec<_>>(), old.iter().map(row).collect::<Vec<_>>());
        }
        let stop = stop();
        let mut desk = desk(&stop);
        let o = Opts { empty: true, sub: true, ..opts() };
        let mut items = |pre: &str| {
            let v = read(&Place::Arc(zip.clone(), pre.into()), &o, t.path(), &mut desk).unwrap();
            let mut v: Vec<_> = v.into_iter().map(|i| (i.rel, i.empty)).collect();
            v.sort();
            v.into_iter().map(|(rel, empty)| format!("{rel}{}", if empty { " leer" } else { "" })).collect::<Vec<_>>()
        };
        assert_eq!(items(""), ["d", "d/deep", "d/deep/x.txt", "d/none leer", "d/y.txt", "top.txt"]);
        assert_eq!(items("d/"), ["deep", "deep/x.txt", "none leer", "y.txt"]);
    }

    fn rows(l: &Path, r: &Path, o: &Opts) -> Vec<(String, u8)> {
        planned(l, r, o, &stop()).unwrap().into_iter().map(|x| (x.rel, x.act)).collect()
    }

    fn row(rel: &str, act: u8) -> (String, u8) {
        (rel.to_string(), act)
    }

    /// An example: a.txt on both sides (same time, 23 and 10 bytes), seven files only on the left.
    fn fill_example(l: &Path, r: &Path) {
        for (n, s) in [
            ("a.sfv", 16),
            ("a.txt", 23),
            ("b.txt", 27),
            ("big.001", 100),
            ("big.crc", 40),
            ("mail.uue", 32),
            ("pack.zip", 116),
            ("Report 2024.doc", 1),
        ] {
            fill(l, n, s);
        }
        fill(r, "a.txt", 10);
        set_time(&l.join("a.txt"), 500);
        set_time(&r.join("a.txt"), 500);
    }

    #[test]
    fn example_numbers_of_the_original() {
        let (_t, l, r) = pair(&[]);
        fill_example(&l, &r);
        let list = planned(&l, &r, &opts(), &stop()).unwrap();
        let t = tally(&list);
        assert_eq!((t.found, t.same, t.diff, t.left, t.right), (8, 0, 1, 7, 0));
        // same time, other size: nothing is decided
        assert_eq!(list.iter().find(|x| x.rel == "a.txt").unwrap().act, SKIP);
        let w = work(&list);
        assert_eq!((w.lr, w.lr_bytes, w.rl, w.del), (7, 16 + 27 + 100 + 40 + 32 + 116 + 1, 0, 0));
    }

    #[test]
    fn options_change_the_plan() {
        let (_t, l, r) = pair(&[
            ("l/same.txt", "s"),
            ("l/newer.txt", "NEW"),
            ("l/only.txt", "only-l"),
            ("l/sub/deep.txt", "deep"),
            ("l/empty/", ""),
            ("l/tw.txt", "AAAA"),
            ("r/same.txt", "s"),
            ("r/newer.txt", "old"),
            ("r/right.txt", "only-r"),
            ("r/tw.txt", "BB"),
            ("r/empty/", ""),
        ]);
        set_time(&l.join("same.txt"), 0);
        set_time(&r.join("same.txt"), 0);
        set_time(&l.join("newer.txt"), 500);
        set_time(&r.join("newer.txt"), 100);
        set_time(&l.join("tw.txt"), 50);
        set_time(&r.join("tw.txt"), 50);
        let mut o = opts();
        // flat: no subfolders, no empty folders
        assert_eq!(
            rows(&l, &r, &o),
            [
                row("newer.txt", TO_R),
                row("only.txt", TO_R),
                row("right.txt", TO_L),
                row("same.txt", EQ),
                row("tw.txt", SKIP)
            ]
        );
        // the filter: "include | exclude"
        o.mask = "*.txt|tw.*".into();
        assert_eq!(rows(&l, &r, &o).len(), 4);
        assert!(!rows(&l, &r, &o).iter().any(|x| x.0 == "tw.txt"));
        o.mask = "*.*".into();
        o.sub = true;
        assert!(rows(&l, &r, &o).contains(&row("sub/deep.txt", TO_R)));
        o.empty = true;
        assert_eq!(rows(&l, &r, &o).iter().filter(|x| x.0 == "empty").count(), 1);
        assert!(rows(&l, &r, &o).contains(&row("empty", EQ)));
        o.empty = false;
        // "Zeit nicht beachten": the newer file no longer decides; same size = equal
        o.nodate = true;
        assert!(rows(&l, &r, &o).contains(&row("newer.txt", EQ)));
        o.nodate = false;
        // "nach Inhalt": other size at the same time stays undecided
        o.content = true;
        assert!(rows(&l, &r, &o).contains(&row("tw.txt", SKIP)));
        o.content = false;
        // "Nur markierte": only the names marked in a panel
        o.only = Some(["newer.txt".to_string(), "right.txt".to_string()].into_iter().collect());
        assert_eq!(rows(&l, &r, &o), [row("newer.txt", TO_R), row("right.txt", TO_L)]);
    }

    #[test]
    fn content_compare_ignores_the_date() {
        let (_t, l, r) = pair(&[("l/a.txt", "same"), ("r/a.txt", "same"), ("l/b.txt", "1234"), ("r/b.txt", "5678")]);
        set_time(&l.join("a.txt"), 900);
        set_time(&r.join("a.txt"), 10);
        set_time(&l.join("b.txt"), 10);
        set_time(&r.join("b.txt"), 10);
        // by content: the same bytes are equal whatever the date; other bytes at the same time are undecided
        assert_eq!(rows(&l, &r, &Opts { content: true, ..opts() }), [row("a.txt", EQ), row("b.txt", SKIP)]);
        // by size and date: the newer left file decides, the same size and time is equal
        assert_eq!(rows(&l, &r, &opts()), [row("a.txt", TO_R), row("b.txt", EQ)]);
    }

    #[test]
    fn asymmetric_mirrors_the_left_side() {
        let (_t, l, r) = pair(&[
            ("l/copy.txt", "c"),
            ("l/diff.txt", "new"),
            ("r/diff.txt", "old-data"),
            ("r/extra.txt", "x"),
            ("r/dir/", ""),
            ("l/hold/", ""),
            ("r/hold/", ""),
        ]);
        set_time(&l.join("diff.txt"), 10);
        set_time(&r.join("diff.txt"), 999);
        let o = Opts { asym: true, empty: true, ..opts() };
        // the newer file on the right is overwritten too; what only the right has is deleted
        assert_eq!(
            rows(&l, &r, &o),
            [row("copy.txt", TO_R), row("diff.txt", TO_R), row("dir", DEL_R), row("extra.txt", DEL_R), row("hold", EQ)]
        );
        assert!(!rows(&l, &r, &o).iter().any(|x| x.1 == TO_L));
    }

    #[test]
    fn folder_filter_skips_other_folders() {
        let (_t, l, r) = pair(&[("l/keep/a.txt", "a"), ("l/skip/b.txt", "b"), ("r/keep/", ""), ("r/skip/", "")]);
        let o = Opts { sub: true, dirs: "keep".into(), ..opts() };
        assert_eq!(rows(&l, &r, &o), [row("keep/a.txt", TO_R)], "the other folder is not walked");
        let all = Opts { sub: true, dirs: "*.*".into(), ..opts() };
        assert_eq!(rows(&l, &r, &all).len(), 2, "the default walks every folder");
    }

    #[test]
    fn what_the_menu_offers_for_a_row() {
        let r = Rig::plain("syncdlg-offers", &[]);
        let mut w = SyncWin::new(&r.app);
        let row = |l: bool, r: bool| Row {
            rel: "x".into(),
            dir: false,
            l: l.then_some((1, 0)),
            r: r.then_some((1, 0)),
            act: EQ,
        };
        w.rows = vec![row(true, false), row(false, true), row(true, true)];
        // each side can be deleted where it has something; the box cycle never reaches the left one
        assert_eq!([0, 1, 2].map(|i| w.offers(i, DEL_L, false)), [true, false, true]);
        assert_eq!([0, 1, 2].map(|i| w.offers(i, DEL_R, false)), [false, true, true]);
        assert!(!w.rows[0].choices(false).contains(&DEL_L));
        assert_eq!(sign(DEL_L), "×←");
        w.rows[0].act = DEL_L;
        assert_eq!(work(&w.rows).del_l, 1);
        // one row at a time gets another name, in an archive too
        w.sel = [1].into();
        assert_eq!(w.can_rename(), Some(1));
        w.from.1 = Place::Arc("a.zip".into(), String::new());
        assert_eq!(w.can_rename(), Some(1));
    }

    #[test]
    fn empty_folders_only_when_asked() {
        let (_t, l, r) = pair(&[("l/e/", ""), ("l/full/x.txt", "x"), ("r/d/", "")]);
        assert_eq!(rows(&l, &r, &Opts { empty: true, ..opts() }), [row("d", TO_L), row("e", TO_R)]);
        assert!(rows(&l, &r, &opts()).is_empty());
        assert!(!rows(&l, &r, &opts()).iter().any(|x| x.0 == "e" || x.0 == "d"));
        // a folder with files is not a row, its files are
        assert!(rows(&l, &r, &Opts { sub: true, empty: true, ..opts() }).contains(&row("full/x.txt", TO_R)));
    }

    #[test]
    fn choices_and_their_cycle() {
        let rw = |act: u8, l: bool, r: bool| Row {
            rel: "x".into(),
            dir: false,
            l: l.then_some((1, 0)),
            r: r.then_some((1, 0)),
            act,
        };
        assert_eq!(rw(TO_R, true, true).choices(false), &[TO_R, TO_L, SKIP]);
        assert_eq!(rw(TO_R, true, true).choices(true), &[TO_R, SKIP]);
        assert_eq!(rw(TO_R, true, false).choices(false), &[TO_R, SKIP]);
        assert_eq!(rw(TO_L, false, true).choices(false), &[TO_L, SKIP, DEL_R]);
        assert_eq!(rw(DEL_R, false, true).choices(true), &[SKIP, DEL_R]);
        assert!(rw(EQ, true, true).choices(false).is_empty());
        // the box goes round: → ← ≠ and back to →
        let mut x = rw(TO_R, true, true);
        let mut seen = vec![];
        for _ in 0..3 {
            x.act = next_act(&x, false);
            seen.push(x.act);
        }
        assert_eq!(seen, [TO_L, SKIP, TO_R]);
        assert_eq!(next_act(&rw(EQ, true, true), false), EQ);
    }

    #[test]
    fn plan_stops_on_request() {
        let (_t, l, r) = pair(&[("l/a.txt", "a")]);
        let st: tools::Stop = Arc::new(AtomicBool::new(true));
        assert_eq!(planned(&l, &r, &opts(), &st).unwrap_err().kind(), io::ErrorKind::Interrupted);
    }

    #[test]
    fn selection_with_ctrl_and_shift() {
        let r = Rig::plain("syncdlg-sel", &[]);
        let mut w = SyncWin::new(&r.app);
        w.rows =
            (0..5).map(|i| Row { rel: format!("f{i}"), dir: false, l: Some((1, 0)), r: None, act: TO_R }).collect();
        let vis: Vec<usize> = (0..5).collect();
        w.select(1, false, false, &vis);
        assert_eq!(w.sel, BTreeSet::from([1]));
        w.select(3, true, false, &vis);
        assert_eq!(w.sel, BTreeSet::from([1, 3]));
        w.select(4, false, true, &vis);
        assert_eq!(w.sel, BTreeSet::from([3, 4]));
        w.select(0, true, false, &vis);
        assert_eq!(w.sel, BTreeSet::from([0, 3, 4]));
    }

    fn win(r: &mut Rig) -> &mut SyncWin {
        form::state::<SyncWin>(&mut r.app.dlg).expect("the sync window is open")
    }

    /// The example in the panels: 7 files only on the left (their sizes add up to 332 bytes), a.txt on both sides.
    fn example_rig(name: &str) -> Rig {
        let mut r = Rig::plain(name, &[("l/", ""), ("r/", "")]);
        fill_example(&r.p("l"), &r.p("r"));
        r.app.opts.trash = false;
        r.go(0, "l");
        r.go(1, "r");
        r
    }

    #[test]
    fn window_shows_the_example_numbers_and_the_run_box() {
        let mut r = example_rig("syncdlg-example");
        r.menu("Befehle", "Ordner abgleichen...");
        assert!(r.sees(Role::Button, "Vergleichen") && r.greyed("Synchronisieren..."));
        r.click(Role::Button, "Vergleichen", 0);
        r.wait();
        assert_eq!(list_of(&mut r.app.dlg).unwrap().len(), 8);
        let status = "Gefundene Dateien: 8  (Gleiche: 0, Verschiedene: 1, Einzelne links: 7, Einzelne rechts: 0)";
        assert!(r.labels(Role::Label).contains(&status));
        r.click(Role::Button, "Synchronisieren...", 0);
        assert!(r.sees(Role::CheckBox, "Von links nach rechts: Kopiere 7 Datei(en), totale Größe: 332 Bytes"));
        assert!(r.greyed("Rechts: 0 Datei(en) löschen"));
        // Esc leaves the run box, the list stays
        r.key(Key::Escape, NONE);
        assert!(win(&mut r).run.is_none());
        r.click(Role::Button, "Schließen", 0);
        assert!(r.calm());
    }

    #[test]
    fn saved_settings_and_the_command_that_names_them() {
        let mut r = Rig::plain("syncdlg-sets", &[("l/", ""), ("r/", ""), ("l/sub/b.txt", "BB"), ("r/gone.txt", "old")]);
        let mut w = SyncWin::new(&r.app);
        (w.l, w.r, w.sub) = (r.p("l").display().to_string(), r.p("r").display().to_string(), true);
        w.store(&mut r.app.set, "Paar");
        // the name alone opens the window filled in; "=" in front compares at once
        r.text("SYNCOPEN paar");
        r.key(Key::Enter, NONE);
        assert!(list_of(&mut r.app.dlg).is_none());
        assert!(form::state::<SyncWin>(&mut r.app.dlg).is_some_and(|w| w.sub && w.l.ends_with('l')));
        r.key(Key::Escape, NONE);
        r.text("SYNCOPEN =Paar");
        r.key(Key::Enter, NONE);
        r.wait();
        assert_eq!(list_of(&mut r.app.dlg).unwrap(), [row("gone.txt", TO_L), row("sub/b.txt", TO_R)]);
        // the star: the settings are in its menu, a new name is asked for and kept
        r.click(Role::Button, "⭐", 0);
        assert!(r.sees(Role::Button, "Paar"));
        r.click(Role::Button, "Einstellungen speichern...", 0);
        r.text("Zwei");
        r.key(Key::Enter, NONE);
        assert_eq!(r.app.set.recs(SETS).iter().map(|x| x[0].as_str()).collect::<Vec<_>>(), ["Paar", "Zwei"]);
        assert!(matches!(r.app.dlg, Dlg::Tool(_)), "the window stays");
        r.key(Key::Escape, NONE);
        // settings that are not there
        r.text("SYNCOPEN =fehlt");
        r.key(Key::Enter, NONE);
        assert!(matches!(r.app.dlg, Dlg::Info { .. }));
    }

    #[test]
    fn window_compares_and_runs() {
        let mut r = Rig::plain(
            "syncdlg-win",
            &[
                ("l/", ""),
                ("r/", ""),
                ("l/a.txt", "AAAA"),
                ("l/sub/b.txt", "BB"),
                ("r/gone.txt", "old"),
                ("r/a.txt", "AA"),
            ],
        );
        set_time(&r.p("l/a.txt"), 500);
        set_time(&r.p("r/a.txt"), 500);
        r.app.opts.trash = false;
        r.go(0, "l");
        r.go(1, "r");
        r.menu("Befehle", "Ordner abgleichen...");
        r.click(Role::Button, "Vergleichen", 0);
        r.wait();
        // without subfolders: a.txt has the same time and another size, so it is undecided; gone.txt goes left
        assert_eq!(list_of(&mut r.app.dlg).unwrap(), [row("a.txt", SKIP), row("gone.txt", TO_L)]);
        r.click(Role::CheckBox, "Unterverzeichnisse", 0);
        r.click(Role::Button, "Vergleichen", 0);
        r.wait();
        assert_eq!(
            list_of(&mut r.app.dlg).unwrap(),
            [row("a.txt", SKIP), row("gone.txt", TO_L), row("sub/b.txt", TO_R)]
        );
        r.click(Role::Button, "Synchronisieren...", 0);
        assert!(r.sees(Role::CheckBox, "Von links nach rechts: Kopiere 1 Datei(en), totale Größe: 2 Bytes"));
        assert!(r.sees(Role::CheckBox, "Von rechts nach links: Kopiere 1 Datei(en), totale Größe: 3 Bytes"));
        r.click(Role::Button, "OK", 0);
        r.wait();
        // the window is back and has compared again
        r.wait();
        assert_eq!(r.read("r/sub/b.txt"), "BB");
        assert_eq!(r.read("l/gone.txt"), "old");
        assert_eq!((r.read("l/a.txt"), r.read("r/a.txt")), ("AAAA".to_string(), "AA".to_string()));
        assert!(list_of(&mut r.app.dlg).unwrap().iter().all(|x| x.1 == EQ || x.0 == "a.txt"));
        r.click(Role::Button, "Schließen", 0);
        assert!(r.calm());
    }

    #[test]
    fn asymmetric_run_deletes_what_only_the_right_has() {
        let mut r = Rig::plain(
            "syncdlg-asym",
            &[("l/", ""), ("r/", ""), ("l/keep.txt", "k"), ("r/keep.txt", "k"), ("r/gone.txt", "old")],
        );
        set_time(&r.p("l/keep.txt"), 5);
        set_time(&r.p("r/keep.txt"), 5);
        r.app.opts.trash = false;
        r.go(0, "l");
        r.go(1, "r");
        r.menu("Befehle", "Ordner abgleichen...");
        r.click(Role::CheckBox, "Asymmetrisch", 0);
        r.click(Role::Button, "Vergleichen", 0);
        r.wait();
        assert_eq!(list_of(&mut r.app.dlg).unwrap(), [row("gone.txt", DEL_R), row("keep.txt", EQ)]);
        r.click(Role::Button, "Synchronisieren...", 0);
        assert!(r.sees(Role::CheckBox, "Rechts: 1 Datei(en) löschen"));
        r.click(Role::Button, "OK", 0);
        r.wait();
        assert!(!r.has("r/gone.txt"));
        assert_eq!(r.read("r/keep.txt"), "k");
        r.click(Role::Button, "Schließen", 0);
        assert!(r.calm());
    }

    #[test]
    fn failed_copy_brings_the_window_back() {
        let mut r = Rig::plain("syncdlg-err", &[("l/", ""), ("r/", ""), ("l/sub/x.txt", "X"), ("r/sub", "a file")]);
        r.app.opts.trash = false;
        r.go(0, "l");
        r.go(1, "r");
        r.menu("Befehle", "Ordner abgleichen...");
        r.click(Role::CheckBox, "Unterverzeichnisse", 0);
        r.click(Role::Button, "Vergleichen", 0);
        r.wait();
        r.click(Role::Button, "Synchronisieren...", 0);
        // the file "sub" on the right would go left onto a folder: that part is left out here
        win(&mut r).run.as_mut().unwrap().cp_l = false;
        r.click(Role::Button, "OK", 0);
        // the copy into the file "sub" fails and is left out: the message comes, then the window
        assert_eq!(r.asks(), 7);
        r.click(Role::Button, "Alle Fehler überspringen", 0);
        r.wait();
        assert!(matches!(r.app.dlg, Dlg::Info { .. }));
        r.key(Key::Enter, NONE);
        assert!(matches!(r.app.dlg, Dlg::Tool(_)));
        r.wait();
        r.wait();
        assert!(list_of(&mut r.app.dlg).is_some());
        r.click(Role::Button, "Schließen", 0);
        assert!(r.calm());
    }

    #[test]
    fn a_side_that_is_no_place_is_refused() {
        let mut r = Rig::plain("syncdlg-place", &[("l/a.txt", "a"), ("r/", "")]);
        r.go(0, "l");
        r.menu("Befehle", "Ordner abgleichen...");
        win(&mut r).r = r.p("r/a.txt").display().to_string();
        r.click(Role::Button, "Vergleichen", 0);
        r.settle();
        assert!(win(&mut r).err.contains("vorhandener Ordner"));
        assert!(list_of(&mut r.app.dlg).is_none());
    }

    #[test]
    fn window_refuses_the_same_folder() {
        let mut r = Rig::plain("syncdlg-same", &[("l/a.txt", "a")]);
        r.go(0, "l");
        r.go(1, "l");
        r.menu("Befehle", "Ordner abgleichen...");
        r.click(Role::Button, "Vergleichen", 0);
        r.settle();
        assert_eq!(win(&mut r).err, "Links und rechts ist derselbe Ordner.");
        // what went wrong below the window is said in its language, too
        win(&mut r).finish(Err(format!("a.txt: {}", tools::TOO_MANY)));
        r.settle();
        let said = "a.txt: zu viele Dateien, höchstens 200000 lassen sich vergleichen";
        assert!(r.sees(egui::Role::Label, said), "{:?}", r.labels(egui::Role::Label));
    }
}
