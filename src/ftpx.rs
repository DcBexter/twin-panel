//! FTP commands beyond connecting and copying: hidden files, the transfer mode, stopping,
//! taking a download up again, and the list of downloads for later.
use super::{extra, ftp, tools, tr, App, Out, Path, PathBuf};
use extra::{download, rjoin, say, Guard};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Mutex;
use std::{fs, io, io::Write};

/// The list of downloads in the settings: server, path there, "d" or "f", the file or folder it becomes here.
const LIST: &str = "ftplist";

/// What a download left behind and can go on from: the unfinished ".part" of `to`, else `to` itself.
pub fn piece(to: &Path) -> Option<PathBuf> {
    let part = PathBuf::from(format!("{}.part", to.display()));
    [part, to.to_path_buf()].into_iter().find(|p| p.is_file())
}

impl App {
    /// 0 hidden files on/off, 1 stop what runs, 2 take a download up again, 3 transfer mode,
    /// 4 add to the download list, 5 the download list
    pub fn ftp_cmd(&mut self, k: u8) {
        match k {
            0 => self.ftp_toggle_hidden(),
            1 => self.ftp_stop(),
            2 => self.ftp_resume(),
            3 => self.ftp_transfer_mode(),
            4 => self.ftp_add_to_list(),
            _ => self.ftp_show_list(),
        }
    }

    fn ftp_toggle_hidden(&mut self) {
        let on = self.set.free("ftp_hidden") != "1";
        self.set.set_free("ftp_hidden", if on { "1" } else { "" });
        if let Some(c) = &mut self.ftp {
            c.conf.hidden = on;
        }
        self.save_conf();
        self.reload();
    }

    fn ftp_stop(&mut self) {
        let de = self.de;
        let mut any = !self.x.ftp_bg.is_empty();
        for b in &self.x.ftp_bg {
            b.stop.store(true, Relaxed);
        }
        // the work behind the wait window holds the connection while it runs
        let held = self.ftp.is_none() && self.panels.iter().any(|p| p.remote.is_some());
        if let Some(b) = self.busy.as_ref().filter(|_| held) {
            b.stop.store(true, Relaxed);
            any = true;
        }
        if !any {
            self.info("FTP", tr(de, "Es läuft kein FTP-Befehl.", "No FTP command is running."));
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
            if let Some(c) = &mut app.ftp {
                c.conf.mode = n as u8;
            }
            app.save_conf();
        });
    }

    fn ftp_add_to_list(&mut self) {
        let de = self.de;
        let p = &self.panels[self.active];
        let Some((host, from)) = p.remote.clone() else {
            let text = tr(
                de,
                "Bitte zuerst im Fenster des Servers Dateien markieren.",
                "Please mark files in the server's panel first.",
            );
            return self.info("FTP", text);
        };
        let names = p.targets();
        let items: Vec<(String, bool)> =
            p.entries.iter().filter(|e| names.contains(&e.name)).map(|e| (e.name.clone(), e.is_dir)).collect();
        let Some(dst) = self.other_dir() else { return };
        let mut recs = self.set.recs(LIST);
        let before = recs.len();
        for (name, is_dir) in items {
            let kind = if is_dir { "d" } else { "f" };
            let rec = vec![host.clone(), rjoin(&from, &name), kind.to_string(), dst.join(&name).display().to_string()];
            if !recs.contains(&rec) {
                recs.push(rec);
            }
        }
        self.set.set_recs(LIST, &recs);
        self.save_conf();
        let now = self.set.recs(LIST).len();
        let text = format!(
            "{} {}, {now} {}",
            now.saturating_sub(before),
            tr(de, "neu", "new"),
            tr(de, "insgesamt in der Download-Liste.", "altogether in the download list.")
        );
        self.info("FTP", text);
    }

    fn ftp_show_list(&mut self) {
        let de = self.de;
        let recs = self.set.recs(LIST);
        let title = tr(de, "Download-Liste", "Download list");
        if recs.is_empty() {
            return self.info(title, tr(de, "Die Download-Liste ist leer.", "The download list is empty."));
        }
        let options = vec![
            format!("{} ({})", tr(de, "Alle herunterladen", "Download all"), recs.len()),
            tr(de, "Liste anzeigen", "Show the list").to_string(),
            tr(de, "Liste leeren", "Clear the list").to_string(),
        ];
        self.choose(title, options, move |app, n| match n {
            0 => app.ftp_list_run(),
            1 => app.info(title, list_lines(&recs)),
            _ => {
                app.set.set_recs(LIST, &[]);
                app.save_conf();
            }
        });
    }

    /// The server file under the cursor goes on behind what the other panel has of it.
    fn ftp_resume(&mut self) {
        let de = self.de;
        let p = &self.panels[self.active];
        let cur = p.cur().filter(|e| !e.is_dir && e.name != "..").map(|e| (e.name.clone(), e.size));
        let (Some((_, from)), Some((name, size))) = (p.remote.clone(), cur) else {
            let text = tr(
                de,
                "Bitte den Cursor auf eine Datei des Servers stellen.",
                "Please put the cursor on a file of the server.",
            );
            return self.info("FTP", text);
        };
        let Some(dst) = self.other_dir() else { return };
        let to = dst.join(&name);
        let Some(piece) = piece(&to) else {
            let text = tr(
                de,
                "Im Zielfenster liegt kein angefangener Download dieser Datei.",
                "The target panel holds no started download of this file.",
            );
            return self.info("FTP", text);
        };
        let have = fs::metadata(&piece).map_or(0, |m| m.len());
        if have >= size {
            let text = tr(
                de,
                "Die Datei im Zielfenster ist nicht kleiner als die auf dem Server.",
                "The file in the target panel is not smaller than the one on the server.",
            );
            return self.info("FTP", text);
        }
        let remote = rjoin(&from, &name);
        self.ftp_transfer(tr(de, "Download fortsetzen", "Resume download"), move |c, stop, note| {
            say(note, &remote);
            let f = fs::OpenOptions::new().append(true).open(&piece)?;
            let mut w = Guard(io::BufWriter::new(f), stop);
            c.get_at(&remote, &mut w, None, have)?;
            w.flush()?;
            drop(w);
            if piece != to {
                fs::rename(&piece, &to)?;
            }
            Ok(())
        });
    }

    /// Fetches what the list holds for the connected server; what fails or belongs to another server stays in it.
    fn ftp_list_run(&mut self) {
        let de = self.de;
        let recs = self.set.recs(LIST);
        let Some(mut conn) = self.ftp.take() else {
            return self.info("FTP", tr(de, "Keine Verbindung.", "Not connected."));
        };
        let host = conn.endpoint();
        // ponytail: the list runs behind the wait window, also when transfers are set to run beside the window's work
        self.spawn(tr(de, "Download-Liste", "Download list"), move |stop, note| {
            let (left, errs, others) = ftp_list_worker(&mut conn, &host, recs, stop, note);
            // an error may have been the end of the connection
            let alive = errs.is_empty() || conn.pwd().is_ok();
            Out::Then(Box::new(move |app: &mut App| {
                app.ftp = alive.then_some(conn);
                app.set.set_recs(LIST, &left);
                app.save_conf();
                app.reload();
                if !errs.is_empty() {
                    app.error(errs.join("\n"));
                } else if others > 0 {
                    let text = tr(
                        app.de,
                        "Einträge anderer Server bleiben in der Liste:",
                        "Entries of other servers stay in the list:",
                    );
                    app.info("FTP", format!("{text} {others}"));
                }
            }))
        });
    }
}

/// The download list as one line per entry: server and path there, then the target here.
fn list_lines(recs: &[Vec<String>]) -> String {
    let lines: Vec<String> =
        recs.iter().filter(|r| r.len() == 4).map(|r| format!("{}{}  ->  {}", r[0], r[1], r[3])).collect();
    lines.join("\n")
}

/// Downloads the entries of `recs` that belong to `host`. Returns what stays in the list,
/// the error messages, and how many entries belong to other servers.
fn ftp_list_worker(
    conn: &mut ftp::Ftp,
    host: &str,
    recs: Vec<Vec<String>>,
    stop: &tools::Stop,
    note: &Mutex<String>,
) -> (Vec<Vec<String>>, Vec<String>, usize) {
    let (mut left, mut errs, mut others) = (Vec::new(), Vec::new(), 0);
    for r in recs {
        if r.len() != 4 {
            continue;
        }
        if !r[0].eq_ignore_ascii_case(host) {
            others += 1;
            left.push(r);
            continue;
        }
        if stop.load(Relaxed) {
            left.push(r);
            continue;
        }
        let to = PathBuf::from(&r[3]);
        let made = to.parent().map_or(Ok(()), fs::create_dir_all);
        if let Err(e) = made.and_then(|_| download(conn, &r[1], r[2] == "d", &to, stop, note, 0)) {
            if !stop.load(Relaxed) {
                errs.push(format!("{}: {e}", r[1]));
            }
            left.push(r);
        }
    }
    (left, errs, others)
}
