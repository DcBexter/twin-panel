//! Updates from the GitHub releases: look for one, check it, swap the program file and start the new one. Any older
//! version is put back the same way. The window about the program is here too.
use super::{egui, folder, form, tr, vec2, App, Cmd, Color32, Out};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{atomic::Ordering, mpsc, Mutex};
use std::time::{Duration, Instant};

/// `https://github.com/<owner>/<repo>`
const REPO: &str = env!("CARGO_PKG_REPOSITORY");
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// The program looks by itself every six hours at most.
const PAUSE: i64 = 6 * 60 * 60;
/// Given to the new version, which starts while the old one still runs.
pub const FLAG: &str = "--updated";
/// Where the .deb package puts the program.
const PACKAGED: &str = "/usr/bin/twin-panel";
const BLUE: Color32 = Color32::from_rgb(0, 103, 192);

// The settings, kept beside those of the settings window: "1" = do not look at start, the time of the
// last look (Unix seconds) and the newer version it found.
const OFF: &str = "update.aus";
const LAST: &str = "update.zuletzt";
const FOUND: &str = "update.neu";

/// A version that can be installed on this system.
#[derive(Clone, Debug, PartialEq)]
struct Release {
    version: String,
    date: String,
    url: String,
    /// "sha256:…", which GitHub works out when a file is uploaded
    digest: String,
    size: u64,
    /// what is new in it
    notes: String,
}

/// The state kept while the program runs.
#[derive(Default)]
pub struct State {
    pub begun: bool,
    rx: Option<mpsc::Receiver<Result<Option<String>, String>>>,
}

/// What a download shows and what ends it.
struct Watch<'a> {
    stop: &'a super::tools::Stop,
    note: &'a Mutex<String>,
}

/// How this program got here.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// a file of the person, which the program replaces itself
    Own,
    Deb,
    Rpm,
}

fn file_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Own if cfg!(windows) => "Twin-Panel.exe",
        Kind::Own => "Twin-Panel-Linux-x86_64.tar.gz",
        Kind::Deb => "Twin-Panel-Linux-amd64.deb",
        Kind::Rpm => "Twin-Panel-Linux-x86_64.rpm",
    }
}

fn kind_of(exe: &Path) -> Kind {
    if !cfg!(target_os = "linux") || exe != Path::new(PACKAGED) {
        return Kind::Own;
    }
    // Debian can have this program too, but there it knows of no package
    match Command::new("rpm").arg("-qf").arg(exe).output() {
        Ok(o) if o.status.success() => Kind::Rpm,
        _ => Kind::Deb,
    }
}

fn due(last: i64, now: i64) -> bool {
    // a last look in the future means the clock was wrong once
    !(0..PAUSE).contains(&(now - last))
}

fn newer(version: &str, than: &str) -> bool {
    let parts = |v: &str| -> Option<Vec<u32>> {
        let t: Vec<u32> = v.trim_start_matches('v').split('.').map(|t| t.parse().ok()).collect::<Option<_>>()?;
        (t.len() == 3).then_some(t)
    };
    matches!((parts(version), parts(than)), (Some(a), Some(b)) if a > b)
}

/// The version a release stands for, with the file `name` of it; None when it has no such file.
fn release(v: &Value, name: &str) -> Option<Release> {
    let text = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_string();
    let file = v["assets"].as_array()?.iter().find(|a| a["name"] == name)?;
    let date = chrono::DateTime::parse_from_rfc3339(v["published_at"].as_str().unwrap_or_default());
    Some(Release {
        version: v["tag_name"].as_str()?.trim_start_matches('v').to_string(),
        date: date.map(|d| d.format("%d.%m.%Y").to_string()).unwrap_or_default(),
        url: text(file, "browser_download_url"),
        digest: text(file, "digest"),
        size: file["size"].as_u64().unwrap_or(0),
        notes: written(&text(v, "body")),
    })
}

fn get(de: bool, url: &str, minutes: u64, size: u64, watch: Option<&Watch>) -> Result<Vec<u8>, String> {
    use ureq::tls::{RootCerts, TlsConfig};
    // the system's certificates, or it fails behind virus scanners that read HTTPS
    let tls = TlsConfig::builder()
        .root_certs(RootCerts::PlatformVerifier)
        .unversioned_rustls_crypto_provider(crate::ftp::crypto())
        .build();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .timeout_global(Some(Duration::from_secs(minutes * 60)))
        .user_agent(concat!("TwinPanel/", env!("CARGO_PKG_VERSION")))
        .tls_config(tls)
        .build()
        .into();
    let mut answer = agent.get(url).call().map_err(|e| match e {
        ureq::Error::StatusCode(404) => {
            tr(de, "Es ist noch keine Version veröffentlicht.", "No version has been published yet.").to_string()
        }
        ureq::Error::StatusCode(403 | 429) => tr(
            de,
            "GitHub nimmt gerade keine Anfragen an. Bitte später noch einmal versuchen.",
            "GitHub takes no requests at the moment. Please try again later.",
        )
        .into(),
        e => {
            let text = tr(
                de,
                "Keine Verbindung zu GitHub. Ist der Computer mit dem Internet verbunden?",
                "No connection to GitHub. Is the computer connected to the internet?",
            );
            format!("{text} ({e})")
        }
    })?;
    let cut = |e: io::Error| format!("{} {e}", tr(de, "Der Download wurde unterbrochen:", "The download broke off:"));
    let mut body = answer.body_mut().with_config().limit(200 << 20).reader();
    let (mut data, mut part) = (Vec::new(), vec![0; 1 << 16]);
    loop {
        let n = body.read(&mut part).map_err(cut)?;
        if n == 0 {
            return Ok(data);
        }
        data.extend_from_slice(&part[..n]);
        let Some(w) = watch else { continue };
        if w.stop.load(Ordering::Relaxed) {
            return Err(tr(de, "Abgebrochen. Es wurde nichts verändert.", "Cancelled. Nothing was changed.").into());
        }
        if let Ok(mut note) = w.note.lock() {
            let mb = |b: u64| format!("{:.1}", b as f64 / 1048576.0).replace('.', tr(de, ",", "."));
            *note = format!("{} / {} MB", mb(data.len() as u64), mb(size));
        }
    }
}

fn github(de: bool, what: &str) -> Result<Value, String> {
    let url = format!("{}/{what}", REPO.replace("https://github.com/", "https://api.github.com/repos/"));
    serde_json::from_slice(&get(de, &url, 1, 0, None)?)
        .map_err(|e| format!("{} {e}", tr(de, "Unerwartete Antwort von GitHub:", "Unexpected answer from GitHub:")))
}

/// The newer version, when there is one.
fn look(de: bool) -> Result<Option<String>, String> {
    let v = github(de, "releases/latest")?;
    let version = v["tag_name"].as_str().unwrap_or_default().trim_start_matches('v').to_string();
    Ok(newer(&version, VERSION).then_some(version))
}

/// All versions for this system, the newest first.
fn versions(de: bool) -> Result<Vec<Release>, String> {
    let name = file_name(std::env::current_exe().map_or(Kind::Own, |e| kind_of(&e)));
    let all = github(de, "releases?per_page=100")?;
    Ok(all.as_array().into_iter().flatten().filter_map(|v| release(v, name)).collect())
}

fn with_ending(p: &Path, ending: &str) -> PathBuf {
    let mut n = p.as_os_str().to_owned();
    n.push(ending);
    n.into()
}

fn sum_ok(data: &[u8], digest: &str) -> bool {
    let is: String = Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect();
    digest.strip_prefix("sha256:").is_some_and(|want| want.eq_ignore_ascii_case(&is))
}

/// Loads the version, checks it and puts it in the place of this program. Returns the file to start.
fn install(de: bool, version: &str, watch: &Watch) -> Result<PathBuf, String> {
    // asked before the swap: Linux names a replaced program "… (deleted)"
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let kind = kind_of(&exe);
    let r = release(&github(de, &format!("releases/tags/v{version}"))?, file_name(kind)).ok_or_else(|| {
        let text = tr(de, "enthält keine Datei für dieses System.", "has no file for this system.");
        format!("Version {version} {text}")
    })?;
    let data = get(de, &r.url, 15, r.size, Some(watch))?;
    if !sum_ok(&data, &r.digest) {
        let text = "Die geladene Datei ist beschädigt. Es wurde nichts verändert.";
        return Err(tr(de, text, "The file loaded is damaged. Nothing was changed.").into());
    }
    if let Ok(mut note) = watch.note.lock() {
        *note = tr(de, "Das Programm startet gleich neu.", "The program starts again in a moment.").into();
    }
    let done = if kind == Kind::Own { replace(&exe, &data) } else { install_package(kind, &data) };
    done.map_err(|e| {
        let text = tr(de, "Das Programm lässt sich nicht austauschen:", "The program cannot be replaced:");
        format!("{text} {e}\n{}", exe.display())
    })?;
    Ok(exe)
}

/// A package belongs to the system: its package manager installs it once the person gave the password.
fn install_package(kind: Kind, data: &[u8]) -> io::Result<()> {
    let (name, line): (_, &[&str]) = match kind {
        // the same on every system with such packages; what the new version needs in addition it names as an error
        // The packages are not signed, which rpm 6 (Fedora) refuses; `install` has checked the sum GitHub gives.
        Kind::Rpm => ("twin-panel.rpm", &["rpm", "-U", "--oldpackage", "--replacepkgs", "--nosignature"]),
        _ => ("twin-panel.deb", &["apt-get", "install", "-y", "--allow-downgrades"]),
    };
    let dir = tempfile::tempdir()?;
    let file = dir.path().join(name);
    std::fs::write(&file, data)?;
    let out = Command::new("pkexec").args(line).arg(&file).output()?;
    if out.status.success() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&out.stderr);
    Err(io::Error::other(text.trim().lines().last().unwrap_or("pkexec").to_string()))
}

fn replace(exe: &Path, data: &[u8]) -> io::Result<()> {
    let (new, old) = (with_ending(exe, ".neu"), with_ending(exe, ".alt"));
    let done = unpack(&new, data).and_then(|()| {
        // the same rights as before; on Linux running it is one of them
        #[cfg(unix)]
        std::fs::set_permissions(&new, std::fs::metadata(exe)?.permissions())?;
        // Windows lets a running file be renamed, but not overwritten
        let _ = std::fs::remove_file(&old);
        std::fs::rename(exe, &old)?;
        std::fs::rename(&new, exe).inspect_err(|_| _ = std::fs::rename(&old, exe))
    });
    done.inspect_err(|_| _ = std::fs::remove_file(&new))
}

#[cfg(windows)]
fn unpack(to: &Path, data: &[u8]) -> io::Result<()> {
    if !data.starts_with(b"MZ") {
        return Err(io::Error::other("not a Windows program"));
    }
    std::fs::write(to, data)
}

#[cfg(unix)]
fn unpack(to: &Path, data: &[u8]) -> io::Result<()> {
    let archive = with_ending(to, ".tar.gz");
    std::fs::write(&archive, data)?;
    let out = Command::new("tar").arg("-xzOf").arg(&archive).arg("bin/twin-panel").output();
    let _ = std::fs::remove_file(&archive);
    let out = out?;
    if !out.status.success() || !out.stdout.starts_with(b"\x7fELF") {
        return Err(io::Error::other("no program in the archive"));
    }
    std::fs::write(to, out.stdout)
}

/// Starts the new version. Virus scanners often hold a fresh file for some seconds. If it does not start at all,
/// the one before comes back, or there would be no program left.
fn start(de: bool, exe: &Path) -> Result<(), String> {
    start_with(exe, 15, Duration::from_secs(1)).map_err(|e| match put_back(exe) {
        Ok(()) => format!("{} ({e})", tr(de, "Die bisherige Version bleibt installiert.", "The version before stays.")),
        Err(b) => {
            let text = tr(de, "Bitte das Programm neu herunterladen.", "Please download the program again.");
            format!("{text} ({e}; {b})")
        }
    })
}

fn put_back(exe: &Path) -> io::Result<()> {
    let old = with_ending(exe, ".alt");
    // without the file before nothing is deleted; the scanner may have taken the new one away already
    std::fs::metadata(&old)?;
    let _ = std::fs::remove_file(exe);
    std::fs::rename(old, exe)
}

fn start_with(exe: &Path, tries: u32, pause: Duration) -> Result<(), String> {
    let mut last = String::new();
    for _ in 0..tries {
        match Command::new(exe).arg(FLAG).spawn() {
            Ok(mut child) => {
                // if it ends at once with an error, the old window stays open
                let until = Instant::now() + pause * 3;
                while Instant::now() < until {
                    match child.try_wait() {
                        Ok(Some(end)) if !end.success() => return Err(end.to_string()),
                        Ok(Some(_)) => break,
                        _ => std::thread::sleep(Duration::from_millis(20)),
                    }
                }
                return Ok(());
            }
            Err(e) => last = e.to_string(),
        }
        std::thread::sleep(pause);
    }
    Err(last)
}

/// Up to 0.4.1 the setup put the icon beside the program, where the shortcuts still look for it, and an update
/// replaces the program only. Any other icon.ico stays as it is.
#[cfg(windows)]
fn renew_icon(exe: &Path) {
    let file = exe.with_file_name("icon.ico");
    let old = "sha256:1631b1bd725270fc5ddfb904ed6b6d6f03ccd1b591b40b13133959f5e4a28fd5";
    if std::fs::read(&file).is_ok_and(|data| sum_ok(&data, old))
        && std::fs::write(&file, include_bytes!("../packaging/icon.ico")).is_ok()
    {
        super::sys::assoc_changed(); // Explorer draws its icons anew
    }
}

/// Removes the program file before; right after the new start it can still be held for a moment.
fn clean_up() {
    let Ok(exe) = std::env::current_exe() else { return };
    #[cfg(windows)]
    renew_icon(&exe);
    let old = with_ending(&exe, ".alt");
    if old.exists() {
        std::thread::spawn(move || {
            for _ in 0..20 {
                if std::fs::remove_file(&old).is_ok() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        });
    }
}

impl App {
    /// The newer version found last, for the button in the menu bar.
    pub fn update_found(&self) -> Option<&str> {
        Some(self.set.free(FOUND)).filter(|v| newer(v, VERSION))
    }

    /// Looks for an update once after the start, unseen, and takes in what it found.
    pub fn update_frame(&mut self, ctx: &egui::Context) {
        // the tests never go to the internet, and what someone built from the source is not offered the released program
        if self.shot.is_some() || cfg!(test) || VERSION == "0.0.0" {
            return;
        }
        let now = chrono::Utc::now().timestamp();
        if !std::mem::replace(&mut self.x.update.begun, true) {
            clean_up();
            if self.set.free(OFF) != "1" && due(self.set.free(LAST).parse().unwrap_or(0), now) {
                let ((tx, rx), de, ctx) = (mpsc::channel(), self.de, ctx.clone());
                self.x.update.rx = Some(rx);
                std::thread::spawn(move || {
                    let _ = tx.send(look(de));
                    ctx.request_repaint();
                });
            }
        }
        // without the internet the start must not begin with an error
        if let Some(found) = self.x.update.rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.x.update.rx = None;
            if let Ok(v) = found {
                self.update_note(v);
            }
        }
    }

    fn update_note(&mut self, found: Option<String>) {
        self.set.set_free(LAST, &chrono::Utc::now().timestamp().to_string());
        self.set.set_free(FOUND, found.as_deref().unwrap_or_default());
        self.save_conf();
    }

    /// 0 looks for an update, 1 offers all versions, 2 shows on the web what is new.
    pub fn update_cmd(&mut self, what: u8) {
        let de = self.de;
        match what {
            0 => self.spawn(tr(de, "Suche nach Updates", "Looking for updates"), move |_, _| match look(de) {
                Ok(v) => Out::Then(Box::new(move |app| app.update_answer(v))),
                Err(e) => Out::Msg("Update".into(), e, false),
            }),
            1 => self.spawn(tr(de, "Versionen laden", "Loading the versions"), move |_, _| match versions(de) {
                Ok(v) => Out::Then(Box::new(move |app| app.tool(Versions(v)))),
                Err(e) => Out::Msg("Update".into(), e, false),
            }),
            _ => self.web(&format!("{REPO}/releases")),
        }
    }

    fn update_answer(&mut self, found: Option<String>) {
        self.update_note(found.clone());
        match found {
            Some(v) => self.tool(Fresh(v, News::Unasked)),
            None => {
                let text = tr(self.de, "ist die neueste.", "is the newest one.");
                self.info(tr(self.de, "Alles aktuell", "Up to date"), format!("Version {VERSION} {text}"));
            }
        }
    }

    pub fn update_open(&mut self) {
        if let Some(v) = self.update_found().map(str::to_string) {
            self.tool(Fresh(v, News::Unasked));
        }
    }

    fn update_install(&mut self, version: String) {
        let de = self.de;
        if self.job.is_some() || !self.bg.is_empty() || !self.x.checks_bg.is_empty() || !self.x.ftp_bg.is_empty() {
            let text = "Im Hintergrund wird noch gearbeitet. Bitte danach noch einmal versuchen.";
            return self
                .info("Update", tr(de, text, "Work is still going on in the background. Please try again after it."));
        }
        let title = format!("{} {version}", tr(de, "Installiere Version", "Installing version"));
        self.spawn(&title, move |stop, note| match install(de, &version, &Watch { stop, note }) {
            Ok(exe) => Out::Then(Box::new(move |app| app.update_start(exe, &version))),
            Err(e) => Out::Msg(tr(de, "Nicht installiert", "Not installed").into(), e, false),
        });
    }

    fn update_start(&mut self, exe: PathBuf, version: &str) {
        let de = self.de;
        // saved before the start, so that the new version reads the latest state
        self.save_conf();
        if newer(folder::SINCE, version) && self.shot.is_none() {
            if let Err(e) = folder::leave() {
                let text = "Die frühere Version findet die Einstellungen nicht:";
                self.error(format!("{} {e}", tr(de, text, "The earlier version does not find the settings:")));
            }
        }
        self.spawn(tr(de, "Das Programm startet neu", "The program starts again"), move |_, _| match start(de, &exe) {
            Ok(()) => Out::Then(Box::new(|app| app.todo.push(Cmd::Exit))),
            Err(e) => Out::Msg(tr(de, "Nicht gestartet", "Not started").into(), e, false),
        });
    }

    /// Whether the program looks for updates by itself.
    fn update_at_start(&mut self, on: bool) {
        if on != (self.set.free(OFF) != "1") {
            self.set.set_free(OFF, if on { "" } else { "1" });
            self.save_conf();
        }
    }

    fn web(&mut self, url: &str) {
        if self.shot.is_none() {
            if let Err(e) = open::that_detached(url) {
                self.error(e);
            }
        }
    }
}

fn heading(text: &str) -> egui::RichText {
    egui::RichText::new(text).size(20.0).strong()
}

/// The button Enter presses.
fn main_button(ui: &mut egui::Ui, text: &str) -> bool {
    let text = egui::RichText::new(text).color(Color32::WHITE);
    ui.add(egui::Button::new(text).fill(BLUE).min_size(vec2(110.0, 26.0))).clicked()
}

fn button(ui: &mut egui::Ui, text: &str) -> bool {
    ui.add(egui::Button::new(text).min_size(vec2(90.0, 26.0))).clicked()
}

fn window(ctx: &egui::Context, width: f32, add: impl FnOnce(&mut egui::Ui)) -> bool {
    let frame = egui::Frame::popup(&ctx.global_style()).inner_margin(20.0);
    let r = egui::Modal::new(egui::Id::unique("update"))
        .frame(frame)
        .backdrop_color(Color32::from_black_alpha(40))
        .show(ctx, |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 6.0;
            add(ui);
        });
    !r.should_close()
}

/// The part of a release text a person wrote; the list of changes GitHub adds below it is for developers.
fn written(body: &str) -> String {
    let own = |l: &&str| !l.starts_with("## What's Changed") && !l.starts_with("**Full Changelog**");
    body.lines().map(str::trim_end).take_while(own).collect::<Vec<_>>().join("\n").trim().to_string()
}

/// A line of such a text as it is read: `**` turns bold on and off, and of a link only its words stay.
fn spans(line: &str) -> Vec<(String, bool)> {
    let mut plain = String::new();
    let mut rest = line;
    while let Some((before, tail)) = rest.split_once('[') {
        plain += before;
        match tail.split_once("](").and_then(|(words, t)| Some((words, t.split_once(')')?.1))) {
            Some((words, after)) => (plain, rest) = (plain + words, after),
            None => (plain, rest) = (plain + "[", tail),
        }
    }
    plain += rest;
    let parts = plain.split("**").enumerate().map(|(n, s)| (s.replace('`', ""), n % 2 == 1));
    parts.filter(|p| !p.0.is_empty()).collect()
}

fn text_line(ui: &mut egui::Ui, line: &str) {
    // there is no bold font; the colour of the headings in the settings stands for it
    let strong = if ui.visuals().dark_mode { ui.visuals().hyperlink_color } else { super::more::BLUE };
    let plain = ui.visuals().text_color();
    let mut job = egui::text::LayoutJob::default();
    for (s, bold) in spans(line) {
        let font = egui::TextStyle::Body.resolve(ui.style());
        job.append(&s, 0.0, egui::TextFormat::simple(font, if bold { strong } else { plain }));
    }
    ui.add(egui::Label::new(job).wrap());
}

/// The text of a release: headings, points and paragraphs.
fn notes_ui(ui: &mut egui::Ui, text: &str) {
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            ui.add_space(4.0);
        } else if line.starts_with('#') {
            ui.label(egui::RichText::new(line.trim_start_matches('#').trim()).size(15.0).strong());
        } else if let Some(point) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            ui.horizontal_top(|ui| {
                ui.label("•");
                text_line(ui, point);
            });
        } else {
            text_line(ui, line);
        }
    }
}

/// What the versions after this one brought.
enum News {
    Unasked,
    Loading(mpsc::Receiver<Result<Vec<Release>, String>>),
    There(Vec<Release>),
    None(String),
}

/// A newer version is there.
struct Fresh(String, News);

impl Fresh {
    /// Loads the texts beside the window, so that it is there at once.
    fn load(&mut self, de: bool, ctx: &egui::Context) {
        match &self.1 {
            News::Unasked => {
                let ((tx, rx), ctx) = (mpsc::channel(), ctx.clone());
                self.1 = News::Loading(rx);
                std::thread::spawn(move || {
                    let _ = tx.send(versions(de));
                    ctx.request_repaint();
                });
            }
            News::Loading(rx) => match rx.try_recv() {
                Ok(Ok(all)) => self.1 = News::of(all, de),
                Ok(Err(e)) => self.1 = News::None(e),
                Err(_) => {}
            },
            _ => {}
        }
    }

    fn news_ui(&self, ui: &mut egui::Ui, de: bool) {
        let frame = egui::Frame::new()
            .fill(super::more::pal().paper)
            .stroke(egui::Stroke::new(1.0, super::more::pal().soft))
            .corner_radius(4.0)
            .inner_margin(12.0);
        frame.show(ui, |ui| {
            egui::ScrollArea::vertical().max_height(230.0).auto_shrink([false, true]).show(ui, |ui| match &self.1 {
                News::There(all) => {
                    for (n, r) in all.iter().enumerate() {
                        ui.add_space(12.0 * n.min(1) as f32);
                        if !r.notes.starts_with('#') {
                            notes_ui(ui, &format!("## {} {}", tr(de, "Neu in", "New in"), r.version));
                        }
                        notes_ui(ui, &r.notes);
                    }
                }
                News::None(why) => {
                    ui.weak(why);
                }
                _ => {
                    ui.weak(tr(de, "Neuerungen werden geladen …", "Loading what is new …"));
                }
            });
        });
    }
}

impl News {
    /// Someone who left out some versions sees the news of all of them.
    fn of(all: Vec<Release>, de: bool) -> News {
        let v: Vec<_> = all.into_iter().filter(|r| newer(&r.version, VERSION) && !r.notes.is_empty()).collect();
        if v.is_empty() {
            return News::None(
                tr(de, "Zu dieser Version gibt es keine Beschreibung.", "This version has no description.").into(),
            );
        }
        News::There(v)
    }
}

impl form::Tool for Fresh {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        // the tests never go to the internet
        if app.shot.is_none() {
            self.load(app.de, ctx);
        }
        let (de, mut go, mut later, mut news) = (app.de, enter, false, false);
        let open = window(ctx, 480.0, |ui| {
            ui.label(heading(&format!("Version {} {}", self.0, tr(de, "ist da", "is here"))));
            ui.label(format!("{} {VERSION}.", tr(de, "Installiert ist Version", "Installed is version")));
            ui.add_space(2.0);
            self.news_ui(ui, de);
            ui.add_space(2.0);
            let text = tr(
                de,
                "Das Programm lädt die neue Version und startet dann von selbst neu. Alle Einstellungen bleiben erhalten.",
                "The program loads the new version and then starts again by itself. All settings are kept.",
            );
            ui.label(text);
            super::more::buttons(ui, |ui| {
                go |= main_button(ui, tr(de, "Jetzt installieren", "Install now"));
                later = button(ui, tr(de, "Später", "Later"));
                if matches!(self.1, News::None(_)) {
                    news = button(ui, tr(de, "Auf GitHub ansehen", "Look on GitHub"));
                }
            });
        });
        if news {
            app.update_cmd(2);
        }
        if go && open {
            app.update_install(self.0.clone());
        }
        open && !go && !later
    }
}

/// All versions, to go back to an older one.
struct Versions(Vec<Release>);

impl form::Tool for Versions {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        let (de, mut close, mut pick) = (app.de, enter, None);
        let open = window(ctx, 420.0, |ui| {
            ui.label(heading(tr(de, "Andere Version installieren", "Install another version")));
            ui.label(tr(
                de,
                "Macht eine neue Version Probleme, lässt sich hier eine frühere installieren. Alle Einstellungen bleiben erhalten.",
                "If a new version causes trouble, an earlier one can be installed here. All settings are kept.",
            ));
            ui.add_space(6.0);
            egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                egui::Grid::new("versions").num_columns(3).striped(true).spacing([32.0, 8.0]).show(ui, |ui| {
                    for r in &self.0 {
                        ui.strong(&r.version);
                        ui.label(&r.date);
                        if r.version == VERSION {
                            ui.label(tr(de, "ist installiert", "is installed"));
                        } else if button(ui, tr(de, "Installieren", "Install")) {
                            pick = Some(r.version.clone());
                        }
                        ui.end_row();
                    }
                });
            });
            super::more::buttons(ui, |ui| close |= main_button(ui, tr(de, "Abbrechen", "Cancel")));
        });
        let picked = pick.is_some();
        if let Some(v) = pick {
            app.update_install(v);
        }
        open && !close && !picked
    }
}

/// The window about the program.
#[derive(Default)]
pub struct About(Option<egui::TextureHandle>);

impl About {
    fn icon(&mut self, ctx: &egui::Context) -> egui::TextureId {
        let load = || {
            let i = super::app_icon();
            let size = [i.width as usize, i.height as usize];
            ctx.load_texture("about", egui::ColorImage::from_rgba_unmultiplied(size, &i.rgba), Default::default())
        };
        self.0.get_or_insert_with(load).id()
    }
}

/// Who made the program, where its source is and under which terms. Returns the address clicked.
fn facts(ui: &mut egui::Ui, de: bool) -> Option<String> {
    let mut link = None;
    egui::Grid::new("about").num_columns(2).spacing([20.0, 6.0]).show(ui, |ui| {
        for (what, text, url) in [
            (tr(de, "Entwickelt von", "Made by"), "DcBexter", "https://github.com/DcBexter".to_string()),
            (tr(de, "Quelltext", "Source code"), REPO, REPO.to_string()),
            (tr(de, "Fehler melden", "Report a bug"), tr(de, "Auf GitHub", "On GitHub"), format!("{REPO}/issues")),
            (
                tr(de, "Bibliotheken", "Libraries"),
                tr(de, "Lizenztexte herunterladen", "Download the licence texts"),
                format!("{REPO}/releases/download/v{VERSION}/LIZENZEN.txt"),
            ),
        ] {
            ui.label(what);
            if ui.link(text).clicked() {
                link = Some(url);
            }
            ui.end_row();
        }
        ui.label(tr(de, "Lizenz", "Licence"));
        ui.label("MIT, Open Source");
        ui.end_row();
    });
    link
}

impl form::Tool for About {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        let (de, icon) = (app.de, self.icon(ctx));
        let (mut close, mut run, mut link) = (enter, None, None);
        let mut looks = app.set.free(OFF) != "1";
        let open = window(ctx, 460.0, |ui| {
            ui.horizontal(|ui| {
                ui.image((icon, vec2(64.0, 64.0)));
                ui.add_space(6.0);
                ui.vertical(|ui| {
                    ui.add_space(8.0);
                    ui.label(heading("Twin Panel").size(25.0));
                    ui.label(format!("Version {VERSION}"));
                });
            });
            ui.add_space(6.0);
            let text = "Dateimanager mit zwei Fenstern für Windows und Linux.";
            ui.label(tr(de, text, "File manager with two panels for Windows and Linux."));
            ui.add_space(4.0);
            link = facts(ui, de);
            ui.add_space(4.0);
            ui.label(tr(
                de,
                "Jeder darf das Programm kostenlos benutzen, verändern und weitergeben. Es gibt keine Gewähr.",
                "Everyone may use, change and pass on the program free of charge. There is no warranty.",
            ));
            ui.collapsing(tr(de, "Lizenztext anzeigen", "Show the licence text"), |ui| {
                egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| ui.label(include_str!("../LICENSE")));
            });
            let text = "Beim Start nach Updates suchen (höchstens alle 6 Stunden)";
            ui.checkbox(&mut looks, tr(de, text, "Look for updates at start (every 6 hours at most)"));
            super::more::buttons(ui, |ui| {
                close |= main_button(ui, tr(de, "Schließen", "Close"));
                let look = button(ui, tr(de, "Nach Updates suchen", "Look for updates")).then_some(0);
                run = button(ui, tr(de, "Andere Version …", "Another version …")).then_some(1).or(look);
            });
        });
        app.update_at_start(looks);
        if let Some(url) = link {
            app.web(&url);
        }
        if let Some(n) = run {
            app.update_cmd(n);
        }
        open && !close && run.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::e2e::{Rig, NONE};
    use crate::{Dlg, Key};
    use egui::accesskit::Role;

    fn temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("twin-panel-{name}-{}", std::process::id()))
    }

    #[test]
    fn versions_and_pause() {
        assert!(newer("v1.10.0", "1.9.9") && newer("2.0.0", "1.9.9"));
        for old in ["v1.0.0", "1.0.1", "v1.0", "abc", "", "v2.0.0-beta.1"] {
            assert!(!newer(old, "1.0.1"), "{old}");
        }
        assert!(due(0, 1_800_000_000) && !due(1000, 1000 + PAUSE - 1) && due(1000, 1000 + PAUSE) && due(2000, 1000));
    }

    #[cfg(windows)]
    #[test]
    fn a_foreign_icon_beside_the_program_stays() {
        let dir = tempfile::tempdir().unwrap();
        let (exe, file) = (dir.path().join("Twin Panel.exe"), dir.path().join("icon.ico"));
        renew_icon(&exe);
        assert!(!file.exists());
        std::fs::write(&file, "mine").unwrap();
        renew_icon(&exe);
        assert_eq!(std::fs::read(&file).unwrap(), b"mine");
    }

    #[test]
    fn a_release_needs_the_file_for_this_system() {
        let v = serde_json::json!({ "tag_name": "v0.3.0", "published_at": "2027-01-02T10:00:00Z", "assets": [
            { "name": "Twin-Panel.exe", "browser_download_url": "https://x/y", "digest": "sha256:ab", "size": 5 },
        ] });
        let r = release(&v, "Twin-Panel.exe").unwrap();
        assert_eq!((r.version.as_str(), r.date.as_str(), r.size), ("0.3.0", "02.01.2027", 5));
        assert_eq!(release(&v, "Twin-Panel-Linux-amd64.deb"), None);
        assert_eq!(release(&serde_json::json!({ "message": "Not Found" }), "Twin-Panel.exe"), None);
    }

    #[test]
    fn the_text_of_a_release_is_read_without_its_signs() {
        let body = "## Neu\r\n\r\n- **A:** b\r\n\r\n## What's Changed\r\n* x by @y";
        assert_eq!(written(body), "## Neu\n\n- **A:** b");
        assert_eq!(written("**Full Changelog**: https://x"), "");
        let s = |t: &str, bold| (t.to_string(), bold);
        assert_eq!(spans("**A:** `b` [c](https://x), [d"), [s("A:", true), s(" b c, [d", false)]);
    }

    #[test]
    fn only_with_the_right_sum() {
        let want = "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(sum_ok(b"abc", want));
        assert!(!sum_ok(b"abd", want) && !sum_ok(b"abc", "") && !sum_ok(b"abc", "sha256:"));
    }

    #[test]
    fn a_failure_leaves_the_program_alone() {
        let exe = temp("update");
        std::fs::write(&exe, "old").unwrap();
        assert!(replace(&exe, b"<html>").is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), b"old");
        assert!(!with_ending(&exe, ".neu").exists());
        std::fs::remove_file(&exe).unwrap();
    }

    #[test]
    fn a_failed_start_is_told() {
        assert!(start_with(Path::new("no-such-twin-panel"), 2, Duration::ZERO).is_err());
        // starts, but ends at once with an error
        let bad = if cfg!(windows) { "where.exe" } else { "false" };
        // a busy computer may take its time; the wait ends as soon as the program does
        assert!(start_with(Path::new(bad), 1, Duration::from_secs(10)).is_err());
    }

    #[test]
    fn the_version_before_comes_back() {
        let exe = temp("back");
        std::fs::write(&exe, "new").unwrap();
        assert!(put_back(&exe).is_err() && exe.exists());
        for new_there in [true, false] {
            std::fs::write(with_ending(&exe, ".alt"), "old").unwrap();
            if !new_there {
                std::fs::remove_file(&exe).unwrap();
            }
            put_back(&exe).unwrap();
            assert_eq!(std::fs::read(&exe).unwrap(), b"old");
        }
        std::fs::remove_file(&exe).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn swapping_keeps_the_old_file() {
        let exe = temp("swap");
        std::fs::write(&exe, "old").unwrap();
        replace(&exe, b"MZ new").unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ new");
        put_back(&exe).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"old");
        std::fs::remove_file(&exe).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn swapping_keeps_the_rights() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp("swap");
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let exe = dir.join("bin/twin-panel");
        std::fs::write(&exe, b"\x7fELF new").unwrap();
        let archive = Command::new("tar").arg("-czC").arg(&dir).arg("bin").output().unwrap().stdout;
        std::fs::write(&exe, "old").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).unwrap();
        replace(&exe, &archive).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"\x7fELF new");
        assert_eq!(std::fs::metadata(&exe).unwrap().permissions().mode() & 0o777, 0o700);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn windows_of_the_update() {
        let mut r = Rig::new("updates", &[]);
        assert!(r.app.update_found().is_none());
        r.app.update_answer(None);
        r.settle();
        assert!(r.said().1.contains(VERSION));
        assert!(r.calm());

        // the found version stays in the menu bar until it is installed
        r.app.update_answer(Some("99.0.0".into()));
        r.settle();
        r.click(Role::Button, "Später", 0);
        assert!(r.calm());
        r.click(Role::Button, "Update 99.0.0", 0);
        assert!(r.sees(Role::Button, "Jetzt installieren"));
        r.key(Key::Escape, NONE);
        assert!(r.calm());

        let old = |v: &str| Release {
            version: v.into(),
            date: "01.01.2027".into(),
            url: String::new(),
            digest: String::new(),
            size: 0,
            notes: String::new(),
        };
        // the window says what is new, in all the versions between
        let new = |v: &str, notes: &str| Release { notes: notes.into(), ..old(v) };
        let all =
            vec![new("99.0.0", "## Neu in 99\n- **Suche:** schneller"), new("98.0.0", "Text"), new("0.0.0", "alt")];
        r.app.tool(Fresh("99.0.0".into(), News::of(all, true)));
        r.settle();
        for t in ["Neu in 99", "Suche: schneller", "Neu in 98.0.0", "Text"] {
            assert!(r.sees(Role::Label, t), "{t}");
        }
        assert!(!r.sees(Role::Label, "alt"));
        r.key(Key::Escape, NONE);
        assert!(matches!(News::of(vec![new("99.0.0", "")], true), News::None(_)));

        r.app.tool(Versions(vec![old(VERSION), old("0.0.1")]));
        r.settle();
        // the one that runs offers no button
        assert_eq!(r.all(Role::Button, "Installieren").len(), 1);
        r.click(Role::Button, "Abbrechen", 0);
        assert!(r.calm());

        r.menu("Hilfe", "Über Twin Panel...");
        assert!(matches!(r.app.dlg, Dlg::Tool(_)));
        assert!(r.sees(Role::Label, &format!("Version {VERSION}")));
        r.click(Role::CheckBox, "Beim Start nach Updates suchen (höchstens alle 6 Stunden)", 0);
        assert_eq!(r.app.set.free(OFF), "1");
        r.click(Role::Button, "Schließen", 0);
        assert!(r.calm());
    }
}
