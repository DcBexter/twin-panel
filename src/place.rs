//! Where the tool windows find files: in a folder, inside an archive or on the FTP server. A tool
//! lists a place, takes files out of it into a folder of its own, and carries files between two places.
use super::{arch, extra, form, fsops, ftp, pack, tools, viewer, App, Dlg, Path, PathBuf};
use extra::rjoin;
use fsops::{Entry, Job};
use std::collections::HashSet;
use std::sync::{atomic::Ordering, Mutex};
use std::time::{Duration, UNIX_EPOCH};
use std::{fs, io};

#[derive(Clone, PartialEq, Debug)]
pub enum Place {
    Dir(PathBuf),
    /// the archive, and the folder in it: "" or "folder/"
    Arc(PathBuf, String),
    /// a folder of the server the program is connected to
    Ftp(String),
}

/// What a tool's thread works with: the connection to the server (when there is one), the cancel
/// button and the line under the title.
pub struct Desk<'a> {
    pub conn: &'a mut Option<ftp::Ftp>,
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

    fn server(&mut self) -> io::Result<&mut ftp::Ftp> {
        self.conn.as_mut().ok_or_else(|| io::Error::other("FTP: not connected"))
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
            if job.ask.is_some() {
                job.answer(true, false);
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
    rel.split('/').fold(base.to_path_buf(), |p, c| p.join(c))
}

/// The archive a path leads into, and what it names in there ("a/b.txt", "" = the archive itself).
pub fn in_archive(p: &Path, kind: impl Fn(&str) -> bool) -> Option<(PathBuf, String)> {
    // with a separator at its end a file is none
    let text = p.to_string_lossy();
    let p = Path::new(text.trim_end_matches(std::path::is_separator));
    let arc = p.ancestors().find(|a| a.is_file())?;
    if !kind(&arc.file_name()?.to_string_lossy()) {
        return None;
    }
    let inner = p.strip_prefix(arc).ok()?.components().map(|c| c.as_os_str().to_string_lossy().into_owned());
    Some((arc.into(), inner.collect::<Vec<_>>().join("/")))
}

/// The server as it stands in front of the paths on it.
fn address(c: &ftp::Ftp) -> String {
    let host = c.endpoint();
    if host.starts_with("ftps://") {
        host
    } else {
        format!("ftp://{host}")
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
        match (&p.remote, &p.zip) {
            (Some((_, path)), _) => Place::Ftp(path.clone()),
            (_, Some((zip, pre))) => Place::Arc(zip.clone(), pre.clone()),
            _ => Place::Dir(p.dir.clone()),
        }
    }

    /// The place a typed path names: a folder, an archive or a folder in it, or a folder of the
    /// server that is connected ("ftp://host/folder"). None = there is no such place.
    pub fn parse(app: &App, text: &str) -> Option<Place> {
        let text = text.trim();
        if let Some(c) = &app.ftp {
            let host = address(c);
            if let Some(path) = text.strip_prefix(&host) {
                return match path.trim_end_matches('/') {
                    "" => Some(Place::Ftp("/".into())),
                    p => p.starts_with('/').then(|| Place::Ftp(p.into())),
                };
            }
        }
        let p = Path::new(text);
        if text.is_empty() || p.is_dir() {
            return (!text.is_empty()).then(|| Place::Dir(p.into()));
        }
        let (arc, inner) = in_archive(p, |n| app.pack_conf().kind(n).is_some())?;
        Some(Place::Arc(arc, if inner.is_empty() { inner } else { inner + "/" }))
    }

    /// The path as the fields of the tools show it.
    pub fn shown(app: &App, i: usize) -> String {
        match Place::of(app, i) {
            Place::Dir(d) => d.display().to_string(),
            _ => app.panels[i].shown(),
        }
    }

    /// The whole path of the file `rel` of this place, as `parse` reads it again.
    pub fn text(&self, app: &App, rel: &str) -> String {
        match self {
            Place::Dir(d) => at(d, rel).display().to_string(),
            Place::Arc(zip, pre) => at(zip, &format!("{pre}{rel}")).display().to_string(),
            Place::Ftp(dir) => app.ftp.as_ref().map(address).unwrap_or_default() + &rjoin(dir, rel),
        }
    }

    pub fn is_dir(&self) -> bool {
        matches!(self, Place::Dir(_))
    }

    /// Whether files can be put into this place and deleted in it.
    pub fn writable(&self, app: &App) -> bool {
        match self {
            Place::Arc(zip, _) => arch::adds(zip, &app.pack_conf()),
            _ => true,
        }
    }

    /// What lies directly in the folder `rel` of this place ("" = the place itself).
    pub fn list(&self, rel: &str, desk: &mut Desk) -> io::Result<Vec<Entry>> {
        desk.halted()?;
        let mut list = match self {
            Place::Dir(d) => return fsops::list_dir(&at(d, rel), true),
            Place::Arc(zip, pre) if rel.is_empty() => fsops::list_zip(zip, pre)?,
            Place::Arc(zip, pre) => fsops::list_zip(zip, &format!("{pre}{rel}/"))?,
            Place::Ftp(dir) if rel.is_empty() => extra::remote_list(desk.server()?, dir)?,
            Place::Ftp(dir) => extra::remote_list(desk.server()?, &rjoin(dir, rel))?,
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
            Place::Ftp(dir) => {
                for rel in rels {
                    let to = at(tmp, rel);
                    fs::create_dir_all(to.parent().unwrap_or(tmp))?;
                    let (stop, note) = (desk.stop, desk.note);
                    extra::download(desk.server()?, &rjoin(dir, rel), false, &to, stop, note, 0)?;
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
            Place::Ftp(dir) => {
                let (mut b, name) = (Vec::new(), rel.rsplit('/').next().unwrap_or(rel));
                desk.server()?.get(&rjoin(dir, rel), &mut b, Some(super::VIEW_MAX + 1))?;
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
            Place::Ftp(dir) => {
                let c = desk.server()?;
                let (up, name) = to.rsplit_once('/').unwrap_or(("", to));
                c.forget();
                if c.list(&rjoin(dir, up))?.iter().any(|i| i.name == name) {
                    return Err(taken());
                }
                c.rename(&rjoin(dir, from), &rjoin(dir, to))
            }
            Place::Arc(..) => Err(io::ErrorKind::Unsupported.into()),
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
    pub temp: Option<PathBuf>,
}

impl Haul {
    /// Does the work; the errors, one for each file that did not get through.
    pub fn run(&self, desk: &mut Desk) -> Vec<String> {
        let mut errors = Vec::new();
        // an archive is read or written in one go; the files of a server come one after the other
        let batch = if matches!((&self.from, &self.to), (Place::Ftp(_), Place::Dir(_))) { 1 } else { usize::MAX };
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
        let mut b = tempfile::Builder::new();
        b.prefix("twin-panel-");
        let tmp = self.temp.as_ref().map_or_else(|| b.tempdir(), |t| b.tempdir_in(t))?;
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
                let items = files.iter().map(|p| (at(&root, &p.rel), p.rel.clone(), p.dir)).collect();
                let opt = fsops::ZipOpt {
                    prefix: pre.clone(),
                    // a locked archive stays locked
                    pass: pack::pass(zip).unwrap_or_default(),
                    temp: self.temp.clone(),
                    ..Default::default()
                };
                self.finish(Job::pack_with("", items, zip, opt)?, desk)
            }
            Place::Ftp(dir) => {
                self.upload(files, &root, dir, desk, errors);
                Ok(())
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

    fn upload(&self, files: &[Piece], root: &Path, dir: &str, desk: &mut Desk, errors: &mut Vec<String>) {
        let mut made = HashSet::new();
        let (stop, note) = (desk.stop, desk.note);
        for p in files {
            if desk.halted().is_err() {
                return;
            }
            let to = rjoin(dir, &p.rel);
            let res = desk.server().and_then(|c| {
                for (i, _) in p.rel.match_indices('/').filter(|(i, _)| made.insert(p.rel[..*i].to_string())) {
                    // it may exist already; a real failure shows at the file
                    let _ = c.mkdir(&rjoin(dir, &p.rel[..i]));
                }
                if p.dir {
                    return c.mkdir(&to);
                }
                extra::upload(c, &at(root, &p.rel), &to, stop, note)?;
                c.touch(&to, p.mtime);
                Ok(())
            });
            if let Err(e) = res {
                errors.push(format!("{to}: {e}"));
            }
        }
    }

    fn delete(&self, desk: &mut Desk) -> io::Result<()> {
        match &self.to {
            Place::Dir(d) => {
                let paths = self.del.iter().map(|p| at(d, &p.rel)).collect();
                self.finish(Job::delete("", paths, self.trash), desk)
            }
            Place::Arc(zip, pre) => {
                let names: Vec<String> = self.del.iter().map(|p| format!("{pre}{}", p.rel)).collect();
                self.finish(Job::zip_delete("", zip, &names, self.temp.clone())?, desk)
            }
            Place::Ftp(dir) => {
                let (stop, note) = (desk.stop, desk.note);
                let c = desk.server()?;
                self.del.iter().try_for_each(|p| extra::rdelete(c, &rjoin(dir, &p.rel), p.dir, stop, note, 0))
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

    /// Runs `f` in a thread of its own - with the connection to the server when `ftp` says that it
    /// needs it - and `then` with what it gave.
    pub fn at_desk<T: Send + 'static>(
        &mut self,
        title: &str,
        ftp: bool,
        f: impl FnOnce(&mut Desk) -> T + Send + 'static,
        then: impl FnOnce(&mut App, T) + Send + 'static,
    ) {
        let mut conn = if ftp { self.ftp.take() } else { None };
        self.spawn(title, move |stop, note| {
            let out = f(&mut Desk { conn: &mut conn, stop, note });
            // an error may have been the end of the connection
            let conn = conn.and_then(|mut c| c.pwd().is_ok().then_some(c));
            super::Out::Then(Box::new(move |app: &mut App| {
                if ftp {
                    app.ftp = conn;
                }
                then(app, out)
            }))
        });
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
