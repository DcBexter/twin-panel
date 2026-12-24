//! Shares and servers on Linux: `gio mount` (gvfs) connects them, the panel then shows the folder they appear under.
//! The questions of `gio` are answered through its standard input; a password is never part of a command line.
#![cfg(all(unix, not(target_os = "macos")))]

use super::{disks, egui, form, keyring, more, tr, App, Dlg, Out};
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc;
use std::time::Duration;
use zeroize::Zeroizing;

/// Everything needed for one try.
#[derive(Clone, Default)]
struct Login {
    addr: String,
    user: String,
    domain: String,
    pass: Zeroizing<String>,
    /// as a guest, without a name
    anon: bool,
    /// the password goes into the keyring once it has worked
    keep: bool,
    /// the question (an unknown host key) the person said yes to
    agreed: String,
}

/// Why a try ended.
#[derive(Debug, PartialEq)]
enum Fail {
    /// name or password are missing
    Login,
    /// they were not accepted
    Wrong,
    /// the server's question, to be answered by the person
    Ask(String),
    Stopped,
    Other(String),
}

/// The program that does it; the tests have one of their own.
fn gio() -> Command {
    #[cfg(test)]
    let mut c = Command::new(FAKE.with(|f| f.borrow().clone()).expect("no test reaches the real network"));
    #[cfg(not(test))]
    let mut c = Command::new("gio");
    // English questions: they are read below
    c.env("LC_ALL", "C.UTF-8").env("LANGUAGE", "C");
    c
}

#[cfg(test)]
thread_local!(static FAKE: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) });

fn missing(e: io::Error) -> Fail {
    Fail::Other(if e.kind() == io::ErrorKind::NotFound {
        "\"gio\" ist nicht installiert. / \"gio\" is not installed.".into()
    } else {
        e.to_string()
    })
}

/// The answer to the question at the end of `text`; None = no question yet.
fn answer(text: &str, l: &Login) -> Option<Result<String, Fail>> {
    let (before, last) = text.rsplit_once('\n').unwrap_or(("", text));
    let ask = last.trim_start().strip_suffix(": ")?;
    let need = |v: &str| Some(if v.is_empty() { Err(Fail::Login) } else { Ok(v.to_string()) });
    match ask.split(' ').next()? {
        "Password" => need(&l.pass),
        // an empty answer takes what is offered in brackets
        "Domain" => Some(Ok(l.domain.clone())),
        "User" if ask.contains('[') => Some(Ok(l.user.clone())),
        "User" => need(&l.user),
        "Choice" => {
            let q = before.trim().to_string();
            Some(if q == l.agreed { Ok("1".into()) } else { Err(Fail::Ask(q)) })
        }
        _ => None,
    }
}

/// Runs `gio mount` and talks with it until it ends. `stop` ends it at once.
fn talk(mut c: Command, l: &Login, stop: &dyn Fn() -> bool) -> Result<(), Fail> {
    c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().map_err(missing)?;
    let (mut out, mut input) = (child.stdout.take().unwrap(), child.stdin.take().unwrap());
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut b = [0; 1024];
        while let Ok(n @ 1..) = out.read(&mut b) {
            if tx.send(b[..n].to_vec()).is_err() {
                return;
            }
        }
    });
    let (mut all, mut from) = (Vec::new(), 0);
    let res = loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(b) => all.extend(b),
            Err(mpsc::RecvTimeoutError::Timeout) if stop() => break Err(Fail::Stopped),
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break Ok(()),
        }
        let text = String::from_utf8_lossy(&all).into_owned();
        // the same request again: the first answers were not accepted
        if text.matches("Authentication Required").count() > 1 {
            break Err(Fail::Wrong);
        }
        match answer(text.get(from..).unwrap_or(&text), l) {
            None => {}
            Some(Ok(a)) => {
                from = text.len();
                let _ = input.write_all(format!("{a}\n").as_bytes());
            }
            Some(Err(f)) => break Err(f),
        }
    };
    if res.is_err() {
        let _ = child.kill();
    }
    drop(input);
    let end = child.wait_with_output().map_err(|e| Fail::Other(e.to_string()))?;
    res?;
    let e = String::from_utf8_lossy(&end.stderr).trim().to_string();
    if end.status.success() || e.ends_with("already mounted") {
        return Ok(());
    }
    // "gio: smb://nas/x/: what went wrong"
    let line = e.lines().rfind(|l| l.starts_with("gio: ")).unwrap_or(&e);
    Err(Fail::Other(line.split_once("/: ").map_or(line, |x| x.1).trim_start_matches("gio: ").to_string()))
}

fn output(args: &[&str]) -> Result<String, Fail> {
    let out = gio().args(args).stdin(Stdio::null()).output().map_err(missing)?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    Err(Fail::Other(String::from_utf8_lossy(&out.stderr).trim().to_string()))
}

/// Connects an address; the answer is the folder it appears under, where it has one.
fn connect(l: &Login, stop: &dyn Fn() -> bool) -> Result<Option<PathBuf>, Fail> {
    let slot = keyring::slot("net", &l.addr);
    let typed = !l.pass.is_empty();
    // the kept password stays in here: the window could send it to another address
    let mut l = l.clone();
    if !typed && !l.anon {
        l.pass = Zeroizing::new(slot.as_ref().and_then(|s| s.load()).unwrap_or_default());
    }
    let mut c = gio();
    c.arg("mount");
    if l.anon {
        c.arg("-a");
    }
    c.arg(&l.addr);
    talk(c, &l, stop)?;
    if let (true, true, Some(s)) = (l.keep, typed, slot) {
        s.store(&l.addr, &l.pass).map_err(|e| Fail::Other(format!("secret-tool: {e}")))?;
    }
    let info = output(&["info", "-a", "standard::name", &l.addr])?;
    Ok(info.lines().find_map(|l| l.strip_prefix("local path: ")).map(PathBuf::from))
}

/// What lies below an address without a folder: servers of the network or the shares of a server, as (name, address).
fn list(addr: &str) -> Result<Vec<(String, String)>, Fail> {
    let text = output(&["list", "-u", "-a", "standard::display-name,standard::target-uri", addr])?;
    Ok(text.lines().filter_map(entry).collect())
}

fn entry(line: &str) -> Option<(String, String)> {
    let mut f = line.split('\t');
    let (uri, attrs) = (f.next()?, f.nth(2).unwrap_or_default());
    let value = |k: &str| {
        let v = attrs.split_once(&format!("standard::{k}="))?.1;
        Some(v.split_once(" standard::").map_or(v, |x| x.0).to_string())
    };
    let uri = value("target-uri").unwrap_or_else(|| uri.to_string());
    uri.contains("://").then(|| (value("display-name").unwrap_or_else(|| uri.clone()), uri))
}

/// The address as `gio` takes it: "\\server\share" becomes smb://. Err = what is wrong with it.
fn address(text: &str, de: bool) -> Result<String, &'static str> {
    let t = text.trim().replace('\\', "/");
    let t = t.strip_prefix("//").map_or(t.clone(), |s| format!("smb://{s}"));
    let bad = Err(tr(de, "Die Adresse beginnt zum Beispiel mit smb:// oder sftp://", "Start with smb:// or sftp://"));
    let Some((scheme, rest)) = t.split_once("://") else { return bad };
    let known = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
    if !known || rest.is_empty() || rest.starts_with('/') || t.contains(char::is_control) {
        return bad;
    }
    let host = rest.split('/').next().unwrap_or_default();
    if host.rsplit_once('@').is_some_and(|(login, _)| login.contains(':')) {
        return Err(tr(
            de,
            "Das Passwort gehört in sein eigenes Feld, nicht in die Adresse.",
            "The password belongs into its own field, not into the address.",
        ));
    }
    Ok(t)
}

/// The connection window.
struct Win {
    l: Login,
    err: String,
}

pub fn open(app: &mut App) {
    app.tool(Win { l: Login::default(), err: String::new() });
}

impl Win {
    fn body(&mut self, ui: &mut egui::Ui, de: bool, hist: &[String]) {
        ui.label(tr(de, "Adresse, zum Beispiel smb://server/freigabe:", "Address, for example smb://server/share:"));
        form::field(ui, "net", tr(de, "Adresse", "Address"), &mut self.l.addr, hist, 380.0);
        ui.checkbox(&mut self.l.anon, tr(de, "Als Gast, ohne Anmeldung", "As a guest, without a login"));
        ui.add_enabled_ui(!self.l.anon, |ui| {
            egui::Grid::new("net_login").num_columns(2).show(ui, |ui| {
                let fields = [
                    (tr(de, "Benutzername:", "User name:"), &mut self.l.user, false),
                    (tr(de, "Domäne (meist leer):", "Domain (mostly empty):"), &mut self.l.domain, false),
                    (tr(de, "Passwort:", "Password:"), &mut *self.l.pass, true),
                ];
                for (name, text, hide) in fields {
                    ui.label(name);
                    ui.add(egui::TextEdit::singleline(text).password(hide).desired_width(230.0));
                    ui.end_row();
                }
            });
            if keyring::here() {
                let text = tr(de, "Passwort im Schlüsselbund merken", "Keep the password in the keyring");
                ui.checkbox(&mut self.l.keep, text);
            }
        });
        if !self.err.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &self.err);
        }
    }
}

impl form::Tool for Win {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        let de = app.de;
        let hist = form::history(&app.set, "net");
        let (mut ok, mut cancel, mut browse) = (enter, false, false);
        let title = tr(de, "Netzlaufwerk verbinden", "Connect network drive");
        let closed = form::window(ctx, "net", title, 380.0, |ui| {
            self.body(ui, de, &hist);
            more::buttons(ui, |ui| {
                ok |= more::push(ui, "OK");
                browse = ui.button(tr(de, "Durchsuchen ...", "Browse ...")).clicked();
                cancel = more::push(ui, tr(de, "Abbrechen", "Cancel"));
            });
        });
        if closed || cancel {
            return false;
        }
        if browse {
            app.net_browse("network:///".into());
            return false;
        }
        if !ok {
            return true;
        }
        match address(&self.l.addr, de) {
            Ok(a) => {
                form::remember(&mut app.set, "net", &a);
                self.l.addr = a;
                app.net_try(self.l.clone());
                false
            }
            Err(e) => {
                self.err = e.into();
                true
            }
        }
    }
}

impl App {
    /// Tries to connect in the background; the panel goes there, or the window comes back with what is missing.
    fn net_try(&mut self, l: Login) {
        let title = tr(self.de, "Netzlaufwerk verbinden", "Connect network drive");
        #[cfg(test)]
        let fake = FAKE.with(|f| f.borrow().clone());
        self.spawn(title, move |stop, _| {
            #[cfg(test)]
            FAKE.with(|f| *f.borrow_mut() = fake);
            let res = connect(&l, &|| stop.load(Relaxed));
            Out::Then(Box::new(move |app: &mut App| app.net_done(l, res)))
        });
    }

    fn net_done(&mut self, mut l: Login, res: Result<Option<PathBuf>, Fail>) {
        let de = self.de;
        let err = match res {
            Ok(Some(dir)) => {
                self.reload_keep();
                self.go = Some((self.active, dir));
                return;
            }
            // a server without a share has no folder, only shares to choose from
            Ok(None) if l.addr.starts_with("smb://") && l.addr.trim_end_matches('/').matches('/').count() == 2 => {
                return self.net_browse(l.addr)
            }
            Ok(None) => {
                return self.error(tr(
                    de,
                    "Verbunden, aber ohne Ordner. Dafür wird das Paket \"gvfs-fuse\" gebraucht.",
                    "Connected, but without a folder. That needs the package \"gvfs-fuse\".",
                ))
            }
            Err(Fail::Stopped) => return,
            Err(Fail::Ask(text)) => {
                l.agreed = text.clone();
                let yes = move |app: &mut App| app.net_try(l);
                let title = tr(de, "Der Server fragt", "The server asks").into();
                // the answers of the list are Yes and No here
                let lines: Vec<&str> = text.lines().filter(|t| !t.starts_with('[')).collect();
                let text = format!("{}\n\n{}", lines.join("\n"), tr(de, "Trotzdem verbinden?", "Connect anyway?"));
                self.dlg = Dlg::Confirm { title, text, yes: Some(Box::new(yes)) };
                return;
            }
            Err(Fail::Login) => tr(de, "Der Server verlangt eine Anmeldung.", "The server wants a login.").into(),
            Err(Fail::Wrong) => tr(de, "Name oder Passwort ist falsch.", "The name or the password is wrong.").into(),
            Err(Fail::Other(e)) => e,
        };
        self.tool(Win { l, err });
    }

    /// Lists the servers of the network, or the shares of a server, to choose from.
    pub fn net_browse(&mut self, addr: String) {
        let de = self.de;
        let title = tr(de, "Netzwerk durchsuchen", "Browse the network");
        #[cfg(test)]
        let fake = FAKE.with(|f| f.borrow().clone());
        self.spawn(title, move |_, _| {
            #[cfg(test)]
            FAKE.with(|f| *f.borrow_mut() = fake);
            match list(&addr) {
                Err(Fail::Other(e)) => Out::Err(e),
                Err(e) => Out::Err(format!("{e:?}")),
                Ok(all) if all.is_empty() => Out::Err(tr(de, "Nichts gefunden.", "Nothing found.").into()),
                Ok(all) => Out::Then(Box::new(move |app: &mut App| {
                    let (names, uris): (Vec<String>, Vec<String>) = all.into_iter().unzip();
                    app.choose(title, names, move |app, n| match address(&uris[n], app.de) {
                        Ok(addr) => app.net_try(Login { addr, ..Default::default() }),
                        // a group of servers ("smb-network:///") only holds more of them
                        Err(_) => app.net_browse(uris[n].clone()),
                    });
                })),
            }
        });
    }

    /// The connected shares, to choose the one that goes.
    pub fn net_leave(&mut self) {
        let de = self.de;
        let dirs: Vec<PathBuf> = self.drives.iter().filter(|d| disks::is_share(d)).cloned().collect();
        if dirs.is_empty() {
            return self.error(tr(de, "Es ist kein Netzlaufwerk verbunden.", "No network drive is connected."));
        }
        let names = dirs.iter().map(|d| disks::share_label(d).unwrap_or_else(|| d.display().to_string())).collect();
        let title = tr(de, "Netzlaufwerk trennen", "Disconnect network drive");
        self.choose(title, names, move |app, n| app.disk_unmount(&dirs[n], false));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::e2e::*;
    use egui::Role;
    use std::path::Path;

    /// The questions of the real program (GLib 2.88), asked by a script.
    const GIO: &str = r#"#!/bin/sh
d=$(dirname "$0")
echo "$*" >> "$d/calls"
case "$1" in
info) [ -e "$d/up" ] && printf 'name: x\nlocal path: %s\n' "$d/share"; exit 0;;
list) printf 'smb://nas/a%%20b\t0\t(shortcut)\tstandard::display-name=a b standard::target-uri=smb://nas/a%%20b/\n'; exit 0;;
esac
for a; do :; done
case "$a" in
*nokey*) printf 'Identity unknown\nIt is ab:cd.\n[1] Log In Anyway\n[2] Cancel Login\nChoice: '; read c; [ "$c" = 1 ] || exit 2;;
*closed*) echo "gio: $a: Connection refused" >&2; exit 2;;
*srv*) exit 0;;
esac
[ "$2" = -a ] && { touch "$d/up"; exit 0; }
while :; do
 printf 'Authentication Required\nEnter user and password for "nas":\nUser [me]: '; read u
 printf 'Domain [WORKGROUP]: '; read w
 printf 'Password: '; read p; echo
 [ "$u/$w/$p" = "eva//ge heim" ] && { touch "$d/up"; exit 0; }
done
"#;

    fn fake(dir: &Path) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(dir.join("share")).unwrap();
        std::fs::write(dir.join("gio"), GIO).unwrap();
        std::fs::set_permissions(dir.join("gio"), std::fs::Permissions::from_mode(0o755)).unwrap();
        FAKE.with(|f| *f.borrow_mut() = Some(dir.join("gio")));
    }

    #[test]
    fn talks_with_gio() {
        let t = tempfile::tempdir().unwrap();
        fake(t.path());
        let no = || false;
        let login = |addr: &str, user: &str, pass: &str| Login {
            addr: addr.into(),
            user: user.into(),
            pass: Zeroizing::new(pass.into()),
            ..Default::default()
        };
        let go = |l: Login| connect(&l, &no);
        assert_eq!(go(login("smb://nas/x", "", "")), Err(Fail::Login));
        assert_eq!(go(login("smb://nas/x", "eva", "wrong")), Err(Fail::Wrong));
        assert_eq!(go(login("smb://closed/", "", "")), Err(Fail::Other("Connection refused".into())));
        let mut l = login("sftp://nokey/", "eva", "ge heim");
        let Err(Fail::Ask(q)) = connect(&l, &no) else { panic!() };
        assert!(q.starts_with("Identity unknown"));
        l.agreed = q;
        assert_eq!(connect(&l, &no), Ok(Some(t.path().join("share"))));
        // the keyring keeps a password that worked and gives it back for the same address
        keyring::fake(t.path());
        l.keep = true;
        connect(&l, &no).unwrap();
        l.pass = Zeroizing::default();
        assert!(connect(&l, &no).is_ok());
        keyring::FAKE.with(|f| *f.borrow_mut() = None);
        // stopped while it waits, and never with a password among its arguments
        std::fs::write(t.path().join("gio"), "#!/bin/sh\nexec sleep 60\n").unwrap();
        assert_eq!(connect(&l, &|| true), Err(Fail::Stopped));
        assert!(!std::fs::read_to_string(t.path().join("calls")).unwrap().contains("heim"));
    }

    #[test]
    fn addresses_of_servers() {
        assert_eq!(address(r"\\nas\photos ", true).unwrap(), "smb://nas/photos");
        assert_eq!(address("sftp://me@box/", true).unwrap(), "sftp://me@box/");
        for bad in ["", "-u", "nas/x", "smb://", "network:///x", "smb://me:secret@nas/x", "--x://y"] {
            assert!(address(bad, true).is_err(), "{bad}");
        }
        let e = entry("network:///x\t0\t(shortcut)\tstandard::display-name=My NAS").unwrap();
        assert_eq!(e, ("My NAS".into(), "network:///x".into()));
    }

    #[test]
    fn a_share_is_chosen_and_opened() {
        let mut r = Rig::new("net", &[("net/share/hello.txt", "x")]);
        fake(&r.p("net"));
        r.menu("Netz", "Netzlaufwerke verbinden...");
        r.fill(0, "nas");
        r.click(Role::Button, "OK", 0);
        assert!(r.sees(Role::Label, "Die Adresse beginnt zum Beispiel mit smb:// oder sftp://"));
        // the server itself has no folder: its shares are offered
        r.fill(0, "smb://srv/");
        r.click(Role::Button, "OK", 0);
        r.wait();
        r.wait();
        assert!(matches!(&r.app.dlg, Dlg::Choice { options, .. } if options == &["a b"]));
        r.click(Role::Button, "a b", 0);
        r.wait();
        assert!(r.sees(Role::Label, "Der Server verlangt eine Anmeldung."));
        r.fill(1, "eva");
        r.fill(3, "ge heim");
        r.click(Role::Button, "OK", 0);
        r.wait();
        r.settle();
        assert_eq!(r.app.panels[0].dir, r.p("net/share"));
        assert!(r.calm() && r.app.panels[0].entries.iter().any(|e| e.name == "hello.txt"));
    }

    /// By hand, in a session of its own: TWIN_NET=ftp://127.0.0.1:2121/ with user "me" and password "geheim".
    #[test]
    #[ignore = "needs a real gvfs and a server"]
    fn real_gio() {
        let Ok(addr) = std::env::var("TWIN_NET") else { return };
        FAKE.with(|f| *f.borrow_mut() = Some("gio".into()));
        let mut l = Login { addr, ..Default::default() };
        assert_eq!(connect(&l, &|| false), Err(Fail::Login));
        (l.user, l.pass) = ("me".into(), Zeroizing::new("falsch".into()));
        assert_eq!(connect(&l, &|| false), Err(Fail::Wrong));
        l.pass = Zeroizing::new("geheim".into());
        println!("{:?}", connect(&l, &|| false).unwrap());
        assert!(connect(&l, &|| false).is_ok());
        assert_eq!(list(&l.addr).unwrap()[0].0, "hallo.txt");
    }
}
