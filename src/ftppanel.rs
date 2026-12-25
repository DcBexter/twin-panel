//! What the panels do with a server: showing its folders, copying from and to it, changing things on it, and the
//! FTP commands of the menus. All talk with the server happens in threads.
use super::{
    address, cmds, copydlg, egui, fsops, ftp, ftpcopy, ftplink, ftptemp, mech, names, oplog, tools, tr, watch, work,
    App, Arc, Ask, Cmd, Dlg, Duration, Entry, Instant, Mutex, Out, PathBuf, VIEW_MAX,
};
use crate::raw::At;
use ftp::{split_path, Item};
use ftpcopy::{cancelled, Flow, Kit};
use ftplink::Link;
use names::{ok_name, rjoin};
use std::io;
use std::sync::{atomic::Ordering::Relaxed, mpsc};
use work::say;

/// Files, folders, bytes and the listing errors of `items` in the folder `path` of the server.
fn held(
    link: &Link,
    path: &str,
    items: Vec<Item>,
    stop: &tools::Stop,
    note: &Mutex<String>,
) -> io::Result<(usize, usize, u64, Vec<String>)> {
    let (mut files, mut dirs, mut bytes, mut errs) = (0, 0, 0, vec![]);
    for top in items {
        let mut all = vec![];
        if top.is_dir {
            let (v, e) = ftpcopy::tree(link, &rjoin(path, &top.name), stop, note)?;
            all = v;
            errs.extend(e);
        }
        for it in all.iter().map(|x| &x.1).chain([&top]) {
            match it.is_dir {
                true => dirs += 1,
                false => (files, bytes) = (files + 1, bytes + it.size),
            }
        }
    }
    Ok((files, dirs, bytes, errs))
}

/// The server and the folder an address names: "ftp://host:port/a" -> ("host:port", "/a"). None = no such address.
pub fn server_address(t: &str) -> Option<(String, String)> {
    let at = |n: usize| t.get(..n).map(str::to_ascii_lowercase);
    let (scheme, rest) = match (at(6).as_deref(), at(7).as_deref()) {
        (Some("ftp://"), _) => ("", &t[6..]),
        (_, Some("ftps://")) => ("ftps://", &t[7..]),
        _ => return None,
    };
    let (host, path) = match rest.split_once('/') {
        Some((h, p)) => (h, format!("/{p}")),
        None => (rest, "/".to_string()),
    };
    Some((format!("{scheme}{host}"), path))
}

/// Where things named `path` on a server go: into that folder, or - one thing, and there is no such folder - to that name.
fn landing(link: &Link, stop: &tools::Stop, path: &str, one: bool) -> io::Result<(String, bool)> {
    let into = !one || path.ends_with('/') || link.run(stop, |c| Ok(c.cwd(path).is_ok()))?;
    Ok((path.to_string(), into))
}

fn verb(de: bool, mv: bool) -> &'static str {
    if mv {
        tr(de, "Bewegen", "Move")
    } else {
        tr(de, "Kopieren", "Copy")
    }
}

impl App {
    /// The FTP commands: 0 hidden files on/off, 1 stop what runs, 2 take a download up again, 3 transfer mode,
    /// 4 add to the download list, 5 the download list, 6 rights, 7 a command to the server, 8 download by address
    pub fn ftp_cmd(&mut self, k: u8) {
        match k {
            0 => self.ftp_toggle_hidden(),
            1 => self.ftp_stop(),
            2 => self.ftp_resume(),
            3 => self.ftp_transfer_mode(),
            4 => self.ftp_add_to_list(),
            5 => self.get_list_window(),
            8 => self.get_window(""),
            6 => self.ftp_chmod_ask(),
            _ => self.ftp_raw_ask(),
        }
    }

    // ----- moving about -----

    /// Shows the folder `path` of the server in panel `i`.
    fn goto_remote(&mut self, i: usize, path: &str, focus: Option<&str>) {
        if let Some((link, _)) = self.panels[i].server() {
            self.ftp_show(i, link, path, focus.map(String::from));
        }
    }

    fn remote_up(&mut self, i: usize, path: &str) {
        let (up, name) = split_path(path);
        if !name.is_empty() {
            self.goto_remote(i, up, Some(name));
        }
    }

    /// Commands while the active panel shows the server. True = done here.
    pub fn run_remote(&mut self, c: Cmd) -> bool {
        let (a, de) = (self.active, self.de);
        let Some((link, path)) = self.panels[a].server() else {
            return false;
        };
        let cur = self.panels[a].cur().cloned();
        let file = cur.clone().filter(|e| !e.is_dir);
        let any = !self.panels[a].targets().is_empty();
        match c {
            Cmd::Open => self.open_remote(a, &path, cur),
            Cmd::Parent => self.remote_up(a, &path),
            Cmd::Root => self.goto_remote(a, "/", None),
            Cmd::View | Cmd::ViewCur | Cmd::ViewExt => {
                if let Some(e) = file {
                    self.view_remote(link, &path, e);
                }
            }
            Cmd::Copy => copydlg::open_copy(self, copydlg::Kind::Copy),
            // to this computer it is the move window; without one beside it, a move on the server
            Cmd::Move if any && self.panels[1 - a].remote.is_none() && self.panels[1 - a].zip.is_none() => {
                copydlg::open_copy(self, copydlg::Kind::Move)
            }
            Cmd::Move if any => self.ftp_move_ask(a, &link, &path),
            Cmd::Edit => {
                let it = file.and_then(|e| self.panels[a].listed.iter().find(|i| i.name == e.name).cloned());
                if let Some(it) = it {
                    self.ftp_edit(link, &path, it);
                }
            }
            Cmd::MkDir => self.input(
                Ask::FtpMkDir,
                tr(de, "Neuer Ordner", "New folder"),
                tr(de, "Neues Verzeichnis auf dem Server erstellen:", "Create new directory on the server:").into(),
                String::new(),
            ),
            Cmd::Delete | Cmd::DeleteHard if any => self.delete_remote(a, link, &path),
            Cmd::Rename => {
                if let [one] = self.panels[a].targets().as_slice() {
                    self.rename = Some((one.clone(), true));
                }
            }
            Cmd::Attr => self.ftp_chmod_ask(),
            Cmd::Props => self.ftp_props(a, &path),
            Cmd::CalcSpace if any => self.ftp_space(a, link, path),
            Cmd::Move | Cmd::Delete | Cmd::DeleteHard | Cmd::CalcSpace => {}
            Cmd::Sync | Cmd::Diff => return false,
            c if same_on_a_server(c) => return false,
            _ => {
                let text = tr(de, "Das geht auf einem FTP-Server nicht.", "This does not work on an FTP server.");
                self.info("FTP", text);
            }
        }
        true
    }

    /// Enters a folder of the server, goes up on "..", or views a file.
    fn open_remote(&mut self, a: usize, path: &str, cur: Option<Entry>) {
        match cur {
            Some(e) if e.name == ".." => self.remote_up(a, path),
            Some(e) if e.is_dir => self.goto_remote(a, &rjoin(path, &e.name), None),
            Some(_) => self.todo.push(Cmd::View),
            None => {}
        }
    }

    /// Views a file of the server (at most VIEW_MAX of it).
    fn view_remote(&mut self, link: Arc<Link>, path: &str, e: Entry) {
        let from = rjoin(path, &e.name);
        let kit = self.ftp_kit(0, "");
        self.ftp_spawn_reading(&format!("FTP: {from}"), move |stop, note| {
            let mut flow = kit.flow(stop, note);
            flow.begin(e.size.min(VIEW_MAX));
            let mut buf = Vec::new();
            let got = link.run(stop, |c| c.get(&from, &mut flow.meter(&mut buf, &from), Some(VIEW_MAX)));
            match got {
                Ok(n) => Out::Then(Box::new(move |app| app.view_mem(e.name, buf, n >= VIEW_MAX))),
                Err(_) if stop.load(Relaxed) => work::fail(cancelled()),
                Err(err) => Out::Err(err.to_string()),
            }
        });
    }

    fn ftp_props(&mut self, a: usize, path: &str) {
        let Some(e) = self.panels[a].cur() else { return };
        let Some(it) = self.panels[a].listed.iter().find(|i| i.name == e.name) else { return };
        let mut lines = vec![rjoin(path, &it.name), format!("{} Bytes", mech::thousands(it.size, &self.opts.fmt))];
        lines.push(it.date.clone());
        lines.extend(it.mode.map(|m| format!("{} ({m:o})", ftplink::rights(it))));
        lines.extend(it.link.as_ref().map(|l| format!("-> {l}")));
        self.info(tr(self.de, "Eigenschaften", "Properties"), lines.join("\n"));
    }

    /// Counts what the marked files and folders of the server hold.
    fn ftp_space(&mut self, a: usize, link: Arc<Link>, path: String) {
        let (de, fmt) = (self.de, self.opts.fmt);
        let items = self.panels[a].picked();
        let title = tr(de, "Speicherbedarf", "Occupied space");
        self.ftp_spawn_reading(title, move |stop, note| {
            let (files, dirs, bytes, mut errs) = match held(&link, &path, items, stop, note) {
                Ok(h) => h,
                Err(e) => return work::fail(e),
            };
            errs.truncate(5);
            let text = format!(
                "{files} {}, {dirs} {}\n{} Bytes ({})\n{}",
                tr(de, "Datei(en)", "file(s)"),
                tr(de, "Verzeichnis(se)", "folder(s)"),
                mech::thousands(bytes, &fmt),
                mech::size_k(bytes, &fmt),
                errs.join("\n")
            );
            Out::Msg(title.into(), text.trim_end().into(), false)
        });
    }

    // ----- copying -----

    /// Copies between this computer and servers: behind the wait window or - when the page "FTP" says so - beside
    /// the window's work, over connections of its own.
    pub fn ftp_transfer(
        &mut self,
        title: &str,
        kit: Kit,
        links: Vec<Arc<Link>>,
        f: impl FnOnce(&mut Flow, &[Arc<Link>]) -> io::Result<()> + Send + 'static,
    ) {
        let work = move |links: &[Arc<Link>], stop: &tools::Stop, note: &Mutex<String>| {
            let mut flow = kit.flow(stop, note);
            f(&mut flow, links)?;
            flow.end()
        };
        if !self.set.on("ftp.alle_transfers_im") {
            return self.ftp_work(title, move |stop, note| work(&links, stop, note), |_| {});
        }
        self.ftp_beside(title, move |stop, note| {
            let own: Vec<Arc<Link>> = links.iter().map(|l| l.second()).collect();
            let res = work(&own, stop, note);
            own.into_iter().for_each(Link::close);
            match res {
                // stopped on request: nothing to report
                Err(e) if !stop.load(Relaxed) => Out::Err(e.to_string()),
                _ => Out::Msg(String::new(), String::new(), true),
            }
        });
    }

    /// F5 or F6 (`mv`) from or to a server, with the choices of the copy window. False = no server takes part, the
    /// normal copy goes on.
    pub fn ftp_copy(&mut self, t: &str, over: usize, only: &str, mv: bool) -> bool {
        let (a, de) = (self.active, self.de);
        let from = self.panels[a].server();
        let to = server_address(t);
        if from.is_none() && to.is_none() {
            return false;
        }
        if mv && self.moved_there(t, from.as_ref().map(|f| f.0.end.as_str()), to.as_ref().map(|t| t.0.as_str())) {
            return true;
        }
        let mut kit = self.ftp_kit(over, only);
        kit.mv = mv;
        let Some((end, path)) = to else {
            let Some((link, dir)) = from else { return false };
            self.ftp_download(link, &dir, t, kit);
            return true;
        };
        let Some(target) = self.link_to(&end) else {
            self.error(format!("{} {end}", tr(de, "Keine Verbindung zu", "Not connected to")));
            return true;
        };
        match from {
            Some((link, dir)) => self.ftp_across(link, &dir, target, path, kit),
            None => {
                let p = &self.panels[a];
                let (dir, names) = (p.dir.clone(), p.targets());
                if p.zip.is_some() {
                    let all = names.clone();
                    self.arc_carry(&names, move |app, tmp| app.ftp_upload(target, path, tmp, all, kit));
                    return true;
                }
                self.ftp_upload(target, path, dir, names, kit);
            }
        }
        true
    }

    /// The moves that no copy can do: on one server it is a new name, and what stays a copy only is refused.
    /// True = nothing is left to do.
    fn moved_there(&mut self, t: &str, from: Option<&str>, to: Option<&str>) -> bool {
        let a = self.active;
        let same = from.zip(to).is_some_and(|(f, t)| f.eq_ignore_ascii_case(t));
        // a name alone is one for the server's folder: there is no folder here it could be meant for
        if from.is_some() && (same || (to.is_none() && ok_name(t))) {
            self.ftp_move(a, t);
            return true;
        }
        let only_copy = (from.is_some() && to.is_some()) || self.panels[a].zip.is_some();
        if only_copy {
            let text = tr(
                self.de,
                "Zwischen zwei Servern und aus einem Archiv auf einen Server geht nur Kopieren (F5).",
                "Between two servers and from an archive to a server, only copying (F5) works.",
            );
            self.info("FTP", text);
        }
        only_copy
    }

    /// Copies what is marked on the server to `t` on this computer.
    fn ftp_download(&mut self, link: Arc<Link>, from: &str, t: &str, kit: Kit) {
        let p = &self.panels[self.active];
        let (picked, dst) = (p.picked(), p.dir.at(t)); // an absolute path replaces the folder
        let into = picked.len() > 1 || t.is_empty() || t.ends_with(['/', '\\']) || dst.is_dir();
        let place = |it: &Item| if into { dst.join(&it.name) } else { dst.clone() };
        let items = picked.into_iter().map(|it| (rjoin(from, &it.name), it.clone(), place(&it))).collect();
        self.ftp_transfer(verb(self.de, kit.mv), kit, vec![link], move |f, l| f.down(&l[0], items));
    }

    /// Copies `names` in the folder `dir` of this computer to `path` on the server.
    fn ftp_upload(&mut self, link: Arc<Link>, path: String, dir: PathBuf, names: Vec<String>, kit: Kit) {
        // the branch view lists files with their folder: they arrive side by side
        let items: Vec<(PathBuf, String)> = names.iter().map(|n| (dir.at(n), names::leaf(n).to_string())).collect();
        self.ftp_transfer(verb(self.de, kit.mv), kit, vec![link], move |f, l| {
            let (path, into) = landing(&l[0], f.stop, &path, items.len() == 1)?;
            let to = |n: String| if into { rjoin(&path, &n) } else { path.clone() };
            f.up(&l[0], items.into_iter().map(|(from, n)| (from, to(n))).collect())
        });
    }

    /// Copies what is marked on one server to another one, or elsewhere on the same.
    fn ftp_across(&mut self, a: Arc<Link>, from: &str, b: Arc<Link>, path: String, kit: Kit) {
        let picked = self.panels[self.active].picked();
        let from = from.to_string();
        self.ftp_transfer(tr(self.de, "Kopieren", "Copy"), kit, vec![a, b], move |f, l| {
            let (path, into) = landing(&l[1], f.stop, &path, picked.len() == 1)?;
            let to = |n: &str| if into { rjoin(&path, n) } else { path.clone() };
            let items = picked.into_iter().map(|it| (rjoin(&from, &it.name), it.clone(), to(&it.name))).collect();
            f.across(&l[0], &l[1], items)
        });
    }

    /// The server files that are marked go on behind what the other panel has of them.
    fn ftp_resume(&mut self) {
        let de = self.de;
        let p = &self.panels[self.active];
        let files: Vec<Item> = p.picked().into_iter().filter(|i| !i.is_dir).collect();
        let (Some((link, from)), false) = (p.server(), files.is_empty()) else {
            let text = tr(
                de,
                "Bitte den Cursor auf eine Datei des Servers stellen.",
                "Please put the cursor on a file of the server.",
            );
            return self.info("FTP", text);
        };
        let Some(dst) = self.other_dir() else { return };
        let started = |i: &Item| {
            let to = dst.join(&i.name);
            ftpcopy::part_of(&to).is_file() || std::fs::metadata(&to).is_ok_and(|m| m.is_file() && m.len() < i.size)
        };
        let items: Vec<_> =
            files.into_iter().filter(started).map(|i| (rjoin(&from, &i.name), i.clone(), dst.join(&i.name))).collect();
        if items.is_empty() {
            let text = tr(
                de,
                "Im Zielfenster liegt kein angefangener Download dieser Datei.",
                "The target panel holds no started download of this file.",
            );
            return self.info("FTP", text);
        }
        let kit = self.ftp_kit(ftpcopy::RESUME, "");
        let title = tr(de, "Download fortsetzen", "Resume download");
        self.ftp_transfer(title, kit, vec![link], move |f, l| f.down(&l[0], items));
    }

    // ----- changing things on the server -----

    /// Deletes the marked files and folders of a server panel, after a question.
    fn delete_remote(&mut self, a: usize, link: Arc<Link>, path: &str) {
        let de = self.de;
        let picked = self.panels[a].picked();
        let what = match picked.as_slice() {
            [one] => format!("\"{}\"", one.name),
            many => format!("{} {}", many.len(), tr(de, "Dateien/Verzeichnisse", "files/folders")),
        };
        let items: Vec<(String, Item)> = picked.into_iter().map(|i| (rjoin(path, &i.name), i)).collect();
        let title = tr(de, "Löschen", "Delete");
        let text = format!("{what} {}", tr(de, "endgültig vom Server löschen?", "delete from the server for good?"));
        let kit = self.ftp_kit(0, "");
        let go = move |app: &mut App| {
            let work = move |stop: &tools::Stop, note: &Mutex<String>| {
                let mut flow = kit.flow(stop, note);
                flow.gone(&link, items)?;
                flow.end()
            };
            app.ftp_work(title, work, |_| {})
        };
        self.dlg = Dlg::Confirm { title: title.into(), text, yes: Some(Box::new(go)) };
    }

    /// F6 on a server: asks for the folder or the new name there.
    fn ftp_move_ask(&mut self, a: usize, link: &Arc<Link>, path: &str) {
        let de = self.de;
        let names = self.panels[a].targets();
        // the other panel's folder when that shows the same server
        let to = match self.panels[1 - a].server().filter(|(l, _)| l.end == link.end) {
            Some((_, p)) if p != path => rjoin(&p, ""),
            _ if names.len() == 1 => rjoin(path, &names[0]),
            _ => rjoin(path, ""),
        };
        let label = tr(
            de,
            "Auf dem Server bewegen nach (Ordner oder neuer Name):",
            "Move on the server to (folder or new name):",
        );
        self.input(Ask::FtpMove, tr(de, "Umbenennen/Bewegen", "Rename/Move"), label.into(), to);
    }

    pub fn ftp_move(&mut self, a: usize, text: &str) {
        let de = self.de;
        let Some((link, dir)) = self.panels[a].server() else { return };
        let to = match server_address(text) {
            Some((end, path)) if end.eq_ignore_ascii_case(&link.end) => path,
            None if text.starts_with('/') => text.to_string(),
            None if !text.is_empty() => rjoin(&dir, text),
            _ => {
                return self.error(tr(
                    de,
                    "Das Ziel liegt nicht auf diesem Server.",
                    "The target is not on this server.",
                ))
            }
        };
        let items = self.panels[a].picked();
        let kit = self.ftp_kit(0, "");
        self.ftp_work(
            tr(de, "Bewegen", "Move"),
            move |stop, note| {
                let mut flow = kit.flow(stop, note);
                let (to, into) = landing(&link, stop, &to, items.len() == 1)?;
                for it in &items {
                    let (from, to) = (rjoin(&dir, &it.name), if into { rjoin(&to, &it.name) } else { to.clone() });
                    say(note, &from);
                    let res = rename(&link, stop, &from, &to, de);
                    flow.each(&from, Some(&link), res)?;
                }
                flow.end()
            },
            |_| {},
        );
    }

    /// The new name typed into the list.
    pub fn ftp_rename(&mut self, old: &str, new: &str) {
        let (a, de) = (self.active, self.de);
        let Some((link, path)) = self.panels[a].server() else { return };
        if !ok_name(new) {
            return self.error(tr(de, "Ungültiger Name", "Invalid name"));
        }
        let (from, to, new) = (rjoin(&path, old), rjoin(&path, new), new.to_string());
        self.ftp_work(
            tr(de, "Umbenennen", "Rename"),
            move |stop, _| rename(&link, stop, &from, &to, de),
            move |app| app.panels[a].resort(Some(&new)),
        );
    }

    pub fn ftp_mkdir(&mut self, a: usize, text: &str) {
        let Some((link, path)) = self.panels[a].server() else { return };
        if !ok_name(text) {
            return self.error(tr(self.de, "Ungültiger Name", "Invalid name"));
        }
        let (new, name) = (rjoin(&path, text), text.to_string());
        self.ftp_work(
            tr(self.de, "Neuer Ordner", "New folder"),
            move |stop, _| {
                let res = link.run(stop, |c| c.mkdir(&new));
                oplog::log(4, res.is_err() as usize, &format!("FTP NewDir: {new}"));
                res
            },
            move |app| app.panels[a].resort(Some(&name)),
        );
    }

    /// The rights of the marked server files, asked for in octal with the current ones shown.
    fn ftp_chmod_ask(&mut self) {
        let de = self.de;
        let items = self.panels[self.active].picked();
        let Some(first) = items.first().filter(|_| self.panels[self.active].server().is_some()) else {
            return self.mark_on_server();
        };
        let known = first.mode.map_or(tr(de, "nicht bekannt", "not known").into(), ftplink::rwx);
        let what = match items.len() {
            1 => format!("{}: {known}", first.name),
            n => format!("{n} {}: {known}", tr(de, "Einträge", "entries")),
        };
        let mode = first.mode.unwrap_or(if first.is_dir { 0o755 } else { 0o644 });
        let label = format!("{what}\n{}", tr(de, "Neue Rechte, oktal (z.B. 644):", "New rights, octal (e.g. 644):"));
        self.input(Ask::FtpChmod, tr(de, "Rechte ändern", "Change rights"), label, format!("{mode:o}"));
    }

    pub fn mark_on_server(&mut self) {
        let text = tr(
            self.de,
            "Bitte zuerst im Fenster des Servers Dateien markieren.",
            "Please mark files in the server's panel first.",
        );
        self.info("FTP", text);
    }

    /// SITE CHMOD for what the panel has marked.
    pub fn ftp_chmod(&mut self, a: usize, text: &str) {
        let de = self.de;
        let Some((link, path)) = self.panels[a].server() else { return };
        let Some(mode) = u32::from_str_radix(text.trim(), 8).ok().filter(|m| *m <= 0o7777) else {
            let text =
                tr(de, "Bitte die Rechte oktal eingeben, z.B. 644.", "Please type the rights in octal, e.g. 644.");
            return self.error(text);
        };
        let names = self.panels[a].targets();
        let kit = self.ftp_kit(0, "");
        self.ftp_work(
            tr(de, "Rechte ändern", "Change rights"),
            move |stop, note| {
                let mut flow = kit.flow(stop, note);
                for n in &names {
                    let full = rjoin(&path, n);
                    say(note, &full);
                    let res = link.run(stop, |c| c.chmod(&full, mode));
                    flow.each(&full, Some(&link), res)?;
                }
                flow.end()
            },
            |_| {},
        );
    }

    /// The raw command window: one line to the server, its reply shown.
    fn ftp_raw_ask(&mut self) {
        let de = self.de;
        let Some(link) = self.link() else { return self.ftp_none() };
        let title = tr(de, "Befehl an den Server", "Command to the server");
        let label = tr(de, "Befehl, z.B. SITE HELP oder NOOP:", "Command, e.g. SITE HELP or NOOP:");
        self.input(Ask::FtpRaw, title, format!("{}\n{label}", link.end), String::new());
    }

    pub fn ftp_raw(&mut self, line: &str) {
        let Some(link) = self.link() else { return self.ftp_none() };
        let line = line.to_string();
        if line.is_empty() {
            return;
        }
        let title = tr(self.de, "Befehl an den Server", "Command to the server");
        self.ftp_spawn(title, move |stop, _| match link.run(stop, |c| c.raw(&line)) {
            Ok(said) => Out::Msg(title.into(), said, false),
            Err(_) if stop.load(Relaxed) => work::fail(cancelled()),
            Err(e) => Out::Err(e.to_string()),
        });
    }

    // ----- switches -----

    fn ftp_toggle_hidden(&mut self) {
        let on = self.set.free("ftp_hidden") != "1";
        self.set.set_free("ftp_hidden", if on { "1" } else { "" });
        self.each_conf(|c| c.hidden = on);
        self.save_conf();
        self.ftp_reread();
    }

    fn ftp_stop(&mut self) {
        let mut any = !self.x.ftp_bg.is_empty();
        for b in &self.x.ftp_bg {
            b.stop.store(true, Relaxed);
        }
        if let Some(b) = self.busy.as_ref().filter(|_| self.x.ftp_since.is_some()) {
            b.stop.store(true, Relaxed);
            any = true;
        }
        if !any {
            self.info("FTP", tr(self.de, "Es läuft kein FTP-Befehl.", "No FTP command is running."));
        }
    }

    fn ftp_transfer_mode(&mut self) {
        let de = self.de;
        let now = self.set.num("ftp.modus", 0, 2);
        let names = [
            tr(de, "Automatisch (nach Dateiendung)", "Automatic (by file ending)"),
            tr(de, "Binär (Archive, Programme, Bilder)", "Binary (archives, programs, pictures)"),
            tr(de, "Text (reiner Text, HTML)", "Text (plain text, HTML)"),
        ];
        let mark = tr(de, "(aktiv)", "(active)");
        let options = names
            .iter()
            .enumerate()
            .map(|(n, s)| if n == now { format!("{s} {mark}") } else { s.to_string() })
            .collect();
        self.choose(tr(de, "Übertragungsmodus", "Transfer mode"), options, |app, n| {
            app.set.set("ftp.modus", n.to_string());
            app.each_conf(|c| c.mode = n as u8);
            app.save_conf();
        });
    }

    pub fn ftp_off_cmd(&mut self) {
        match self.link() {
            Some(l) => self.ftp_close(&l),
            None => self.ftp_none(),
        }
    }

    /// The page "FTP" on top of what belongs to one connection.
    pub fn ftp_conf(&self, base: ftp::Conf) -> ftp::Conf {
        let s = &self.set;
        let port = |k| s.num(k, 1024, 65535) as u16;
        ftp::Conf {
            tries: s.num("ftp.versuche", 1, 999) as u32,
            delay: s.num("ftp.verzoegerung", 0, 3600) as u64,
            mode: s.num("ftp.modus", 0, 2) as u8,
            ports: s.on("ftp.port_modus_nur").then(|| (port("ftp.port_von"), port("ftp.port_bis"))),
            external: match s.on("ftp.port_modus_externe") {
                true => s.get("ftp.extern_adresse").trim().to_string(),
                false => String::new(),
            },
            pack: (s.on("ftp.komprimieren_waehrend_des"), s.on("ftp.nicht_im_lan")),
            hidden: s.free("ftp_hidden") == "1",
            resume: s.on("ftp.autom_wiederaufnahme_des").then(|| s.num("ftp.wieder_sek", 1, 3600) as u64),
            log: Some(address::expand(s.get("ftp.logdatei").trim()))
                .filter(|f| s.on("ftp.erzeuge_eine_logdatei") && !f.is_empty())
                .map(PathBuf::from),
            ..base
        }
    }

    // ----- files open in an editor -----

    /// F4 on a file of the server: a copy in the temp folder goes to the editor; `ftp_frame` sees when it
    /// changes, and `ftptemp` clears up behind it.
    pub fn ftp_edit(&mut self, link: Arc<Link>, path: &str, it: Item) {
        let from = rjoin(path, &it.name);
        let mut kept = match ftptemp::Kept::new(&it.name) {
            Ok(k) => k,
            Err(e) => return self.error(e),
        };
        let kit = self.ftp_kit(0, "");
        self.ftp_spawn(&format!("FTP: {from}"), move |stop, note| {
            let mut flow = kit.flow(stop, note);
            flow.begin(it.size);
            let got = flow.down_file(&link, &from, it, kept.local.clone());
            let seen = watch::stamp(&kept.local);
            // no editor gets a copy of which nobody would know later whether it was changed
            match got.and_then(|_| kept.safe(seen)) {
                Err(_) if stop.load(Relaxed) => work::fail(cancelled()),
                Err(e) => Out::Err(e.to_string()),
                Ok(_) => Out::Then(Box::new(move |app| {
                    let local = kept.local.clone();
                    app.x.ftp_edits.push(cmds::FtpEdit { kept, link, remote: from, seen });
                    // the test rig starts no programs
                    let started = if app.shot.is_none() { fsops::edit(&local, &app.opts.editor) } else { Ok(()) };
                    if let Err(e) = started {
                        app.error(e);
                    }
                })),
            }
        });
    }

    /// Once a frame: the connections, the transfers beside the window's work that came to an end, and the
    /// server files that changed in an editor.
    pub fn ftp_frame(&mut self, ctx: &egui::Context) {
        self.ftp_links(ctx);
        self.x.ftp_rate.store(copydlg::rate(&self.set), Relaxed);
        if self.x.ftp_bg.is_empty() && self.x.ftp_edits.is_empty() {
            return;
        }
        ctx.request_repaint_after(watch::POLL.min(Duration::from_millis(200)));
        // what there is to say waits until the window is free for it
        if !matches!(self.dlg, Dlg::None) || self.busy.is_some() {
            return;
        }
        let ended = self.x.ftp_bg.iter().enumerate().find_map(|(n, b)| match b.rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => None,
            Ok(out) => Some((n, out)),
            Err(_) => Some((n, Out::Err("FTP: ?".into()))),
        });
        if let Some((n, out)) = ended {
            let done = self.x.ftp_bg.remove(n);
            let res = match out {
                Out::Err(e) => Err(io::Error::other(e)),
                Out::Then(f) => return f(self),
                Out::Msg(..) => Ok(()),
            };
            return self.ftp_work(&done.title, move |_, _| res, |_| {});
        }
        self.ftp_edited();
    }

    /// Looks after the files in editors: a changed one goes back to its server, after a question.
    fn ftp_edited(&mut self) {
        let now = Instant::now();
        if self.x.ftp_look.is_some_and(|t| now < t) {
            return;
        }
        self.x.ftp_look = Some(now + watch::POLL);
        let Some(n) = self.x.ftp_edits.iter().position(|e| watch::stamp(&e.kept.local) != e.seen) else {
            return;
        };
        let e = &mut self.x.ftp_edits[n];
        let (local, link, remote) = (e.kept.local.clone(), e.link.clone(), e.remote.clone());
        // ponytail: a copy caught half written goes up again once the editor is done with it (the next look sees that change)
        let seen = watch::stamp(&local);
        e.seen = seen;
        if seen.is_none() {
            self.x.ftp_edits.remove(n); // the copy is gone: nothing to send
            return;
        }
        let de = self.de;
        if link.is_closed() {
            self.x.ftp_edits.remove(n);
            let text = tr(
                de,
                "Die Verbindung zum Server besteht nicht mehr. Die geänderte Datei liegt hier:",
                "The connection to the server is gone. The changed file lies here:",
            );
            return self.info("FTP", format!("{text}\n{}", local.display()));
        }
        let ask = tr(
            de,
            "Die Datei wurde geändert. Wieder auf den Server hochladen?",
            "The file was changed. Upload it to the server again?",
        );
        let text = format!("{ask}\n{remote}");
        let go = move |app: &mut App| {
            // that the file there is replaced was just said
            let kit = app.ftp_kit(1, "");
            let copy = local.clone();
            let work = move |stop: &tools::Stop, note: &Mutex<String>| {
                let mut flow = kit.flow(stop, note);
                flow.up(&link, vec![(local, remote)])?;
                flow.end()
            };
            app.ftp_work("FTP", work, move |app| {
                // what was changed since then is seen as a new change
                if let Some(e) = app.x.ftp_edits.iter_mut().find(|e| e.kept.local == copy) {
                    let _ = e.kept.safe(seen); // else it only stays longer than needed
                }
            })
        };
        if self.set.on("viewer.plugins_ftp_geaenderte") {
            go(self)
        } else {
            self.dlg = Dlg::Confirm { title: "FTP".into(), text, yes: Some(Box::new(go)) };
        }
    }
}

/// RNFR and RNTO. Many servers replace what has the new name already, so that is looked for first.
fn rename(link: &Link, stop: &tools::Stop, from: &str, to: &str, de: bool) -> io::Result<()> {
    if format!("{to}/").starts_with(&format!("{from}/")) {
        return Err(io::Error::other(tr(de, "Quelle und Ziel sind gleich", "source and target are the same")));
    }
    let res = link.run(stop, |c| {
        // only upper and lower case changed: a server may find the old name under the new one
        if from.to_lowercase() != to.to_lowercase() && c.exists(to)? {
            return Err(io::Error::other(tr(de, "Name existiert bereits", "Name already exists")));
        }
        c.rename(from, to)
    });
    oplog::log(4, res.is_err() as usize, &format!("FTP rename: {from} -> {to}"));
    res
}

/// Commands that work the same on a server's list, or lead away from it.
fn same_on_a_server(c: Cmd) -> bool {
    matches!(
        c,
        Cmd::Reread
            | Cmd::Search
            | Cmd::Back
            | Cmd::Forward
            | Cmd::SelGroup
            | Cmd::UnselGroup
            | Cmd::SelAll
            | Cmd::UnselAll
            | Cmd::Invert
            | Cmd::SelExt
            | Cmd::Sort(_)
            | Cmd::Reverse
            | Cmd::Swap
            | Cmd::Hidden
            | Cmd::CopyNames
            | Cmd::Cd
            | Cmd::Desktop
            | Cmd::Exit
            | Cmd::About
            | Cmd::Keys
            | Cmd::Lang
            | Cmd::SelSave
            | Cmd::SelRestore
            | Cmd::CopyDetails
            | Cmd::Mode(_)
            | Cmd::Quick
            | Cmd::Vertical
            | Cmd::NewTab
            | Cmd::CloseTab
            | Cmd::CloseTabs
            | Cmd::Tab(_)
            | Cmd::Options
            | Cmd::EditBar
            | Cmd::SavePos
            | Cmd::EditStart
            | Cmd::Start(_)
            | Cmd::SysInfo
            | Cmd::Hotlist
            | Cmd::Transfers
            | Cmd::NetMap
            | Cmd::NetUnmap
            | Cmd::FtpList
            | Cmd::FtpNew
            | Cmd::FtpOff
            | Cmd::CdTree
    ) || cmds::remote_ok(c)
}
