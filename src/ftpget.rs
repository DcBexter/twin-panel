//! Downloads by address: one web or FTP address typed into a window, or a list of them that is kept, loaded and
//! saved as a text file. One line is "ADDRESS" or "ADDRESS -> target here"; a line with "#" in front is a note.
use super::{egui, extra, form, fsops, ftp, ftpcopy, ftpdlg, ftplink::Link, more, tools, tr, wire, App, Arc, Dlg};
use super::{Duration, Instant, Out, Path, PathBuf};
use ftpcopy::{Flow, Side};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::sync::atomic::Ordering::Relaxed;
use ureq::{Body, ResponseExt};

/// The kept list, one record per line.
const LIST: &str = "ftplist";
/// The settings keep this many lines; a longer list stays a file.
const LINES: usize = 200;
/// The arrow between an address and its target.
const ARROW: &str = " -> ";
/// The end of a piece that is compared before a web download goes on.
const TAIL: u64 = 4096;
/// A download starts with the first answer of the server when nobody was asked for longer than this.
const FRESH: Duration = Duration::from_secs(5);

/// A web address, and the login that was in it.
struct Web {
    url: String,
    auth: Option<String>,
}

/// One line that is to be fetched.
struct Fetch {
    line: String,
    /// where to; `true` = into this folder, under the name the source has
    to: (PathBuf, bool),
    from: From,
}

enum From {
    Web(Web),
    Ftp(Arc<Link>, String),
}

pub fn is_web(url: &str) -> bool {
    let has = |p: &str| url.get(..p.len()).is_some_and(|s| s.eq_ignore_ascii_case(p));
    has("http://") || has("https://")
}

/// Everything of a line but the password in its address: that is never kept.
pub fn clean(line: &str) -> String {
    let Some((scheme, rest)) = line.split_once("://") else { return line.to_string() };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let Some((login, _)) = rest[..end].rsplit_once('@') else { return line.to_string() };
    let user = login.split(':').next().unwrap_or_default();
    format!("{scheme}://{user}{}", &rest[login.len()..])
}

/// The address and the target of a line; None = nothing to fetch in it.
fn parts(line: &str) -> Option<(&str, Option<&str>)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let (url, to) = line.split_once(ARROW).map_or((line, None), |(u, t)| (u, Some(t.trim())));
    Some((url.trim(), to.filter(|t| !t.is_empty())))
}

/// What a line of the list may not have; None = it is fine.
fn wrong(line: &str, de: bool) -> Option<String> {
    let (url, _) = parts(line)?;
    let bad = match is_web(url) {
        true => Web::of(url, de).err(),
        false if !url.contains("://") => Some(
            tr(de, "Keine Adresse mit http, https, ftp oder ftps", "No address with http, https, ftp or ftps").into(),
        ),
        false => ftpdlg::parse_address(url).err(),
    };
    bad.map(|m| format!("{}: {m}", clean(url)))
}

/// A server path as a part of a line: what would be read as something else is written as "%..".
fn path_text(path: &str) -> String {
    path.replace('%', "%25").replace('>', "%3E")
}

impl Web {
    /// Reads a web address: the login leaves it, and what may not stand in one is written as "%..".
    fn of(url: &str, de: bool) -> Result<Web, String> {
        let bad = || tr(de, "Die Adresse ist ungültig", "The address is not valid").to_string();
        let (scheme, rest) = url.split_once("://").ok_or_else(bad)?;
        let rest = rest.split('#').next().unwrap_or_default();
        let end = rest.find(['/', '?']).unwrap_or(rest.len());
        let (login, host) = rest[..end].rsplit_once('@').map_or((None, &rest[..end]), |(l, h)| (Some(l), h));
        if !ftpdlg::valid_host(host) {
            return Err(bad());
        }
        let mut url = format!("{}://{host}", scheme.to_ascii_lowercase());
        for b in rest[end..].bytes() {
            match b {
                b'"' | b'<' | b'>' | b'\\' | b'^' | b'`' | b'{' | b'|' | b'}' | 0..=32 | 127.. => {
                    url += &format!("%{b:02X}")
                }
                b => url.push(b as char),
            }
        }
        let auth = login.map(|l| {
            let (user, pass) = l.split_once(':').unwrap_or((l, ""));
            let both = format!("{}:{}", ftpdlg::pct(user), ftpdlg::pct(pass));
            format!("Basic {}", ftp::base64(both.as_bytes()))
        });
        Ok(Web { url, auth })
    }

    /// Asks for the file; `range` = only these bytes of it (first and last).
    // ponytail: "cancel" is seen between two reads, so a server that says nothing holds it up for 20 seconds at most
    fn ask(&self, range: Option<(u64, Option<u64>)>) -> io::Result<ureq::http::Response<Body>> {
        use ureq::tls::{RootCerts, TlsConfig};
        let tls = TlsConfig::builder()
            .root_certs(RootCerts::PlatformVerifier)
            .unversioned_rustls_crypto_provider(ftp::crypto())
            .build();
        let wait = Some(Duration::from_secs(20));
        let agent: ureq::Agent = ureq::Agent::config_builder()
            // what began encrypted stays so, wherever the server sends us
            .https_only(self.url.starts_with("https://"))
            .timeout_connect(wait)
            .timeout_recv_response(wait)
            .timeout_per_read(wait)
            .user_agent(concat!("TwinPanel/", env!("CARGO_PKG_VERSION")))
            .tls_config(tls)
            .build()
            .into();
        let mut ask = agent.get(&self.url);
        if let Some(a) = &self.auth {
            ask = ask.header("Authorization", a);
        }
        if let Some((from, to)) = range {
            ask = ask.header("Range", format!("bytes={from}-{}", to.map_or(String::new(), |t| t.to_string())));
        }
        let got = ask.call().map_err(io::Error::other)?;
        match range {
            // a server that does not know ranges sends all of it
            Some((from, _)) if !head(&got, "content-range").starts_with(&format!("bytes {from}-")) => {
                Err(io::Error::other("no range"))
            }
            _ => Ok(got),
        }
    }

    /// The last bytes of a piece are the same on the server.
    fn joins(&self, file: &mut File, have: u64) -> io::Result<bool> {
        let from = have - have.min(TAIL);
        let Ok(got) = self.ask(Some((from, Some(have - 1)))) else { return Ok(false) };
        let (mut there, mut here) = (Vec::new(), Vec::new());
        if got.into_body().into_reader().take(have - from).read_to_end(&mut there).is_err() {
            return Ok(false);
        }
        io::Seek::seek(file, io::SeekFrom::Start(from))?;
        file.take(have - from).read_to_end(&mut here)?;
        Ok(there == here)
    }

    /// Fetches the file to the path `to`, or into that folder.
    fn fetch(&self, flow: &mut Flow, (to, into): (PathBuf, bool)) -> io::Result<()> {
        extra::say(flow.note, &self.url);
        let first = self.ask(None)?;
        let asked = Instant::now();
        let size = head(&first, "content-length").parse().unwrap_or(0);
        let time = chrono::DateTime::parse_from_rfc2822(head(&first, "last-modified")).map_or(0, |t| t.timestamp());
        let to = if into { to.join(name_of(&first)) } else { to };
        flow.begin(size);
        let mut first = Some(first);
        let mut joins = |_: &Flow, file: &mut File, have: u64| {
            first = None; // some servers take one request at a time
            self.joins(file, have)
        };
        let Some((to, file, have)) = flow.place(&self.url, Side { size, time }, to, true, &mut joins)? else {
            return Ok(());
        };
        let res = self.rest(flow, first.filter(|_| asked.elapsed() < FRESH), &file, have);
        let res = res.and_then(|_| match fs::metadata(&file)?.len() {
            got if size != 0 && got != size => {
                Err(io::Error::new(io::ErrorKind::UnexpectedEof, format!("{got} != {size}")))
            }
            _ => Ok(()),
        });
        let res = ftpcopy::finish(res, &file, &to, time);
        // what is behind "?" may be a key
        let shown = self.url.split('?').next().unwrap_or_default();
        wire::log(4, res.is_err() as usize, &format!("Download: {shown} -> {}", to.display()));
        res
    }

    /// What comes behind the first `have` bytes goes to the end of `file`.
    fn rest(&self, flow: &Flow, first: Option<ureq::http::Response<Body>>, file: &Path, have: u64) -> io::Result<()> {
        let got = match first {
            Some(f) => f,
            None => self.ask((have > 0).then_some((have, None)))?,
        };
        let mut f = match have {
            0 => File::create(file)?,
            _ => File::options().append(true).open(file)?,
        };
        io::copy(&mut flow.meter(got.into_body().into_reader(), &self.url), &mut f)?;
        f.flush()
    }
}

fn head<'a>(r: &'a ureq::http::Response<Body>, name: &str) -> &'a str {
    r.headers().get(name).and_then(|v| v.to_str().ok()).unwrap_or_default().trim()
}

/// The name for a file from the web: the one the server gives, else the last step of the address. It comes from
/// outside, so only its last step counts, without what this computer does not take in a name.
fn name_of(r: &ureq::http::Response<Body>) -> String {
    let given = disposition(head(r, "content-disposition"));
    let name = given.unwrap_or_else(|| ftpdlg::pct(r.get_uri().path()));
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let safe: String =
        last.chars().map(|c| if c.is_control() || r#":*?"<>|"#.contains(c) { '_' } else { c }).take(150).collect();
    let safe = safe.trim().trim_end_matches('.').to_string();
    if extra::ok_name(&safe) {
        safe
    } else {
        "download".into()
    }
}

/// The file name in a Content-Disposition header; the form with a character set comes first.
fn disposition(h: &str) -> Option<String> {
    let field = |key: &str| {
        let mut all = h.split(';').map(str::trim);
        all.find_map(|p| p.split_once('=').filter(|(k, _)| k.trim().eq_ignore_ascii_case(key)).map(|(_, v)| v.trim()))
    };
    let wide = field("filename*").and_then(|v| v.splitn(3, '\'').nth(2)).map(ftpdlg::pct);
    wide.or_else(|| field("filename").map(|v| v.trim_matches('"').to_string())).filter(|n| !n.is_empty())
}

/// Fetches one line from an FTP server.
fn from_server(flow: &mut Flow, link: &Link, path: &str, (to, into): (PathBuf, bool)) -> io::Result<()> {
    let folder = path.ends_with('/');
    let path = path.trim_end_matches('/');
    let (dir, name) = ftp::split_path(path);
    let name =
        if name.is_empty() { link.end.rsplit('/').next().unwrap_or_default().replace(':', "_") } else { name.into() };
    let to = match into {
        true if !extra::ok_name(&name) => return Err(io::Error::new(io::ErrorKind::InvalidInput, name)),
        true => to.join(&name),
        false => to,
    };
    let it = match folder {
        true => ftp::Item { name, is_dir: true, ..Default::default() },
        false => link.run(flow.stop, |c| {
            // a hidden file is not in the list
            let listed = c.list(dir)?.into_iter().find(|i| i.name == name);
            listed.map_or_else(|| Ok(ftp::Item { size: c.size(path)?, name, ..Default::default() }), Ok)
        })?,
    };
    flow.down(link, vec![(if path.is_empty() { "/" } else { path }.to_string(), it, to)])
}

/// Fetches line by line; the lines that are done come back.
fn work(flow: &mut Flow, jobs: Vec<Fetch>) -> (Vec<String>, io::Result<()>) {
    let mut done = Vec::new();
    for j in jobs {
        let before = flow.errs.len();
        let name = parts(&j.line).map_or(String::new(), |p| clean(p.0));
        let res = match j.from {
            From::Web(w) => w.fetch(flow, j.to),
            From::Ftp(link, path) => from_server(flow, &link, &path, j.to),
        };
        if let Err(e) = flow.each(&name, None, res) {
            return (done, Err(e));
        }
        if flow.errs.len() == before {
            done.push(clean(&j.line));
        }
    }
    (done, Ok(()))
}

/// Writes a list to a file: complete or not at all.
fn save_list(path: &Path, text: &str) -> io::Result<()> {
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut f = tempfile::NamedTempFile::new_in(dir)?;
    f.write_all(text.lines().map(|l| clean(l) + "\n").collect::<String>().as_bytes())?;
    f.persist(path).map_err(|e| e.error)?;
    Ok(())
}

impl App {
    /// The kept list as text. Lists of earlier versions had the server, the path, "d" or "f" and the target apart.
    fn get_list(&self) -> String {
        let recs = self.set.recs(LIST).into_iter().map(|r| match r.as_slice() {
            [host, path, kind, to] => {
                let scheme = if host.contains("://") { "" } else { "ftp://" };
                format!("{scheme}{host}{}{}{ARROW}{to}\n", path_text(path), if kind == "d" { "/" } else { "" })
            }
            r => r[0].clone() + "\n",
        });
        recs.collect()
    }

    fn keep_list(&mut self, text: &str) -> Result<(), String> {
        let lines: Vec<String> = text.lines().map(clean).filter(|l| !l.trim().is_empty()).collect();
        if lines.len() > LINES || lines.iter().any(|l| l.chars().count() > 8000) {
            return Err(tr(
                self.de,
                "Hier bleiben höchstens 200 Zeilen gespeichert. Bitte die Liste als Datei speichern.",
                "At most 200 lines are kept here. Please save the list as a file.",
            )
            .into());
        }
        self.set.set_recs(LIST, &lines.into_iter().map(|l| vec![l]).collect::<Vec<_>>());
        self.save_conf();
        Ok(())
    }

    /// What is marked on the server goes to the download list, with the other panel's folder as target.
    pub fn ftp_add_to_list(&mut self) {
        let de = self.de;
        let picked = self.panels[self.active].picked();
        let Some((link, from)) = self.panels[self.active].server().filter(|_| !picked.is_empty()) else {
            return self.mark_on_server();
        };
        let Some(dst) = self.other_dir() else { return };
        let user = link.user();
        let (scheme, host) = link.end.split_once("://").unwrap_or(("ftp", &link.end));
        let mut text = self.get_list();
        let mut new = 0;
        for it in picked {
            let path = path_text(&extra::rjoin(&from, &it.name));
            let end = if it.is_dir { "/" } else { "" };
            let line = format!("{scheme}://{user}{host}{path}{end}{ARROW}{}", dst.join(&it.name).display());
            if !text.lines().any(|l| l == line) {
                text += &(line + "\n");
                new += 1;
            }
        }
        if let Err(m) = self.keep_list(&text) {
            return self.error(m);
        }
        let all = text.lines().count();
        let text = format!(
            "{new} {}, {all} {}",
            tr(de, "neu", "new"),
            tr(de, "insgesamt in der Download-Liste.", "altogether in the download list.")
        );
        self.info("FTP", text);
    }

    /// The window for one address; `url` = already typed elsewhere.
    pub fn get_window(&mut self, url: &str) {
        let Some(dir) = self.other_dir() else { return };
        self.tool(GetOne { url: url.into(), dir: dir.display().to_string(), err: String::new() });
    }

    /// The window with the list.
    pub fn get_list_window(&mut self) {
        let Some(dir) = self.other_dir() else { return };
        self.tool(GetList {
            text: self.get_list(),
            dir: dir.display().to_string(),
            file: String::new(),
            err: String::new(),
        });
    }

    /// The server of an FTP line: with the login of a connection that is open or kept, else that of the address.
    /// It is a connection of its own, so the panels go on working.
    fn get_link(&self, a: &ftpdlg::Address) -> Result<Arc<Link>, String> {
        let mut e = ftpdlg::Entry::of_address(a, &self.set);
        let end = e.endpoint();
        if a.pass.is_empty() {
            let fits = |user: &str| a.user.is_empty() || a.user == user;
            if let Some(l) = self.links().into_iter().find(|l| l.end.eq_ignore_ascii_case(&end) && fits(&l.name())) {
                return Ok(l.second());
            }
            if let Some(kept) = self.ftps.iter().find(|k| k.endpoint().eq_ignore_ascii_case(&end) && fits(&k.user)) {
                e = kept.clone();
            }
        }
        self.ftp_login(&e, None).map(Link::to)
    }

    /// What a line of the list asks for; `links` holds the servers of the lines before, each is connected once.
    fn get_job(
        &self,
        line: &str,
        (url, to): (&str, Option<&str>),
        dir: &Path,
        links: &mut Vec<(String, Arc<Link>)>,
    ) -> Result<Fetch, String> {
        let de = self.de;
        if let Some(m) = wrong(line, de) {
            return Err(m);
        }
        let into = to.is_none_or(|t| t.ends_with(['/', '\\']) || dir.join(t).is_dir());
        let to = (dir.join(to.unwrap_or_default()), into);
        let from = if is_web(url) {
            From::Web(Web::of(url, de)?)
        } else {
            let mut a = ftpdlg::parse_address(url)?;
            let path = std::mem::take(&mut a.path);
            let key = format!("{a:?}");
            let known = links.iter().find(|l| l.0 == key).map(|l| l.1.clone());
            let link = known.map_or_else(|| self.get_link(&a), Ok).map_err(|m| format!("{}: {m}", clean(url)))?;
            links.push((key, link.clone()));
            From::Ftp(link, if path.is_empty() { "/".into() } else { path })
        };
        Ok(Fetch { line: line.into(), to, from })
    }

    /// Fetches the lines of `text`; targets without a full path are in `dir`. Lines that are done leave the kept
    /// list, the others stay for the next time. Err = a line that cannot be right, and nothing was started.
    fn get_run(&mut self, text: &str, dir: &Path) -> Result<(), String> {
        let de = self.de;
        if !dir.is_dir() {
            let m = tr(de, "Den Zielordner gibt es nicht", "The target folder does not exist");
            return Err(format!("{m}: {}", dir.display()));
        }
        let mut links: Vec<(String, Arc<Link>)> = Vec::new();
        let mut jobs = Vec::new();
        for (url, line) in text.lines().filter_map(|l| Some((parts(l)?, l))) {
            jobs.push(self.get_job(line, url, dir, &mut links)?);
        }
        if jobs.is_empty() {
            return Err(tr(de, "Die Download-Liste ist leer.", "The download list is empty.").into());
        }
        let kit = self.ftp_kit(0, "");
        self.ftp_run(tr(de, "Herunterladen", "Download"), move |stop: &tools::Stop, note| {
            let mut flow = kit.flow(stop, note);
            let (done, res) = work(&mut flow, jobs);
            links.into_iter().for_each(|l| l.1.close());
            let res = res.and_then(|_| flow.end());
            let stopped = stop.load(Relaxed);
            Out::Then(Box::new(move |app: &mut App| {
                app.get_done(&done);
                match res {
                    Err(e) if !stopped => app.error(e),
                    _ => {}
                }
            }))
        });
        Ok(())
    }

    /// Takes the lines that were fetched out of the kept list.
    fn get_done(&mut self, done: &[String]) {
        let all = self.get_list();
        let left: Vec<&str> = all.lines().filter(|l| !done.iter().any(|d| d == l)).collect();
        if left.len() < all.lines().count() {
            // it only got shorter, so it fits
            let _ = self.keep_list(&left.join("\n"));
        }
        self.ftp_reread();
    }
}

/// The window for one address.
struct GetOne {
    url: String,
    dir: String,
    err: String,
}

impl form::Tool for GetOne {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        let de = app.de;
        let hist = form::history(&app.set, "geturl");
        let (mut go, mut list, mut cancel) = (enter, false, false);
        let title = tr(de, "Von Adresse herunterladen", "Download from an address");
        let closed = form::window(ctx, "geturl", title, 480.0, |ui| {
            ui.label(tr(de, "Adresse (http, https, ftp, ftps):", "Address (http, https, ftp, ftps):"));
            let te = form::field(ui, "get_url", &mut self.url, &hist, 460.0);
            if self.url.is_empty() {
                te.request_focus();
            }
            ui.label(tr(de, "In den Ordner:", "To the folder:"));
            ui.add(egui::TextEdit::singleline(&mut self.dir).desired_width(460.0));
            if !self.err.is_empty() {
                ui.colored_label(egui::Color32::RED, self.err.as_str());
            }
            more::buttons(ui, |ui| {
                go |= more::push(ui, "OK");
                list = more::push(ui, tr(de, "In die Liste", "Add to list"));
                cancel = more::push(ui, tr(de, "Abbrechen", "Cancel"));
            });
        });
        if cancel || closed {
            return false;
        }
        if !go && !list {
            return true;
        }
        // an arrow in the address would name another target than the field below
        let url = self.url.trim().replace('>', "%3E");
        let res = match list {
            _ if url.is_empty() => Err(tr(de, "Bitte eine Adresse eingeben.", "Please type an address.").to_string()),
            true => match wrong(&url, de) {
                Some(m) => Err(m),
                None => {
                    let to = Path::new(self.dir.trim()).join("");
                    let text = format!("{}{url}{ARROW}{}\n", app.get_list(), to.display());
                    app.keep_list(&text)
                }
            },
            false => app.get_run(&url, Path::new(self.dir.trim())),
        };
        if let Err(m) = res {
            self.err = m;
            return true;
        }
        if clean(&url) == url {
            form::remember(&mut app.set, "geturl", &url);
            app.save_conf();
        }
        false
    }
}

/// The window with the download list.
struct GetList {
    text: String,
    dir: String,
    file: String,
    err: String,
}

impl GetList {
    /// Reads the list file in place of what the window has.
    fn load(&mut self, de: bool) -> Result<(), String> {
        const MAX: u64 = 4 << 20;
        let b = fsops::read_head(Path::new(self.file.trim()), None, MAX + 1).map_err(|e| e.to_string())?;
        if b.len() as u64 > MAX {
            return Err(tr(de, "Die Datei ist zu groß für eine Liste.", "The file is too big for a list.").into());
        }
        let text = String::from_utf8_lossy(&b);
        self.text = text.trim_start_matches('\u{feff}').replace('\r', "");
        Ok(())
    }

    /// Writes the list file; one that exists only after a question.
    fn save(&self, app: &mut App) -> Result<(), String> {
        let path = PathBuf::from(self.file.trim());
        if !path.is_absolute() {
            return Err(tr(
                app.de,
                "Bitte den ganzen Pfad der Datei eingeben.",
                "Please type the full path of the file.",
            )
            .into());
        }
        if !path.exists() {
            return save_list(&path, &self.text).map_err(|e| e.to_string());
        }
        let text = format!("{}\n{}", path.display(), tr(app.de, "existiert. Überschreiben?", "exists. Overwrite?"));
        let list = self.text.clone();
        let go = move |app: &mut App| {
            if let Err(e) = save_list(&path, &list) {
                app.error(e);
            }
        };
        app.dlg =
            Dlg::Confirm { title: tr(app.de, "Überschreiben", "Overwrite").into(), text, yes: Some(Box::new(go)) };
        Ok(())
    }
}

impl form::Tool for GetList {
    // Enter makes a new line in the text, so it starts nothing here
    fn show(&mut self, app: &mut App, ctx: &egui::Context, _enter: bool) -> bool {
        let de = app.de;
        let (mut go, mut keep, mut cancel, mut load, mut save) = (false, false, false, false, false);
        let closed = form::window(ctx, "getlist", tr(de, "Download-Liste", "Download list"), 600.0, |ui| {
            ui.label(tr(
                de,
                "Eine Adresse je Zeile, dahinter wenn nötig \" -> Ziel\". Ordner auf FTP-Servern enden mit \"/\".",
                "One address a line, with \" -> target\" behind it if needed. Folders on FTP servers end with \"/\".",
            ));
            egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                ui.add(egui::TextEdit::multiline(&mut self.text).desired_rows(12).desired_width(f32::INFINITY));
            });
            ui.label(tr(de, "Ordner für Zeilen ohne Ziel:", "Folder for lines without a target:"));
            ui.add(egui::TextEdit::singleline(&mut self.dir).desired_width(580.0));
            ui.label(tr(de, "Als Datei (ohne Passwörter):", "As a file (without passwords):"));
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.file).desired_width(400.0));
                load = more::push(ui, tr(de, "Laden", "Load"));
                save = more::push(ui, tr(de, "Speichern", "Save"));
            });
            if !self.err.is_empty() {
                ui.colored_label(egui::Color32::RED, self.err.as_str());
            }
            more::buttons(ui, |ui| {
                go = more::push(ui, tr(de, "Alle herunterladen", "Download all"));
                keep = more::push(ui, "OK");
                if more::push(ui, tr(de, "Leeren", "Clear")) {
                    self.text.clear();
                }
                cancel = more::push(ui, tr(de, "Abbrechen", "Cancel"));
            });
        });
        if cancel || closed {
            return false;
        }
        let res = match () {
            _ if load => self.load(de),
            _ if save => self.save(app),
            // a list too long to keep here can still be fetched
            _ if go => {
                let _ = app.keep_list(&self.text);
                app.get_run(&self.text, Path::new(self.dir.trim()))
            }
            _ if keep => app.keep_list(&self.text),
            _ => return true,
        };
        self.err = res.err().unwrap_or_default();
        load || save || !self.err.is_empty()
    }
}
