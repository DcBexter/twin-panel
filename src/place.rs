//! Where the tool windows find files: in a folder, inside an archive or on the FTP server. A tool
//! lists a place, takes files out of it into a folder of its own, and carries files between two places.
use super::ftplink::{self, Link};
use super::{arcedit, arcwin, extra, form, fsops, ftp, ftpcopy, pack, tools, tr, viewer, App, Arc, Dlg, Path, PathBuf};
use crate::raw::{self, At, Raw};
use extra::rjoin;
use fsops::{Entry, Job};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{atomic::Ordering, Mutex};
use std::time::{Duration, UNIX_EPOCH};
use std::{fs, io};

#[derive(Clone, PartialEq, Debug)]
pub enum Place {
    Dir(PathBuf),
    /// the archive, and the folder in it: "" or "folder/"
    Arc(PathBuf, String),
    /// a folder of a server
    Ftp(Arc<Link>, String),
}

/// What a tool's thread works with: the settings for servers and archives, the cancel button and the
/// line under the title.
pub struct Desk<'a> {
    pub kit: ftpcopy::Kit,
    pub conf: pack::Conf,
    /// how archives are written
    pub how: fsops::ZipOpt,
    /// the folders of servers listed so far, by server and path
    pub seen: HashMap<(String, String), Vec<ftp::Item>>,
    /// something changed on a server: the panels list it again
    pub sent: bool,
    pub stop: &'a tools::Stop,
    pub note: &'a Mutex<String>,
}

impl Desk<'_> {
    pub fn halted(&self) -> io::Result<()> {
        if self.stop.load(Ordering::Relaxed) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        Ok(())
    }

    /// What a server says about the file or folder `path`.
    fn item(&mut self, link: &Link, path: &str) -> io::Result<ftp::Item> {
        let (dir, name) = ftp::split_path(path);
        let key = (link.end.clone(), dir.to_string());
        if !self.seen.contains_key(&key) {
            let list = link.run(self.stop, |c| c.list(dir))?;
            self.seen.insert(key.clone(), list);
        }
        let found = self.seen[&key].iter().find(|i| i.name == name).cloned();
        found.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, path.to_string()))
    }

    /// A server is about to change: what it listed before no longer counts.
    fn fresh(&mut self) {
        self.seen.clear();
        self.sent = true;
    }

    /// Changes an archive, and the ones around it.
    fn change(&self, arc: &Path, c: &arcedit::Change) -> io::Result<()> {
        // a locked archive stays locked
        let how = fsops::ZipOpt { pass: pack::pass(arc).unwrap_or_default(), ..self.how.clone() };
        arcedit::change((arc, pack::Kind::Zip), &self.conf, c, &how, self.stop, self.note)?;
        arcwin::write_up((arc, true), &self.conf, &how, self.stop, self.note)
    }

    /// Runs a job to its end in this thread; its questions are all answered with yes.
    pub fn finish(&self, mut job: Job) -> io::Result<()> {
        loop {
            self.halted()?;
            let done = job.step(Duration::from_millis(100));
            extra::say(self.note, &job.current);
            if done {
                break;
            }
            if let Some(p) = job.ask.clone() {
                // only one thing is not for this run to decide: an encrypted file that would lie open
                let open = job.why == 8;
                job.answer(!open, false);
                if open {
                    job.errors.push(format!("{}: {}", p.display(), fsops::BARE));
                }
            }
        }
        match job.errors.is_empty() {
            true => Ok(()),
            false => Err(io::Error::other(job.errors.join("\n"))),
        }
    }
}

/// `rel` ('/' between the parts) below the folder `base`.
pub fn at(base: &Path, rel: &str) -> PathBuf {
    rel.split('/').fold(base.to_path_buf(), |p, c| p.at(c))
}

/// The archive a path leads into, and what it names in there ("a/b.txt", "" = the archive itself).
pub fn in_archive(p: &Path, kind: impl Fn(&str) -> bool) -> Option<(PathBuf, String)> {
    // with a separator at its end a file is none
    let p: PathBuf = p.components().collect();
    let arc = p.ancestors().find(|a| a.is_file())?;
    if !kind(&arc.file_name()?.to_string_lossy()) {
        return None;
    }
    let inner = p.strip_prefix(arc).ok()?.components().map(|c| c.as_os_str().text());
    Some((arc.into(), inner.collect::<Vec<_>>().join("/")))
}

/// The server as it stands in front of the paths on it.
fn address(end: &str) -> String {
    match end.starts_with("ftps://") {
        true => end.to_string(),
        false => format!("ftp://{end}"),
    }
}

/// Gives a file the time stamp of its original; one that cannot be set is no failure.
fn stamp(p: &Path, mtime: i64) {
    if let Ok(s) = u64::try_from(mtime) {
        let _ = fsops::set_mtime(p, UNIX_EPOCH + Duration::from_secs(s));
    }
}

impl Place {
    /// What the panel `i` shows.
    pub fn of(app: &App, i: usize) -> Place {
        let p = &app.panels[i];
        match (p.server(), &p.zip) {
            (Some((link, path)), _) => Place::Ftp(link, path),
            (_, Some((zip, pre))) => Place::Arc(zip.clone(), pre.clone()),
            _ => Place::Dir(p.dir.clone()),
        }
    }

    /// The place a typed path names: a folder, an archive or a folder in it, or a folder of a
    /// server that is connected ("ftp://host/folder"). None = there is no such place.
    pub fn parse(app: &App, text: &str) -> Option<Place> {
        let text = text.trim();
        // with two logins to one server the active panel's comes first
        for link in app.panels[app.active].link.clone().into_iter().chain(app.links()) {
            // "ftp://host2" is another server than "ftp://host"
            let Some(path) = text.strip_prefix(&address(&link.end)).filter(|p| p.is_empty() || p.starts_with('/'))
            else {
                continue;
            };
            let path = path.trim_end_matches('/');
            return Some(Place::Ftp(link, if path.is_empty() { "/".into() } else { path.into() }));
        }
        let p = &raw::path(text);
        if text.is_empty() || p.is_dir() {
            return (!text.is_empty()).then(|| Place::Dir(p.into()));
        }
        let (arc, inner) = in_archive(p, |n| app.pack_conf().kind(n).is_some())?;
        Some(Place::Arc(arc, if inner.is_empty() { inner } else { inner + "/" }))
    }

    /// The path as the fields of the tools show it.
    pub fn shown(app: &App, i: usize) -> String {
        match Place::of(app, i) {
            Place::Dir(d) => d.text(),
            _ => app.panels[i].shown(),
        }
    }

    /// The whole path of the file `rel` of this place, as `parse` reads it again.
    pub fn text(&self, rel: &str) -> String {
        match self {
            Place::Dir(d) => at(d, rel).text(),
            Place::Arc(zip, pre) => at(zip, &format!("{pre}{rel}")).text(),
            Place::Ftp(link, dir) => address(&link.end) + &rjoin(dir, rel),
        }
    }

    pub fn is_dir(&self) -> bool {
        matches!(self, Place::Dir(_))
    }

    /// Whether files can be put into this place and deleted in it.
    pub fn writable(&self, app: &App) -> bool {
        match self {
            Place::Arc(zip, _) => arcwin::writable(zip, &app.pack_conf()),
            _ => true,
        }
    }

    /// What lies directly in the folder `rel` of this place ("" = the place itself). `tree` keeps the list of an
    /// archive from one folder of the place to the next.
    pub fn list(&self, rel: &str, tree: &mut Option<fsops::ZipTree>, desk: &mut Desk) -> io::Result<Vec<Entry>> {
        desk.halted()?;
        let mut list = match self {
            Place::Dir(d) => return fsops::list_dir(&at(d, rel), true),
            Place::Arc(zip, pre) => {
                let tree = match tree {
                    Some(t) => t,
                    None => tree.insert(fsops::ZipTree::read(zip)?),
                };
                let end = if rel.is_empty() { "" } else { "/" };
                tree.list(&format!("{pre}{rel}{end}")).to_vec()
            }
            Place::Ftp(link, dir) => {
                let dir = if rel.is_empty() { dir.clone() } else { rjoin(dir, rel) };
                let mut items = link.run(desk.stop, |c| c.list(&dir))?;
                desk.seen.insert((link.end.clone(), dir), items.clone());
                // a link to a folder may lead back up
                items.retain(|i| !i.is_dir || i.link.is_none());
                ftplink::entries(&items)
            }
        };
        // a name from outside becomes a path of this computer: one like ".." leads nowhere good
        list.retain(|e| extra::ok_name(&e.name));
        Ok(list)
    }

    /// The folder of this computer the files `rels` can be read below: the place itself, or `tmp` once
    /// they were copied there, each to its whole path.
    // ponytail: all of them lie there at the same time; the drive with the temp folder needs the room
    pub fn local(&self, rels: &[&str], tmp: &Path, desk: &mut Desk) -> io::Result<PathBuf> {
        match self {
            Place::Dir(d) => return Ok(d.clone()),
            Place::Arc(zip, pre) => {
                let want: HashSet<PathBuf> = rels.iter().map(|r| at(tmp, r)).collect();
                let plan = fsops::Plan { paths: true, over: 1, ..Default::default() };
                let mut job = Job::unpack_plan("", zip, pre, None, tmp, plan)?;
                job.tasks.retain(|t| matches!(t, fsops::Task::Extract { dst, .. } if want.contains(dst)));
                desk.finish(job)?;
                if let Some(p) = want.iter().find(|p| !p.is_file()) {
                    // its name cannot be written on this drive
                    return Err(io::Error::other(format!("{}: {}", zip.display(), p.display())));
                }
            }
            Place::Ftp(link, dir) => {
                for rel in rels {
                    let (from, to) = (rjoin(dir, rel), at(tmp, rel));
                    let it = desk.item(link, &from)?;
                    let mut flow = desk.kit.clone().flow(desk.stop, desk.note);
                    flow.begin(it.size);
                    flow.down_file(link, &from, it, to)?;
                }
            }
        }
        Ok(tmp.to_path_buf())
    }

    /// The first bytes of the file `rel`, for the viewer.
    pub fn head(&self, rel: &str, desk: &mut Desk) -> io::Result<viewer::Src> {
        Ok(match self {
            Place::Dir(d) => viewer::Src::File(at(d, rel)),
            Place::Arc(zip, pre) => viewer::Src::Zip(zip.clone(), format!("{pre}{rel}")),
            Place::Ftp(link, dir) => {
                let (mut b, name) = (Vec::new(), rel.rsplit('/').next().unwrap_or(rel));
                link.run(desk.stop, |c| c.get(&rjoin(dir, rel), &mut b, Some(super::VIEW_MAX + 1)))?;
                let cut = b.len() as u64 > super::VIEW_MAX;
                b.truncate(super::VIEW_MAX as usize);
                viewer::Src::Mem(name.into(), b, cut)
            }
        })
    }

    /// Gives the file or folder `from` of this place the name `to`; nothing is replaced.
    pub fn rename(&self, from: &str, to: &str, desk: &mut Desk) -> io::Result<()> {
        let taken = || io::Error::new(io::ErrorKind::AlreadyExists, to.to_string());
        match self {
            Place::Dir(d) => {
                let (a, b) = (at(d, from), at(d, to));
                // another spelling of the same name is no clash
                if b.symlink_metadata().is_ok() && !same_file::is_same_file(&a, &b).unwrap_or(false) {
                    return Err(taken());
                }
                fs::rename(a, b)
            }
            Place::Ftp(link, dir) => {
                desk.fresh();
                let (from, to) = (rjoin(dir, from), rjoin(dir, to));
                match link.run(desk.stop, |c| Ok(c.exists(&to)? || c.rename(&from, &to).map(|_| false)?))? {
                    true => Err(taken()),
                    false => Ok(()),
                }
            }
            // the archive refuses a name that is taken
            Place::Arc(zip, pre) => {
                let rename = vec![(format!("{pre}{from}"), format!("{pre}{to}"))];
                desk.change(zip, &arcedit::Change { rename, ..Default::default() })
            }
        }
    }
}

/// One file or folder that is carried from place to place.
#[derive(Clone)]
pub struct Piece {
    /// '/' between the parts
    pub rel: String,
    pub dir: bool,
    pub mtime: i64,
}

/// Files that go from one place into another, and what is deleted there. Used when one of the two
/// is no plain folder; between folders a `Job` does it.
pub struct Haul {
    pub from: Place,
    pub to: Place,
    pub files: Vec<Piece>,
    pub del: Vec<Piece>,
    pub trash: bool,
    pub conf: fsops::JobConf,
}

/// Gives the hauls connections of their own, one for each they had, for work beside the window's. They are to be closed
/// after it.
pub fn apart(hauls: &mut [Haul]) -> Vec<Arc<Link>> {
    let mut own: Vec<(Arc<Link>, Arc<Link>)> = Vec::new();
    for p in hauls.iter_mut().flat_map(|h| [&mut h.from, &mut h.to]) {
        let Place::Ftp(link, _) = p else { continue };
        let new = match own.iter().find(|o| Arc::ptr_eq(&o.0, link)) {
            Some(o) => o.1.clone(),
            None => {
                own.push((link.clone(), link.second()));
                own[own.len() - 1].1.clone()
            }
        };
        *link = new;
    }
    own.into_iter().map(|o| o.1).collect()
}

impl Haul {
    /// Does the work; the errors, one for each file that did not get through.
    pub fn run(&self, desk: &mut Desk) -> Vec<String> {
        let mut errors = Vec::new();
        // an archive is read or written in one go; the files of a server come one after the other
        let batch = if matches!((&self.from, &self.to), (Place::Ftp(..), Place::Dir(_))) { 1 } else { usize::MAX };
        for files in self.files.chunks(batch) {
            if desk.halted().is_err() {
                return errors;
            }
            if let Err(e) = self.carry(files, desk, &mut errors) {
                errors.push(e.to_string());
            }
        }
        if desk.halted().is_ok() && !self.del.is_empty() {
            if let Err(e) = self.delete(desk) {
                errors.push(e.to_string());
            }
        }
        errors
    }

    fn carry(&self, files: &[Piece], desk: &mut Desk, errors: &mut Vec<String>) -> io::Result<()> {
        let tmp = crate::ftptemp::passing_dir(desk.conf.temp.as_deref())?;
        let names: Vec<&str> = files.iter().filter(|p| !p.dir).map(|p| p.rel.as_str()).collect();
        let root = self.from.local(&names, tmp.path(), desk)?;
        if !self.from.is_dir() {
            files.iter().filter(|p| !p.dir).for_each(|p| stamp(&at(&root, &p.rel), p.mtime));
        }
        match &self.to {
            Place::Dir(d) => {
                for p in files {
                    desk.halted()?;
                    let to = at(d, &p.rel);
                    extra::say(desk.note, to.display());
                    if let Err(e) = self.put(&at(&root, &p.rel), &to, p) {
                        errors.push(format!("{}: {e}", to.display()));
                    }
                }
                Ok(())
            }
            Place::Arc(zip, pre) => {
                let add = files.iter().map(|p| (at(&root, &p.rel), format!("{pre}{}", p.rel), p.dir)).collect();
                let clash = arcedit::Clash::Replace;
                desk.change(zip, &arcedit::Change { add, clash, ..Default::default() })
            }
            Place::Ftp(link, dir) => {
                desk.fresh();
                let mut flow = desk.kit.clone().flow(desk.stop, desk.note);
                // the folders first, each one above the next
                let mut dirs: BTreeSet<&str> = files.iter().filter(|p| p.dir).map(|p| p.rel.as_str()).collect();
                dirs.extend(files.iter().flat_map(|p| p.rel.match_indices('/').map(|(i, _)| &p.rel[..i])));
                for d in dirs {
                    let to = rjoin(dir, d);
                    let made = flow.make_dir(link, &to);
                    flow.each(&to, Some(link), made)?;
                }
                let up = files.iter().filter(|p| !p.dir).map(|p| (at(&root, &p.rel), rjoin(dir, &p.rel))).collect();
                let sent = flow.up(link, up);
                errors.append(&mut flow.errs);
                sent
            }
        }
    }

    /// Puts the file `src` at `to`: written beside it under another name first, so a broken copy never
    /// takes the place of the old file.
    fn put(&self, src: &Path, to: &Path, p: &Piece) -> io::Result<()> {
        if p.dir {
            return fs::create_dir_all(to);
        }
        let dir = to.parent().unwrap_or(to);
        fs::create_dir_all(dir)?;
        let tmp = tempfile::Builder::new().prefix(".twin-").tempfile_in(dir)?.into_temp_path();
        fs::copy(src, &tmp)?;
        if self.conf.verify && !fsops::same_bytes(src, &tmp)? {
            return Err(io::Error::other("the copy differs from the original"));
        }
        stamp(&tmp, p.mtime);
        tmp.persist(to).map_err(|e| e.error)
    }

    fn finish(&self, mut job: Job, desk: &Desk) -> io::Result<()> {
        job.conf = self.conf;
        desk.finish(job)
    }

    fn delete(&self, desk: &mut Desk) -> io::Result<()> {
        match &self.to {
            Place::Dir(d) => {
                let paths = self.del.iter().map(|p| at(d, &p.rel)).collect();
                self.finish(Job::delete("", paths, self.trash), desk)
            }
            Place::Arc(zip, pre) => {
                let remove = self.del.iter().map(|p| format!("{pre}{}", p.rel)).collect();
                desk.change(zip, &arcedit::Change { remove, ..Default::default() })
            }
            Place::Ftp(link, dir) => {
                let mut items = Vec::new();
                for p in &self.del {
                    let path = rjoin(dir, &p.rel);
                    let it = desk.item(link, &path)?;
                    items.push((path, it));
                }
                desk.fresh();
                let mut flow = desk.kit.clone().flow(desk.stop, desk.note);
                flow.gone(link, items)?;
                flow.end()
            }
        }
    }
}

impl App {
    /// The open window of type `T`, be it in front or behind a message.
    pub fn window<T: form::Tool>(&mut self) -> Option<&mut T> {
        if form::state::<T>(&mut self.dlg).is_some() {
            return form::state(&mut self.dlg);
        }
        self.x.back.iter_mut().rev().find_map(form::state)
    }

    /// Puts a window in front of the tool, which is back when it closes.
    pub fn over_tool(&mut self, d: Dlg) {
        match std::mem::replace(&mut self.dlg, d) {
            Dlg::None => {}
            old => self.x.back.push(old),
        }
    }

    /// Runs `f` in a thread of its own, and `then` with what it gave.
    pub fn at_desk<T: Send + 'static>(
        &mut self,
        title: &str,
        f: impl FnOnce(&mut Desk) -> T + Send + 'static,
        then: impl FnOnce(&mut App, T) + Send + 'static,
    ) {
        // what exists was asked about before the work began
        let (kit, conf, how) = (self.ftp_kit(1, ""), self.pack_conf(), self.arc_how());
        let shown = [0, 1].map(|i| self.panels[i].server());
        self.spawn(title, move |stop, note| {
            let mut desk = Desk { kit, conf, how, seen: HashMap::new(), sent: false, stop, note };
            let out = f(&mut desk);
            let fresh = desk.sent.then(|| shown.map(ftplink::listed));
            super::Out::Then(Box::new(move |app: &mut App| {
                if let Some(f) = fresh {
                    app.ftp_fresh(f);
                }
                then(app, out)
            }))
        });
    }

    /// One question for everything that exists at the target already, then `go`.
    pub fn ask_replace(&mut self, exist: Vec<String>, go: Box<dyn FnOnce(&mut App)>) {
        if exist.is_empty() {
            return go(self);
        }
        let de = self.de;
        let mut text = format!(
            "{}\n\n{}",
            tr(
                de,
                "Diese Namen gibt es am Ziel schon. Überschreiben?",
                "These names exist at the target already. Overwrite?"
            ),
            exist[..exist.len().min(12)].join("\n")
        );
        if exist.len() > 12 {
            text += "\n...";
        }
        // ponytail: one question for the whole transfer; files inside a folder that exists are replaced too
        self.dlg = Dlg::Confirm { title: tr(de, "Überschreiben", "Overwrite").into(), text, yes: Some(go) };
    }

    /// Runs `f` once every place in `places` can be read: archives of other formats are converted,
    /// locked ones ask for their password.
    pub fn with_places(&mut self, places: &[Place], f: impl FnOnce(&mut App) + Send + 'static) {
        match places.split_first() {
            None => f(self),
            Some((Place::Arc(zip, _), rest)) => {
                let rest = rest.to_vec();
                self.arc_then(zip.clone(), move |app: &mut App| app.with_places(&rest, f))
            }
            Some((_, rest)) => self.with_places(rest, f),
        }
    }
}
