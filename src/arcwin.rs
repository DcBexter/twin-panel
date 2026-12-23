//! Working inside archives: opening and editing files in them, archives in archives, renaming, new
//! folders, moving, and copying from one archive to another or to a server.
use super::{egui, extra, fsops, ftptemp, pack, tools, tr, watch, App, Dlg, Job, Out, Path, PathBuf};
use crate::arcedit::{self, Change, Clash};
use crate::fsops::ZipOpt;
use crate::raw::{At, Raw};
use std::cell::{Cell, RefCell};
use std::io;
use std::sync::Mutex;
use std::time::Instant;

/// A file of an archive that a program outside has open: its copy, where it came from, the copy's state
/// when it was last looked at, and when it was last the same as in the archive.
#[derive(Clone)]
struct Edit {
    local: PathBuf,
    arc: PathBuf,
    name: String,
    seen: extra::Stamp,
    safe: extra::Stamp,
}

thread_local! {
    static EDITS: RefCell<Vec<Edit>> = const { RefCell::new(Vec::new()) };
    static LOOK: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// An archive that lies in another one: its copy on the disk, the outer archive, the name in there, and
/// what it was known by there when the copy was made or written back.
struct Nest {
    copy: PathBuf,
    arc: PathBuf,
    name: String,
    mark: Option<(u32, u64)>,
}

static NEST: Mutex<Vec<Nest>> = Mutex::new(Vec::new());

/// The archive that `arc` came out of, and its name in there.
pub fn outer(arc: &Path) -> Option<(PathBuf, String)> {
    NEST.lock().ok()?.iter().find(|n| n.copy == arc).map(|n| (n.arc.clone(), n.name.clone()))
}

/// The copy of an inner archive that is still the same as in the outer one.
fn copy_of(arc: &Path, name: &str) -> Option<PathBuf> {
    let mark = fsops::entry_mark(arc, name);
    let all = NEST.lock().ok()?;
    all.iter().find(|n| n.arc == arc && n.name == name && n.mark == mark && n.copy.exists()).map(|n| n.copy.clone())
}

/// The end of a path as the path line shows it: the archive's name, with those around it.
pub fn shown(arc: &Path) -> String {
    match outer(arc) {
        Some((o, name)) => {
            let sep = std::path::MAIN_SEPARATOR.to_string();
            format!("{}{sep}{}", shown(&o), name.replace('/', &sep))
        }
        None => arc.file_name().unwrap_or_default().text(),
    }
}

/// True when the archive, and each one around it, can be written to.
pub fn writable(arc: &Path, conf: &pack::Conf) -> bool {
    arcedit::changes(arc, conf) && outer(arc).is_none_or(|(o, _)| writable(&o, conf))
}

/// After a change: makes the archive ready to be listed if a panel shows it (`seen`), and puts it back
/// into the one it came out of, and so on up.
pub fn write_up(
    (arc, seen): (&Path, bool),
    conf: &pack::Conf,
    how: &ZipOpt,
    stop: &tools::Stop,
    note: &Mutex<String>,
) -> io::Result<()> {
    if seen {
        // the change is done: what goes wrong here shows when the panel reads the archive
        let _ = pack::prepare(arc, conf, stop, note);
    }
    let mut at = arc.to_path_buf();
    while let Some((o, name)) = outer(&at) {
        let known = NEST.lock().ok().and_then(|v| v.iter().find(|n| n.copy == at).map(|n| n.mark));
        pack::prepare(&o, conf, stop, note)?;
        // two copies of one archive must not write over each other's changes
        if known != Some(fsops::entry_mark(&o, &name)) {
            return Err(io::Error::new(io::ErrorKind::ResourceBusy, shown(&at)));
        }
        let c = Change { add: vec![(at.clone(), name.clone(), false)], clash: Clash::Replace, ..Default::default() };
        // the outer archive's own password locks the entry
        let how = ZipOpt { prefix: String::new(), pass: String::new(), ..how.clone() };
        arcedit::change((&o, pack::Kind::Zip), conf, &c, &how, stop, note)?;
        pack::prepare(&o, conf, stop, note)?;
        let mark = fsops::entry_mark(&o, &name);
        if let Ok(mut v) = NEST.lock() {
            v.iter_mut().filter(|n| n.copy == at).for_each(|n| n.mark = mark);
        }
        at = o;
    }
    Ok(())
}

/// The end of the program: the copies nobody changed go, one that never got back into its archive stays.
pub fn cleanup() {
    for e in EDITS.with_borrow_mut(std::mem::take) {
        if let (true, Some(dir)) = (extra::stamp(&e.local) == e.safe, e.local.parent()) {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// A new folder in the temp folder for the copies of one edit.
fn edit_dir(conf: &pack::Conf) -> io::Result<PathBuf> {
    let at = conf.temp.clone().unwrap_or_else(std::env::temp_dir);
    std::fs::create_dir_all(&at)?;
    ftptemp::private_dir("twin-panel-edit-", Some(&at)).map(|d| d.keep())
}

/// What a change that failed says.
pub fn change_err(de: bool, arc: &Path, e: &io::Error) -> String {
    let text = match e.kind() {
        io::ErrorKind::AlreadyExists => tr(de, "Diesen Namen gibt es schon:", "This name exists already:"),
        io::ErrorKind::ResourceBusy => tr(
            de,
            "Das äußere Archiv wurde inzwischen auf anderem Weg geändert. Dorthin zurückgeschrieben wurde nichts:",
            "The outer archive was changed another way meanwhile. Nothing was written back to it:",
        ),
        io::ErrorKind::Unsupported => {
            tr(de, "Dieses Archiv kann nur gelesen werden:", "This archive can only be read:")
        }
        _ => tr(de, "Das Archiv blieb, wie es war:", "The archive was left as it was:"),
    };
    format!("{}\n{text}\n{e}", shown(arc))
}

impl App {
    /// How new files go into an archive, as the settings say.
    pub fn arc_how(&self) -> ZipOpt {
        ZipOpt {
            level: Some(self.opts.zip_level),
            names: match self.set.num("zip.unicode", 0, 6) {
                4 => 1,
                5 => 2,
                6 => 3,
                _ => 0,
            },
            newest: self.set.on("packer.archiv_datum_das"),
            old_crypt: self.set.on("zip.altverschl"),
            ..Default::default()
        }
    }

    /// True when one of the panels shows this archive.
    pub fn arc_seen(&self, arc: &Path) -> bool {
        self.panels.iter().any(|p| p.zip.as_ref().is_some_and(|z| z.0 == arc))
    }

    /// Says that the archive in front cannot be written to. False = it can.
    pub fn arc_closed(&mut self, arc: &Path) -> bool {
        if writable(arc, &self.pack_conf()) {
            return false;
        }
        let text = tr(
            self.de,
            "Dieses Archiv kann nur gelesen und entpackt werden. Ändern geht bei ZIP, TAR (auch gepackt) und 7z, wenn das Archiv eine ganze Datei ist und kein Programm.",
            "This archive can only be read and unpacked. ZIP, TAR (packed ones too) and 7z can be changed if the archive is one whole file and not a program.",
        );
        self.info("Archiv", format!("{}\n{text}", shown(arc)));
        true
    }

    /// Changes an archive beside the window's work; the cursor goes to `land`, then `done` runs.
    pub fn arc_change(
        &mut self,
        arc: PathBuf,
        c: Change,
        land: Option<String>,
        done: impl FnOnce(&mut App) + Send + 'static,
    ) {
        if self.arc_closed(&arc) {
            return;
        }
        let (de, conf, how) = (self.de, self.pack_conf(), self.arc_how());
        let seen = self.arc_seen(&arc);
        self.spawn(tr(de, "Archiv ändern", "Changing the archive"), move |stop, note| {
            let res = arcedit::change((&arc, pack::Kind::Zip), &conf, &c, &how, stop, note)
                .and_then(|()| write_up((&arc, seen), &conf, &how, stop, note));
            match res {
                Ok(()) => Out::Then(Box::new(move |app: &mut App| {
                    app.reload();
                    if let Some(l) = land {
                        app.panels[app.active].resort(Some(&l));
                    }
                    done(app)
                })),
                Err(e) if pack::wants_pass(&e) => {
                    super::arch::ask_pass(arc.clone(), "", Box::new(move |app| app.arc_change(arc, c, land, done)))
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => extra::fail(e),
                Err(e) => Out::Err(change_err(de, &arc, &e)),
            }
        });
    }

    /// Copies one file of an archive into a folder of its own in the temp folder, then `then` runs with it.
    fn arc_fetch(&mut self, arc: PathBuf, name: String, then: impl FnOnce(&mut App, PathBuf) + Send + 'static) {
        let (de, conf) = (self.de, self.pack_conf());
        self.spawn(tr(de, "Entpacken", "Unpack"), move |stop, note| {
            pack::say(note, &name);
            let got = edit_dir(&conf).and_then(|dir| {
                fsops::take_out(&arc, &name, &dir, stop).inspect_err(|_| {
                    let _ = std::fs::remove_dir_all(&dir);
                })
            });
            match got {
                Ok(local) => Out::Then(Box::new(move |app: &mut App| then(app, local))),
                Err(e) => extra::fail(e),
            }
        });
    }

    /// Enter on a file inside an archive: an archive opens in the panel, for others there is a choice.
    pub fn arc_open(&mut self, arc: PathBuf, pre: &str, name: &str) {
        let full = format!("{pre}{name}");
        if self.opts.zip_dirs && self.pack_conf().kind(name).is_some() {
            return self.arc_inner(arc, full);
        }
        let de = self.de;
        let options = [
            tr(de, "Öffnen", "Open"),
            tr(de, "Ganzes Archiv entpacken und öffnen", "Unpack the whole archive and open"),
            tr(de, "Ansehen", "View"),
        ];
        self.choose(name, options.map(String::from).to_vec(), move |app, n| match n {
            0 => app.arc_fetch(arc.clone(), full.clone(), move |app, local| app.arc_run(local, arc, full, false)),
            1 => app.arc_all(arc, full),
            _ => app.view(true),
        });
    }

    /// An archive inside an archive opens in the panel, by its copy.
    pub fn arc_inner(&mut self, arc: PathBuf, name: String) {
        let a = self.active;
        if let Some(copy) = copy_of(&arc, &name) {
            let dir = self.panels[a].dir.clone();
            return self.arc_then(copy.clone(), move |app| app.goto(a, dir, Some((copy, String::new())), None));
        }
        self.arc_fetch(arc.clone(), name.clone(), move |app, copy| {
            // the folder goes with the other copies in the end
            pack::temp_dir(copy.parent().unwrap_or(&copy));
            let mark = fsops::entry_mark(&arc, &name);
            if let Ok(mut n) = NEST.lock() {
                n.push(Nest { copy: copy.clone(), arc, name, mark });
            }
            let dir = app.panels[a].dir.clone();
            app.arc_then(copy.clone(), move |app: &mut App| app.goto(a, dir, Some((copy, String::new())), None));
        });
    }

    /// Starts the program for the copy of a file (or the editor), and watches it for changes.
    fn arc_run(&mut self, local: PathBuf, arc: PathBuf, name: String, edit: bool) {
        let now = extra::stamp(&local);
        EDITS.with_borrow_mut(|v| v.push(Edit { local: local.clone(), arc, name, seen: now, safe: now }));
        // the test rig starts no programs
        let started = match edit {
            _ if self.shot.is_some() => Ok(()),
            true => fsops::edit(&local, &self.opts.editor),
            false => ::open::that_detached(&local),
        };
        if let Err(e) = started {
            self.error(e);
        }
    }

    /// Unpacks all of an archive into the temp folder and opens one of its files there: for programs
    /// and pages that need what lies beside them.
    fn arc_all(&mut self, arc: PathBuf, name: String) {
        let title = tr(self.de, "Entpacken", "Unpack");
        let job = edit_dir(&self.pack_conf()).and_then(|dir| Ok((Job::unpack(title, &arc, "", None, &dir)?, dir)));
        match job {
            Ok((j, dir)) => {
                pack::temp_dir(&dir);
                self.job = Some(j);
                self.x.then = Some(Box::new(move |app: &mut App, _| {
                    let Some(rel) = fsops::safe_rel(&name) else { return };
                    app.arc_run(dir.join(rel), arc, name, false)
                }));
            }
            Err(e) => self.error(e),
        }
    }

    /// F4 inside an archive.
    pub fn arc_edit(&mut self, arc: PathBuf, name: String) {
        self.arc_fetch(arc.clone(), name.clone(), move |app, local| app.arc_run(local, arc, name, true));
    }

    /// Once a frame: a file of an archive that was changed outside goes back into it, after a question.
    pub fn arc_frame(&mut self, ctx: &egui::Context) {
        if EDITS.with_borrow(Vec::is_empty) {
            return;
        }
        ctx.request_repaint_after(watch::POLL);
        let now = Instant::now();
        if !matches!(self.dlg, Dlg::None) || self.busy.is_some() || self.job.is_some() {
            return;
        }
        if LOOK.get().is_some_and(|t| now < t) {
            return;
        }
        LOOK.set(Some(now + watch::POLL));
        let changed = EDITS.with_borrow_mut(|v| {
            v.retain(|e| e.local.exists());
            let e = v.iter_mut().find(|e| extra::stamp(&e.local) != e.seen)?;
            e.seen = extra::stamp(&e.local);
            Some(e.clone())
        });
        let Some(e) = changed else { return };
        let de = self.de;
        let title = tr(de, "Archiv", "Archive");
        if !writable(&e.arc, &self.pack_conf()) {
            let text = tr(
                de,
                "Die Datei wurde geändert, aber dieses Archiv kann nur gelesen werden. Die geänderte Datei liegt hier:",
                "The file was changed, but this archive can only be read. The changed file lies here:",
            );
            return self.info(title, format!("{text}\n{}", e.local.display()));
        }
        let ask = tr(
            de,
            "Die Datei wurde geändert. Ins Archiv zurückschreiben?",
            "The file was changed. Write it back to the archive?",
        );
        let text = format!("{ask}\n{}{}{}", shown(&e.arc), std::path::MAIN_SEPARATOR, e.name);
        let yes = move |app: &mut App| {
            let c = Change { add: vec![(e.local.clone(), e.name, false)], clash: Clash::Replace, ..Default::default() };
            app.arc_change(e.arc, c, None, move |_| {
                EDITS.with_borrow_mut(|v| v.iter_mut().filter(|x| x.local == e.local).for_each(|x| x.safe = e.seen))
            });
        };
        self.dlg = Dlg::Confirm { title: title.into(), text, yes: Some(Box::new(yes)) };
    }

    /// Shift+F6 inside an archive.
    pub fn arc_rename(&mut self, arc: PathBuf, pre: &str, old: &str, new: &str) {
        let Some(name) = pack::clean_name(new).filter(|n| !n.contains('/')) else {
            return self.error(tr(self.de, "Ungültiger Name", "Invalid name"));
        };
        // the branch view shows the folder in front of the name: the file stays in it
        let land = format!("{}{name}", &old[..old.len() - extra::leaf(old).len()]);
        let c = Change { rename: vec![(format!("{pre}{old}"), format!("{pre}{land}"))], ..Default::default() };
        self.arc_change(arc, c, Some(land), |_| {});
    }

    /// F7 or Shift+F4 inside an archive: asks for the name.
    pub fn arc_ask_new(&mut self, dir: bool) {
        let a = self.active;
        let Some((arc, _)) = self.panels[a].zip.clone() else { return };
        if self.arc_closed(&arc) {
            return;
        }
        let de = self.de;
        let title = if dir { tr(de, "Neuer Ordner", "New folder") } else { tr(de, "Neue Datei", "New file") };
        let text = self.panels[a].cur().filter(|e| e.name != ".." && !dir);
        let text = text.map(|e| extra::leaf(&e.name).to_string()).unwrap_or_default();
        let label = tr(de, "Name im Archiv:", "Name in the archive:");
        self.input(super::Ask::ArcNew(dir), title, label.into(), text);
    }

    /// The name for a new folder or file in the archive was typed.
    pub fn arc_new(&mut self, dir: bool, text: &str) {
        let Some((arc, pre)) = self.panels[self.active].zip.clone() else { return };
        let Some(name) = pack::clean_name(text) else {
            return self.error(tr(self.de, "Ungültiger Name", "Invalid name"));
        };
        let land = name.split('/').next().map(String::from);
        let full = format!("{pre}{name}");
        if dir {
            return self.arc_change(arc, Change { dirs: vec![full], ..Default::default() }, land, |_| {});
        }
        // an empty file goes in, then the editor opens it
        let made = edit_dir(&self.pack_conf()).and_then(|d| {
            let p = d.join("new");
            std::fs::File::create(&p).map(|_| p)
        });
        match made {
            Ok(p) => {
                let c = Change { add: vec![(p.clone(), full.clone(), false)], ..Default::default() };
                let to = arc.clone();
                self.arc_change(arc, c, land, move |app| app.arc_edit(to, full));
                if let Some(d) = p.parent() {
                    pack::temp_dir(d);
                }
            }
            Err(e) => self.error(e),
        }
    }

    /// Shift+F7 towards an archive: a new folder in it.
    pub fn arc_folder(&mut self, arc: PathBuf, pre: &str, name: &str) {
        match pack::clean_name(name) {
            Some(n) => {
                self.arc_change(arc, Change { dirs: vec![format!("{pre}{n}")], ..Default::default() }, None, |_| {})
            }
            None => self.error(tr(self.de, "Ungültiger Name", "Invalid name")),
        }
    }

    /// Removes entries from an archive; F8, and the end of a move out of it.
    pub fn arc_remove(&mut self, arc: PathBuf, pre: &str, names: &[String]) {
        let remove = names.iter().map(|n| format!("{pre}{}", n.replace('\\', "/"))).collect();
        self.arc_change(arc, Change { remove, ..Default::default() }, None, |_| {});
    }

    /// The end of a move out of an archive. Changed since the names were read, it keeps them: they may be newer now.
    pub fn arc_leave(&mut self, (arc, pre, names, was): (PathBuf, String, Vec<String>, extra::Stamp)) {
        if extra::stamp(&arc) == was {
            return self.arc_remove(arc, &pre, &names);
        }
        let text = tr(
            self.de,
            "Das Archiv wurde inzwischen geändert. Darin bleibt alles, wie es ist.",
            "The archive was changed meanwhile. All of it stays as it is.",
        );
        self.front(Dlg::Info { title: tr(self.de, "Archiv", "Archive").into(), text: text.into() });
    }

    /// Copies the marked names of the archive in front into the temp folder; then `then` runs with that folder.
    pub fn arc_carry(&mut self, names: &[String], then: impl FnOnce(&mut App, PathBuf) + 'static) {
        let Some((arc, pre)) = self.panels[self.active].zip.clone() else { return };
        let title = tr(self.de, "Entpacken", "Unpack");
        let job =
            edit_dir(&self.pack_conf()).and_then(|dir| Ok((Job::unpack(title, &arc, &pre, Some(names), &dir)?, dir)));
        match job {
            Ok((j, dir)) => {
                pack::temp_dir(&dir);
                self.job = Some(j);
                self.x.then = Some(Box::new(move |app: &mut App, whole| {
                    // half of it is no use for what comes next
                    match whole {
                        true => then(app, dir),
                        false => app.arc_half(),
                    }
                }));
            }
            Err(e) => self.error(e),
        }
    }

    /// Ctrl+V inside an archive: the files of the clipboard go in, and leave their place if they were cut.
    pub fn arc_paste(&mut self, (arc, prefix): (PathBuf, String), srcs: Vec<PathBuf>, mv: bool) {
        let conf = self.pack_conf();
        // the archive cannot go into itself, least of all to be deleted afterwards
        if self.arc_closed(&arc) || srcs.iter().any(|s| arc.starts_with(s)) {
            return;
        }
        let kind = conf.kind_at(&arc).unwrap_or(pack::Kind::Zip);
        let how = ZipOpt { prefix, ..self.arc_how() };
        self.x.packq = vec![pack::Req {
            kind,
            arc,
            srcs,
            paths: true,
            recurse: true,
            nobase: false,
            how,
            clash: Clash::Ask,
            volume: 0,
            sfx: false,
            mv,
            more: vec![],
        }];
        self.x.pack_names = None;
        self.pack_next();
    }

    /// Not all came out of an archive: what was to follow does not happen.
    pub fn arc_half(&mut self) {
        let text = tr(
            self.de,
            "Nicht alles wurde entpackt. Im Archiv bleibt alles, wie es war.",
            "Not everything was unpacked. All of it stays in the archive.",
        );
        self.front(Dlg::Info { title: tr(self.de, "Archiv", "Archive").into(), text: text.into() });
    }

    /// F6 when both panels show the same archive: the names move inside it. False = they do not.
    pub fn arc_shift(&mut self, names: &[String]) -> bool {
        let (Some((arc, pre)), Some((to, into))) = (&self.panels[self.active].zip, &self.panels[1 - self.active].zip)
        else {
            return false;
        };
        if arc != to {
            return false;
        }
        let pairs: Vec<(String, String)> = names
            .iter()
            .map(|n| (format!("{pre}{n}"), format!("{into}{}", extra::leaf(n))))
            .filter(|p| p.0 != p.1)
            .collect();
        if pairs.iter().any(|p| into.starts_with(&format!("{}/", p.0))) {
            self.error(tr(self.de, "Ein Ordner kann nicht in sich selbst.", "A folder cannot go into itself."));
        } else if !pairs.is_empty() {
            let arc = arc.clone();
            self.arc_change(arc, Change { rename: pairs, ..Default::default() }, None, |_| {});
        }
        true
    }

    /// Ctrl+PageDown: into the file under the cursor when it is an archive by its content, whatever its name.
    pub fn arc_enter(&mut self) {
        let a = self.active;
        let p = &self.panels[a];
        let Some(e) = p.cur().filter(|e| !e.is_dir && p.remote.is_none()).cloned() else {
            return self.todo.push(super::Cmd::Open);
        };
        let dir = p.dir.clone();
        if let Some((arc, pre)) = p.zip.clone() {
            return self.arc_inner(arc, format!("{pre}{}", e.name));
        }
        let arc = dir.at(&e.name);
        if self.pack_conf().kind_at(&arc).is_some() {
            self.arc_then(arc.clone(), move |app: &mut App| app.goto(a, dir, Some((arc, String::new())), None))
        } else {
            self.info(tr(self.de, "Archiv", "Archive"), tr(self.de, "Das ist kein Archiv.", "This is not an archive."))
        }
    }
}

#[cfg(test)]
/// The copies that are watched, for the tests to play the editor.
pub fn edited() -> Vec<PathBuf> {
    EDITS.with_borrow(|v| v.iter().map(|e| e.local.clone()).collect())
}
