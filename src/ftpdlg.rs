//! The windows around server connections: the connection list with its folders, the connection details,
//! the firewall servers, the quick connection and "Neue URL...". Saved connections and folders are one
//! list of `Entry` records (settings key "ftp"); the firewall servers are the records "ftp.proxy.N".
use super::{conf, egui, extra, form, ftp, ftpget, ftplink::Link, more, sys, tr, App, Dlg, Out};
use crate::more::Tip as _;
use crate::raw::Raw;
#[path = "ftp_vault.rs"]
mod vault;
#[cfg(all(unix, not(target_os = "macos")))]
use super::keyring;
use rust_bausteine::look::step;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use zeroize::{Zeroize, Zeroizing};

/// How many connections and folders the list keeps.
const MAX_ENTRIES: usize = 100;
/// The settings records of the firewall servers.
pub const PROXY: &str = "ftp.proxy";
/// The certificates accepted by the person: server ("host:port") and SHA-256.
const PINS: &str = "ftp.pins";
/// The password an anonymous login sends (a text, not an address of anybody).
const ANON_PASS: &str = "anonymous@twin-panel.example";
/// The commands the keep-alive can send (the drop-down order).
pub const KEEP_CMDS: [&str; 3] = ["NOOP", "PWD", "SYST"];
/// The code pages of the names: (German, English, number). None = automatic; the last entry takes a number typed in.
pub const CODES: [(&str, &str, Option<u32>); 22] = [
    ("Selbst erkennen, bevorzugt UTF-8", "Detect, UTF-8 preferred", None),
    ("ANSI dieses Systems", "ANSI of this system", Some(0)),
    ("DOS dieses Systems", "DOS of this system", Some(1)),
    ("UTF-8", "UTF-8", Some(65001)),
    ("1250 Osteuropa", "1250 Central Europe", Some(1250)),
    ("1251 Kyrillisch", "1251 Cyrillic", Some(1251)),
    ("1252 Westeuropa", "1252 Western Europe", Some(1252)),
    ("1253 Griechisch", "1253 Greek", Some(1253)),
    ("1254 Türkisch", "1254 Turkish", Some(1254)),
    ("1255 Hebräisch", "1255 Hebrew", Some(1255)),
    ("1256 Arabisch", "1256 Arabic", Some(1256)),
    ("1257 Baltisch", "1257 Baltic", Some(1257)),
    ("1258 Vietnamesisch", "1258 Vietnamese", Some(1258)),
    ("936 Chinesisch, Kurzzeichen", "936 Chinese, simplified", Some(936)),
    ("950 Chinesisch, Langzeichen", "950 Chinese, traditional", Some(950)),
    ("932 Japanisch", "932 Japanese", Some(932)),
    ("949 Koreanisch", "949 Korean", Some(949)),
    ("874 Thai", "874 Thai", Some(874)),
    ("437 DOS, USA", "437 DOS, USA", Some(437)),
    ("850 DOS, Westeuropa", "850 DOS, Western Europe", Some(850)),
    ("20866 Kyrillisch, KOI8-R", "20866 Cyrillic, KOI8-R", Some(20866)),
    ("Nummer eingeben …", "Type a number …", None),
];

/// One record of the connection list: a saved connection, or a folder of the list (`dir`).
/// The settings keep it as one line of tab-separated fields; the lines of the first versions still read.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Entry {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub passive: bool,
    pub ssl: bool,
    /// the box "protect the password": the password is kept sealed with the account's protection
    pub protect: bool,
    /// empty, legacy text, account-protected (dpapi:) or phrase-protected (vault1:)
    pub pass: String,
    /// the folder on the server shown after the connect; "" = the server's home
    pub remote: String,
    /// the folder of this computer the other panel shows after the connect; "" = none
    pub local: String,
    /// commands sent after the login, separated by ";"
    pub cmds: String,
    pub keep: bool,
    pub keep_cmd: usize,
    pub keep_secs: u64,
    /// the code page of the names: "" = automatic, else its number
    pub codepage: String,
    /// MLSD: None = as the server takes it, Some(true) = always, Some(false) = never
    pub mlsd: Option<bool>,
    pub cache: bool,
    /// minutes the server's MLSD times are ahead of UTC (0 = the server sends UTC)
    pub time_shift: i64,
    /// the firewall server by its name; "" = none
    pub proxy: String,
    /// the folder the connection sits in; "" = the top level
    pub folder: String,
    pub dir: bool,
    /// TLS from the first byte: None = only on port 990
    pub implicit: Option<bool>,
    /// PEM files with the own certificate and its key ("" = none; the key may be in the certificate's file)
    pub cert: String,
    pub key: String,
    /// the panel that asked for this connection; None = the settings say where it goes. Not kept.
    pub side: Option<usize>,
}

impl Entry {
    /// A connection that is not kept, for an address somebody typed.
    pub fn of_address(a: &Address, set: &conf::Settings) -> Entry {
        Entry {
            name: a.host.clone(),
            host: a.host.clone(),
            port: a.port,
            user: a.user.clone(),
            pass: a.pass.clone(),
            remote: a.path.clone(),
            ssl: a.ssl,
            passive: set.on("ftp.standardmaessig_den_passivmo"),
            keep_secs: 90,
            cache: true,
            ..Default::default()
        }
    }

    /// The server as `Link::end` names it.
    pub fn endpoint(&self) -> String {
        format!("{}{}", if self.ssl { "ftps://" } else { "" }, ftp::host_port(&self.host, self.port))
    }

    /// The record of one settings line, or None when it has no name.
    pub fn parse(line: &str) -> Option<Entry> {
        let f: Vec<String> = line.split('\t').map(unesc).collect();
        let g = |i: usize| f.get(i).map_or("", String::as_str);
        let name = g(0).trim();
        if name.is_empty() {
            return None;
        }
        Some(Entry {
            name: name.into(),
            host: g(1).into(),
            port: g(2).parse().ok().filter(|p| *p > 0).unwrap_or(21),
            user: g(3).into(),
            // a line without the passive flag is from before it was kept: then all connections were passive
            passive: if f.len() == 4 { true } else { g(4) != "0" },
            ssl: g(5) == "1",
            protect: g(6) == "1",
            pass: g(7).into(),
            remote: g(8).into(),
            local: g(9).into(),
            cmds: g(10).into(),
            keep: g(11) == "1",
            keep_cmd: g(12).parse().ok().filter(|k| *k < KEEP_CMDS.len()).unwrap_or(0),
            keep_secs: g(13).parse().ok().filter(|s| (1..=3600).contains(s)).unwrap_or(90),
            codepage: g(14).into(),
            mlsd: match g(15) {
                "1" => Some(true),
                "0" => Some(false),
                _ => None,
            },
            cache: g(16) == "1",
            proxy: g(17).into(),
            folder: g(18).into(),
            dir: g(19) == "1",
            time_shift: g(20).parse::<i64>().unwrap_or(0).clamp(-840, 840),
            implicit: match g(21) {
                "1" => Some(true),
                "0" => Some(false),
                _ => None,
            },
            cert: g(22).into(),
            key: g(23).into(),
            ..Default::default()
        })
    }

    /// The settings line of this record.
    pub fn line(&self) -> String {
        let b = |v: bool| (if v { "1" } else { "0" }).to_string();
        let tri = |v: Option<bool>| v.map_or(String::new(), b);
        let f = [
            self.name.clone(),
            self.host.clone(),
            self.port.to_string(),
            self.user.clone(),
            b(self.passive),
            b(self.ssl),
            b(self.protect),
            self.pass.clone(),
            self.remote.clone(),
            self.local.clone(),
            self.cmds.clone(),
            b(self.keep),
            self.keep_cmd.to_string(),
            self.keep_secs.to_string(),
            self.codepage.clone(),
            tri(self.mlsd),
            b(self.cache),
            self.proxy.clone(),
            self.folder.clone(),
            b(self.dir),
            if self.time_shift == 0 { String::new() } else { self.time_shift.to_string() },
            tri(self.implicit),
            self.cert.clone(),
            self.key.clone(),
        ];
        f.iter().map(|s| esc(s)).collect::<Vec<_>>().join("\t")
    }

    /// The password in clear (opened with the account's protection when it is sealed).
    pub fn secret(&self) -> Result<String, String> {
        open_secret(&self.pass)
    }
}

/// A field of a settings line: tabs, line ends and "%" itself are written as "%" and two hex digits.
fn esc(s: &str) -> String {
    s.replace('%', "%25").replace('\t', "%09").replace('\n', "%0A").replace('\r', "%0D")
}

fn unesc(s: &str) -> String {
    s.replace("%09", "\t").replace("%0A", "\n").replace("%0D", "\r").replace("%25", "%")
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    (0..s.len()).step_by(2).map(|i| s.get(i..i + 2).and_then(|x| u8::from_str_radix(x, 16).ok())).collect()
}

/// What the password of a connection is kept for: it is given out for no other server.
#[cfg(all(unix, not(target_os = "macos")))]
fn target(e: &Entry) -> String {
    format!("{}://{}@{}:{}", if e.ssl { "ftps" } else { "ftp" }, e.user, e.host, e.port)
}

/// Takes the password of a connection that is gone out of the keyring, unless a copy of the connection still uses it.
#[cfg(all(unix, not(target_os = "macos")))]
fn ring_gone(app: &App, stored: &str) {
    if stored.starts_with(keyring::PREFIX) && !app.ftps.iter().any(|e| e.pass == stored) {
        keyring::forget(stored);
    }
}

/// Whether the account of the person protects passwords here (Windows, or a keyring on Linux).
fn account() -> bool {
    #[cfg(all(unix, not(target_os = "macos")))]
    return keyring::here();
    #[cfg(any(windows, target_os = "macos"))]
    cfg!(windows)
}

/// New saved passwords must never fall back to plaintext.
fn seal(plain: &str) -> Result<String, String> {
    if plain.is_empty() {
        return Ok(String::new());
    }
    sys::protect(plain.as_bytes()).map(|b| format!("dpapi:{}", hex(&b))).map_err(|e| format!("{e}"))
}

/// The password of a stored form (see `seal`).
fn open_secret(stored: &str) -> Result<String, String> {
    if stored.starts_with(vault::PREFIX) {
        return Err("Unlock phrase required".into());
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    if stored.starts_with(keyring::PREFIX) {
        return Err("in the keyring".into());
    }
    let Some(h) = stored.strip_prefix("dpapi:") else {
        return Ok(stored.to_string());
    };
    let b = unhex(h).ok_or("the stored password is damaged")?;
    sys::unprotect(&b).map(|v| String::from_utf8_lossy(&v).into_owned()).map_err(|e| format!("{e}"))
}
/// The parts of a server address or an ftp:// or ftps:// URL.
#[derive(Debug, PartialEq, Default)]
pub struct Address {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub pass: String,
    /// the folder on the server named in the URL; "" = none
    pub path: String,
    /// An ftps:// address requests a verified TLS connection.
    pub ssl: bool,
}

/// Reads "host", "host:port", "[v6]:port" or "ftp://user:pass@host:port/path" (the last "@" ends the login part).
pub fn parse_address(s: &str, de: bool) -> Result<Address, String> {
    let s = s.trim();
    let bad = |g: &str, e: &str| tr(de, g, e).to_owned();
    let (ssl, rest) = match s.split_once("://") {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("ftp") => (false, rest),
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("ftps") => (true, rest),
        Some(_) => return Err(bad("Nur Adressen mit ftp:// oder ftps://", "Only addresses with ftp:// or ftps://")),
        None => (false, s),
    };
    let (auth, path) = match rest.split_once('/') {
        Some((a, p)) => (a, format!("/{p}")),
        None => (rest, String::new()),
    };
    let (login, hostport) = match auth.rsplit_once('@') {
        Some((l, h)) => (Some(l), h),
        None => (None, auth),
    };
    let (user, pass) = match login.map(|l| l.split_once(':').unwrap_or((l, ""))) {
        Some((u, p)) => (pct(u), pct(p)),
        None => (String::new(), String::new()),
    };
    let (host, port) = match hostport.strip_prefix('[') {
        Some(v6) => {
            let (h, after) =
                v6.split_once(']').ok_or_else(|| bad("Die eckige Klammer fehlt", "The square bracket is missing"))?;
            (h, after.strip_prefix(':'))
        }
        None => match hostport.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (hostport, None),
        },
    };
    let port = match port {
        None | Some("") => 21,
        Some(p) => p.parse::<u16>().ok().filter(|p| *p > 0).ok_or_else(|| {
            bad("Der Port ist keine Zahl von 1 bis 65535", "The port is not a number from 1 to 65535")
        })?,
    };
    if !valid_host(host) {
        return Err(bad("Der Servername ist ungültig", "The server name is not valid"));
    }
    Ok(Address { host: host.into(), port, user, pass, path: pct(&path), ssl })
}

/// A server name without spaces, slashes or "@".
pub fn valid_host(h: &str) -> bool {
    !h.is_empty() && !h.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '/' | '\\' | '@'))
}

/// Percent-decoding of a URL part ("%20" = space); what is not an escape stays as it is.
pub fn pct(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let v = if b[i] == b'%' && i + 2 < b.len() {
            std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok())
        } else {
            None
        };
        match v {
            Some(v) => {
                out.push(v);
                i += 3;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// "host" or "host:port" (or "[v6]:port") as text; the port is 0 when none is given.
fn split_host_port(s: &str) -> Option<(String, u16)> {
    let s = s.trim();
    if let Some(v6) = s.strip_prefix('[') {
        let (h, rest) = v6.split_once(']')?;
        let port = match rest {
            "" => 0,
            r => r.strip_prefix(':')?.parse().ok().filter(|p: &u16| *p > 0)?,
        };
        return Some((h.into(), port));
    }
    match s.rsplit_once(':') {
        // a bare IPv6 address has more colons: it takes no port
        Some((h, _)) if h.contains(':') => Some((s.into(), 0)),
        Some((h, p)) if !h.is_empty() => Some((h.into(), p.parse().ok().filter(|p: &u16| *p > 0)?)),
        Some(_) => None,
        None if !s.is_empty() => Some((s.into(), 0)),
        None => None,
    }
}

/// The code page the entry names: "" = automatic.
fn codepage_of(e: &Entry) -> Option<u32> {
    e.codepage.parse().ok()
}

/// The drop-down entry of a stored code page, and the text of a number that is not in the list.
fn code_index(s: &str) -> (usize, String) {
    if s.is_empty() {
        return (0, String::new());
    }
    let last = CODES.len() - 1;
    match CODES[..last].iter().position(|(_, _, n)| n.map(|n| n.to_string()).as_deref() == Some(s)) {
        Some(i) => (i, String::new()),
        None => (last, s.to_string()),
    }
}

/// An anonymous login: the user is "anonymous" or none.
pub fn is_anonymous(user: &str) -> bool {
    user.trim().is_empty() || user.trim().eq_ignore_ascii_case("anonymous")
}

/// The firewall server records of the settings.
fn firewalls(set: &conf::Settings) -> Vec<Vec<String>> {
    set.recs(PROXY)
}

/// The names of the firewall servers, in their order.
fn firewall_names(set: &conf::Settings) -> Vec<String> {
    firewalls(set).into_iter().filter_map(|r| r.first().cloned()).collect()
}

/// The firewall server called `name` with its password opened; "" = none.
fn firewall(set: &conf::Settings, name: &str, de: bool) -> Result<Option<ftp::Proxy>, String> {
    if name.is_empty() {
        return Ok(None);
    }
    let r = firewalls(set)
        .into_iter()
        .find(|r| r.first().is_some_and(|n| n == name))
        .ok_or_else(|| format!("{}: {name}", tr(de, "Firewall-Server nicht gefunden", "Firewall server not found")))?;
    let f = |i: usize| r.get(i).cloned().unwrap_or_default();
    let port = f(3).parse::<u16>().ok().filter(|p| *p > 0).ok_or_else(|| {
        format!(
            "{name}: {}",
            tr(de, "Der Port des Firewall-Servers ist keine Zahl", "The port of the firewall server is not a number")
        )
    })?;
    Ok(Some(ftp::Proxy {
        kind: ftp::ProxyKind::from_record(&f(1)),
        host: f(2),
        port,
        user: f(4),
        pass: open_secret(&f(5))?,
    }))
}

/// What this program cannot do for a connection, said before anything is started; None = it can.
fn refusal(e: &Entry, de: bool) -> Option<String> {
    if !e.proxy.is_empty() && !e.passive {
        return Some(
            tr(de, "Mit Firewall-Server geht nur der passive Modus.", "A firewall server works only in passive mode.")
                .into(),
        );
    }
    None
}

/// The name of one more record: `want`, or `want (2)`, `want (3)` ... when that name is taken.
fn free_name(list: &[Entry], want: &str) -> String {
    let taken = |n: &str| list.iter().any(|e| e.name == n);
    if !taken(want) {
        return want.to_string();
    }
    (2..).map(|n| format!("{want} ({n})")).find(|n| !taken(n)).unwrap_or_default()
}

/// The rows of the list in order: the connections outside folders, then each folder with its connections.
/// A connection whose folder is gone is shown at the top.
fn rows(list: &[Entry]) -> Vec<usize> {
    let is_dir = |f: &str| list.iter().any(|d| d.dir && d.name == f);
    let mut v: Vec<usize> = (0..list.len()).filter(|&i| !list[i].dir && !is_dir(&list[i].folder)).collect();
    for (f, folder) in list.iter().enumerate().filter(|(_, e)| e.dir) {
        v.push(f);
        v.extend((0..list.len()).filter(|&i| !list[i].dir && list[i].folder == folder.name));
    }
    v
}

/// The index of the entry or folder called `name`.
fn find(list: &[Entry], name: &str) -> Option<usize> {
    list.iter().position(|e| e.name == name)
}

/// Puts the connection `from` into the folder `to` ("" = the top level). Folders do not move; one level only.
fn move_entry(list: &mut [Entry], from: &str, to: &str) -> bool {
    let Some(i) = find(list, from) else { return false };
    if list[i].dir || list[i].folder == to {
        return false;
    }
    if !to.is_empty() && !list.iter().any(|d| d.dir && d.name == to) {
        return false;
    }
    list[i].folder = to.to_string();
    true
}

/// The folder a start in a new connection goes to, and a note when that folder is not there.
fn start_in(c: &mut ftp::Ftp, cd: Option<&str>, de: bool) -> (String, Option<String>) {
    let mut note = None;
    if let Some(d) = cd {
        if let Err(e) = c.cwd(d) {
            note = Some(format!(
                "{}: {d} ({e})",
                tr(de, "Der Ordner fehlt auf dem Server", "The folder is missing on the server")
            ));
        }
    }
    (c.pwd().unwrap_or_else(|_| "/".into()), note)
}
/// The fields of a firewall server while its window is open.
#[derive(Default, Clone)]
struct FirewallForm {
    name: String,
    kind: ftp::ProxyKind,
    server: String,
    user: String,
    pass: String,
}

impl FirewallForm {
    /// The fields of the server called `name`, its password opened.
    fn of(set: &conf::Settings, name: &str) -> FirewallForm {
        let Some(r) = firewalls(set).into_iter().find(|r| r.first().is_some_and(|n| n == name)) else {
            return FirewallForm::default();
        };
        let f = |i: usize| r.get(i).cloned().unwrap_or_default();
        FirewallForm {
            name: f(0),
            kind: ftp::ProxyKind::from_record(&f(1)),
            server: format!("{}:{}", f(2), f(3)),
            user: f(4),
            pass: open_secret(&f(5)).unwrap_or_default(),
        }
    }
}

/// The payload of a drag from the list: the name of the connection or folder.
struct Drag(String);

/// What the list asks for once its window has been drawn.
enum Act {
    Connect(String),
    New(String),
    Url,
    Dup(String),
    Folder(Option<String>),
    Edit(String),
    Del(String),
    Seal,
    Move(String, String),
}

/// The list of connections: "Mit FTP-Server verbinden" (Ctrl+F, the menu, the command line).
pub struct List {
    /// the name of the row under the cursor
    sel: Option<String>,
}

/// What one frame of the list window shows, and what it leaves behind.
struct ListView<'a> {
    list: &'a [Entry],
    de: bool,
    picked: Option<String>,
    /// the connection the buttons act on, and the folder a new connection goes into
    entry_sel: Option<String>,
    folder_sel: String,
    act: Option<Act>,
    cancel: bool,
}

impl form::Tool for List {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        let de = app.de;
        let list = &app.ftps;
        let picked = self.sel.clone();
        let (entry_sel, folder_sel) = match picked.as_deref().and_then(|n| find(list, n)).map(|i| &list[i]) {
            Some(e) if e.dir => (None, e.name.clone()),
            Some(e) => (Some(e.name.clone()), e.folder.clone()),
            None => (None, String::new()),
        };
        let mut v = ListView { list, de, picked, entry_sel, folder_sel, act: None, cancel: false };
        let closed =
            form::window(ctx, "ftplist", tr(de, "Mit FTP-Server verbinden", "Connect to an FTP server"), 498.0, |ui| {
                ui.label(tr(de, "Verbinden mit", "Connect to"));
                ui.horizontal_top(|ui| {
                    list_rows(ui, &mut v);
                    list_buttons(ui, &mut v);
                });
            });
        let ListView { picked, entry_sel, act, cancel, .. } = v;
        self.sel = picked;
        let mut act = act;
        if enter && act.is_none() {
            act = entry_sel.clone().map(Act::Connect);
        }
        if cancel || closed {
            return false;
        }
        match act {
            Some(act) => self.act(app, act),
            None => true,
        }
    }
}

/// The text of a row: a folder with its arrow, a connection with its user and address.
fn row_label(e: &Entry) -> String {
    if e.dir {
        format!("▾ {}", e.name)
    } else {
        let indent = if e.folder.is_empty() { "" } else { "    " };
        let user = if e.user.is_empty() { "anonymous" } else { e.user.as_str() };
        format!("{indent}{}   ({user}@{}:{})", e.name, e.host, e.port)
    }
}

/// The rows in a scroll area.
fn list_rows(ui: &mut egui::Ui, v: &mut ListView) {
    let list = v.list;
    more::sheet(ui, |ui| {
        ui.set_width(341.0);
        if list.is_empty() {
            ui.weak(tr(v.de, "Noch keine Einträge.", "No entries yet."));
        }
        egui::ScrollArea::vertical().max_height(300.0).auto_shrink(false).show(ui, |ui| {
            for i in rows(list) {
                list_row(ui, v, i);
            }
        })
    });
}

/// One row: a click picks it, a double click connects, and a dropped connection moves into this folder.
fn list_row(ui: &mut egui::Ui, v: &mut ListView, i: usize) {
    let list = v.list;
    let e = &list[i];
    let on = v.picked.as_deref() == Some(e.name.as_str());
    let dr = ui.dnd_drag_source(ui.scope_id().with(("ftprow", i)), Drag(e.name.clone()), |ui| {
        ui.selectable_label(on, row_label(e))
    });
    let r = dr.response;
    let row = dr.inner;
    // the click is on the inner label: the drag wrapper's union response does not carry it
    if row.clicked() {
        v.picked = Some(e.name.clone());
    }
    if row.double_clicked() && !e.dir {
        v.picked = Some(e.name.clone());
        v.act = Some(Act::Connect(e.name.clone()));
    }
    // dropped on a folder: into it; dropped on a connection: into that one's folder
    if let Some(p) = r.dnd_release_payload::<Drag>() {
        let to = if e.dir { e.name.clone() } else { e.folder.clone() };
        v.act = Some(Act::Move(p.0.clone(), to));
    }
}

/// The buttons beside the list; each one that is clicked leaves its request in `v`.
fn list_buttons(ui: &mut egui::Ui, v: &mut ListView) {
    let de = v.de;
    ui.with_layout(egui::Layout::top_down(egui::Align::Center), |ui| {
        let w = egui::vec2(142.0, 25.0);
        list_new_buttons(ui, v, de, w);
        list_edit_buttons(ui, v, de, w);
        v.cancel = ui.add(egui::Button::new(tr(de, "Abbrechen", "Cancel")).min_size(w)).clicked();
    });
}

/// The buttons that open something new: connect, a new connection or URL, a copy, a new folder.
fn list_new_buttons(ui: &mut egui::Ui, v: &mut ListView, de: bool, w: egui::Vec2) {
    if ui.add_enabled(v.entry_sel.is_some(), egui::Button::new(tr(de, "Verbinden", "Connect")).min_size(w)).clicked() {
        v.act = v.entry_sel.clone().map(Act::Connect);
    }
    if ui.add(egui::Button::new(tr(de, "Neue Verbindung...", "New connection...")).min_size(w)).clicked() {
        v.act = Some(Act::New(v.folder_sel.clone()));
    }
    if ui.add(egui::Button::new(tr(de, "Neue URL...", "New URL...")).min_size(w)).clicked() {
        v.act = Some(Act::Url);
    }
    if ui
        .add_enabled(v.entry_sel.is_some(), egui::Button::new(tr(de, "Duplizieren", "Duplicate")).min_size(w))
        .clicked()
    {
        v.act = v.entry_sel.clone().map(Act::Dup);
    }
    if ui
        .add(egui::Button::new(tr(de, "Neuer Ordner", "New folder")).min_size(w))
        .tip(tr(de, "Die markierte Verbindung kommt in den neuen Ordner. Verbindungen lassen sich auch mit der Maus auf einen Ordner ziehen.", "The marked connection goes into the new folder. Connections can also be dragged onto a folder."))
        .clicked()
    {
        v.act = Some(Act::Folder(v.entry_sel.clone()));
    }
}

/// The buttons that change what is marked, and the encryption of the saved passwords.
fn list_edit_buttons(ui: &mut egui::Ui, v: &mut ListView, de: bool, w: egui::Vec2) {
    let any = v.picked.is_some();
    if ui.add_enabled(any, egui::Button::new(tr(de, "Bearbeiten...", "Edit...")).min_size(w)).clicked() {
        v.act = v.picked.clone().map(Act::Edit);
    }
    if ui.add_enabled(any, egui::Button::new(tr(de, "Löschen", "Delete")).min_size(w)).clicked() {
        v.act = v.picked.clone().map(Act::Del);
    }
    if ui
        .add(egui::Button::new(tr(de, "Verschlüsseln...", "Encrypt...")).min_size(w))
        .tip(tr(
            de,
            "Alle gespeicherten Passwörter mit dem Benutzerkonto dieses Windows schützen.",
            "Protect all saved passwords with the account of this Windows user.",
        ))
        .clicked()
    {
        v.act = Some(Act::Seal);
    }
}
impl List {
    /// Does what the list asked for; true = the list stays open.
    fn act(&mut self, app: &mut App, act: Act) -> bool {
        match act {
            Act::Connect(n) => {
                let Some(e) = app.ftps.iter().find(|e| e.name == n && !e.dir).cloned() else {
                    return true;
                };
                app.ftp_with_pass(e);
                false
            }
            Act::New(folder) => {
                app.tool(Details::new(app, None, folder));
                true
            }
            Act::Url => {
                app.tool(Quick {
                    url: true,
                    text: String::new(),
                    anon: false,
                    proxy_on: false,
                    proxy: String::new(),
                    err: String::new(),
                });
                true
            }
            Act::Dup(n) => {
                self.duplicate(app, &n);
                true
            }
            Act::Folder(entry) => {
                app.tool(FolderName { old: None, text: String::new(), entry, err: String::new() });
                true
            }
            Act::Edit(n) => {
                edit(app, n);
                true
            }
            Act::Del(n) => {
                delete_dialog(app, n);
                true
            }
            Act::Seal => {
                seal_dialog(app);
                true
            }
            Act::Move(from, to) => {
                if move_entry(&mut app.ftps, &from, &to) {
                    app.save_conf();
                }
                true
            }
        }
    }

    /// A copy of the connection `n` under a free name, marked in the list; a full list is said so.
    fn duplicate(&mut self, app: &mut App, n: &str) {
        if app.ftps.len() >= MAX_ENTRIES {
            app.error(tr(app.de, "Die Liste ist voll.", "The list is full."));
        } else if let Some(i) = find(&app.ftps, n) {
            let mut e = app.ftps[i].clone();
            e.name = free_name(&app.ftps, n);
            self.sel = Some(e.name.clone());
            app.ftps.push(e);
            app.save_conf();
        }
    }
}

/// Edits the name of a folder, or the details of a connection; a name that is gone changes nothing.
fn edit(app: &mut App, n: String) {
    match find(&app.ftps, &n).map(|i| app.ftps[i].dir) {
        Some(true) => app.tool(FolderName { old: Some(n.clone()), text: n, entry: None, err: String::new() }),
        Some(false) => app.tool(Details::new(app, Some(n), String::new())),
        None => {}
    }
}

/// Asks before a connection or a folder is deleted.
fn delete_dialog(app: &mut App, n: String) {
    let de = app.de;
    let Some(i) = find(&app.ftps, &n) else { return };
    let (title, text) = if app.ftps[i].dir {
        (
            tr(de, "Ordner löschen", "Delete folder"),
            format!(
                "{} \"{n}\"?\n{}",
                tr(de, "Den Ordner löschen", "Delete the folder"),
                tr(
                    de,
                    "Seine Verbindungen bleiben erhalten und stehen danach oben in der Liste.",
                    "Its connections stay and move to the top of the list."
                )
            ),
        )
    } else {
        (
            tr(de, "Verbindung löschen", "Delete connection"),
            format!("{} \"{n}\"?", tr(de, "Die Verbindung löschen", "Delete the connection")),
        )
    };
    app.dlg = Dlg::Confirm {
        title: title.to_string(),
        text,
        yes: Some(Box::new(move |app: &mut App| delete_entry(app, &n))),
    };
}

/// Removes the connection or folder `n`; the connections of a folder stay and move to the top.
fn delete_entry(app: &mut App, n: &str) {
    if let Some(i) = find(&app.ftps, n) {
        let dir = app.ftps[i].dir;
        let _gone = app.ftps.remove(i);
        #[cfg(all(unix, not(target_os = "macos")))]
        ring_gone(app, &_gone.pass);
        if dir {
            for e in app.ftps.iter_mut().filter(|e| e.folder == n) {
                e.folder.clear();
            }
        }
        app.save_conf();
    }
}

/// Asks before all saved passwords are protected with the account of this Windows user.
fn seal_dialog(app: &mut App) {
    let de = app.de;
    if !cfg!(windows) {
        app.error(tr(
            de,
            "Verschlüsseln mit dem Benutzerkonto gibt es nur unter Windows.",
            "Encryption with the user account exists only on Windows.",
        ));
        return;
    }
    app.dlg = Dlg::Confirm {
        title: tr(de, "Verschlüsseln", "Encrypt").to_string(),
        text: tr(
            de,
            "Alle gespeicherten Passwörter werden mit dem Benutzerkonto dieses Windows geschützt. Sie lassen sich danach nur unter diesem Konto lesen.",
            "All saved passwords are protected with the account of this Windows user. They can then be read only under this account.",
        )
        .to_string(),
        yes: Some(Box::new(|app: &mut App| seal_all(app))),
    };
}

/// Protects each saved password that is not protected yet; those that fail stay unchanged.
fn seal_all(app: &mut App) {
    let mut bad = 0;
    for e in app.ftps.iter_mut().filter(|e| {
        !e.dir && !e.pass.is_empty() && !["dpapi:", "ring:", vault::PREFIX].iter().any(|p| e.pass.starts_with(p))
    }) {
        match seal(&e.pass) {
            Ok(s) => {
                e.pass = s;
                e.protect = true;
            }
            Err(_) => bad += 1,
        }
    }
    app.save_conf();
    if bad > 0 {
        let text = tr(
            app.de,
            "Einige Passwörter ließen sich nicht schützen; sie stehen unverändert in der Liste.",
            "Some passwords could not be protected; they stay unchanged in the list.",
        );
        app.error(text);
    }
}

/// The name of a folder: a new one (with the connection that goes into it), or a new name for an old one.
pub struct FolderName {
    old: Option<String>,
    text: String,
    entry: Option<String>,
    err: String,
}

impl form::Tool for FolderName {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        let de = app.de;
        let mut ok = enter;
        let mut cancel = false;
        let closed = form::window(ctx, "ftpfolder", tr(de, "Neuer Ordner", "New folder"), 340.0, |ui| {
            ui.label(tr(de, "Name des Ordners:", "Name of the folder:"));
            let te = ui.add(egui::TextEdit::singleline(&mut self.text).desired_width(320.0));
            if self.old.is_none() && self.text.is_empty() {
                te.request_focus();
            }
            if !self.err.is_empty() {
                ui.colored_label(ui.visuals().error_fg_color, self.err.as_str());
            }
            more::buttons(ui, |ui| {
                ok |= more::push(ui, "OK");
                cancel = more::push(ui, tr(de, "Abbrechen", "Cancel"));
            });
        });
        if cancel || closed {
            return false;
        }
        if !ok {
            return true;
        }
        self.save(app, de)
    }
}

impl FolderName {
    /// Stores the typed name: a rename of the old folder, or a new folder for the connection `entry`.
    /// Returns what `show` returns: true = the dialog stays open.
    fn save(&mut self, app: &mut App, de: bool) -> bool {
        let name = self.text.trim().replace(['\t', '\n', '\r'], " ");
        let taken = app.ftps.iter().any(|e| e.name == name && Some(&e.name) != self.old.as_ref());
        if name.is_empty() || taken {
            self.err = if name.is_empty() {
                tr(de, "Bitte einen Namen eingeben.", "Please type a name.")
            } else {
                tr(de, "Dieser Name ist schon vergeben.", "This name is taken.")
            }
            .into();
            return true;
        }
        match self.old.take() {
            Some(old) => rename_folder(app, &old, &name),
            None => {
                if app.ftps.len() >= MAX_ENTRIES {
                    app.error(tr(de, "Die Liste ist voll.", "The list is full."));
                    return false;
                }
                new_folder(app, name, self.entry.as_deref());
            }
        }
        app.save_conf();
        false
    }
}

/// Gives the folder `old` the name `name`, and the connections in it follow.
fn rename_folder(app: &mut App, old: &str, name: &str) {
    if let Some(i) = find(&app.ftps, old) {
        app.ftps[i].name = name.to_string();
        for e in app.ftps.iter_mut().filter(|e| e.folder == old) {
            e.folder = name.to_string();
        }
    }
}

/// Adds the folder `name`; the connection `entry` goes into it.
fn new_folder(app: &mut App, name: String, entry: Option<&str>) {
    app.ftps.push(Entry { name: name.clone(), dir: true, ..Default::default() });
    if let Some(i) = entry.and_then(|n| find(&app.ftps, n)) {
        app.ftps[i].folder = name;
    }
}

/// The password question for a connection that has none saved. OK connects with the typed text, which is not kept.
pub struct PassAsk {
    e: Entry,
    typed: Zeroizing<String>,
    unlock: bool,
    failed: bool,
}

impl PassAsk {
    /// The question, the last failure, the password field and the switch between the server
    /// password and the unlock phrase. The switch clears `ok`, so that the click does not connect.
    fn fields(&mut self, ui: &mut egui::Ui, de: bool, who: &str, ok: &mut bool) {
        let label = if self.unlock {
            tr(de, "Hauptpasswort für", "Unlock phrase for")
        } else {
            tr(de, "Serverpasswort für", "Server password for")
        };
        ui.label(format!("{label} {who}"));
        if self.failed {
            ui.colored_label(
                ui.visuals().error_fg_color,
                tr(
                    de,
                    "Entsperren fehlgeschlagen. Erneut versuchen oder Serverpasswort eingeben.",
                    "Unlock failed. Retry or use the server password.",
                ),
            );
        }
        let te = ui.add(egui::TextEdit::singleline(&mut *self.typed).password(true).desired_width(340.0));
        te.request_focus();
        if self.e.pass.starts_with(vault::PREFIX) {
            let switch = if self.unlock {
                tr(de, "Einmalig Serverpasswort eingeben", "Use server password once")
            } else {
                tr(de, "Mit Hauptpasswort entsperren", "Use unlock phrase")
            };
            if ui.link(switch).clicked() {
                self.unlock = !self.unlock;
                self.typed.zeroize();
                self.failed = false;
                *ok = false;
            }
        }
    }
}

impl form::Tool for PassAsk {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        let de = app.de;
        let mut ok = enter;
        let mut cancel = false;
        let who = format!(
            "{}@{}:{}",
            if self.e.user.is_empty() { "anonymous" } else { self.e.user.as_str() },
            self.e.host,
            self.e.port
        );
        let closed = form::window(ctx, "ftppass", tr(de, "FTP-Passwort", "FTP password"), 360.0, |ui| {
            self.fields(ui, de, &who, &mut ok);
            more::buttons(ui, |ui| {
                ok |= more::push(ui, "OK");
                cancel = more::push(ui, tr(de, "Abbrechen", "Cancel"));
            });
        });
        if cancel || closed {
            return false;
        }
        if !ok {
            return true;
        }
        let password = if self.unlock {
            let Ok(secret) = vault::open(&self.e, &self.typed) else {
                self.typed.zeroize();
                self.failed = true;
                return true;
            };
            secret
        } else {
            std::mem::take(&mut *self.typed)
        };
        if let Err(m) = app.ftp_go(&self.e, Some(password)) {
            app.error(m);
        }
        false
    }
}

/// What the controls of a window asked for during one frame.
#[derive(Default)]
struct Flags {
    anon: bool,
    pick: bool,
    proxy_new: bool,
    proxy_edit: Option<String>,
    tab: Option<usize>,
    ok: bool,
    cancel: bool,
    /// the certificate accepted for the server, and the wish to forget it
    pin: Option<String>,
    forget: bool,
}

/// A caption in the fixed-width column of the connection details.
fn label(ui: &mut egui::Ui, text: &str) {
    ui.add_sized([110.0, 20.0], egui::Label::new(text));
}

/// The firewall server drop-down with "Neuer Eintrag …" at its end, and "Ändern..." beside it.
fn proxy_row(ui: &mut egui::Ui, de: bool, id: &str, names: &[String], cur: &mut String, enabled: bool, f: &mut Flags) {
    let mut items: Vec<&str> = names.iter().map(String::as_str).collect();
    items.push(tr(de, "Neuer Eintrag …", "New entry …"));
    let mut idx = names.iter().position(|n| n == cur.as_str()).unwrap_or(names.len());
    ui.add_enabled_ui(enabled, |ui| {
        if form::combo(ui, id, &mut idx, &items, 230.0) {
            match names.get(idx) {
                Some(n) => *cur = n.clone(),
                None => f.proxy_new = true,
            }
        }
        if ui.add_enabled(!cur.is_empty(), egui::Button::new(tr(de, "Ändern...", "Change..."))).clicked() {
            f.proxy_edit = Some(cur.clone());
        }
    });
}
/// The connection details: "FTP-Verbindung", tabs "Allgemeines" and "Erweitert".
pub struct Details {
    /// the name the connection had; None = a new one
    edit: Option<String>,
    tab: usize,
    /// the server as typed: "host" or "host:port"
    server: String,
    /// Unavailable protected data stays intact when editing unrelated fields.
    locked: bool,
    ask_each_time: bool,
    portable: bool,
    phrase: Zeroizing<String>,
    confirm: Zeroizing<String>,
    pass: String,
    /// the drop-down index of the code page, and the number typed for the last entry of it
    cp: usize,
    other: String,
    /// the box "über Proxy"
    use_proxy: bool,
    pick: form::Pick,
    e: Entry,
    err: String,
}

impl Details {
    /// The window for the connection `edit`, or a new one in `folder`.
    pub fn new(app: &App, edit: Option<String>, folder: String) -> Details {
        let old = edit.as_ref().and_then(|n| app.ftps.iter().find(|e| &e.name == n)).cloned();
        let mut err = String::new();
        let e = match old {
            Some(e) => e,
            None => Entry {
                port: 21,
                protect: account(),
                passive: app.set.on("ftp.standardmaessig_den_passivmo"),
                keep_secs: 90,
                cache: true,
                folder,
                ..Default::default()
            },
        };
        let portable = e.pass.starts_with(vault::PREFIX);
        // "ring:" only exists on Linux: the keyring is asked when it connects
        let kept = portable || e.pass.starts_with("ring:");
        let pass = if kept {
            String::new()
        } else {
            e.secret().unwrap_or_else(|_| {
                err = tr(
                    app.de,
                    "Gespeichertes Passwort nicht lesbar. Ohne Änderung bleibt es erhalten.",
                    "Saved password unavailable. Leave it unchanged to preserve it.",
                )
                .into();
                String::new()
            })
        };
        let (cp, other) = code_index(&e.codepage);
        Details {
            edit,
            tab: 0,
            server: if e.port == 21 { e.host.clone() } else { format!("{}:{}", e.host, e.port) },
            locked: kept || !err.is_empty(),
            portable: portable || !account(),
            phrase: Zeroizing::default(),
            confirm: Zeroizing::default(),
            ask_each_time: e.pass.is_empty(),
            pass,
            cp,
            other,
            use_proxy: !e.proxy.is_empty(),
            pick: form::Pick::default(),
            e,
            err,
        }
    }

    /// The connection as the window says it; Err = what to change first.
    fn entry(&self, app: &App) -> Result<Entry, String> {
        let de = app.de;
        let (host, port) = split_host_port(&self.server).ok_or_else(|| {
            tr(
                de,
                "Bitte den Servernamen eingeben (Name oder Name:Port).",
                "Please type the server name (name or name:port).",
            )
            .to_string()
        })?;
        if !valid_host(&host) {
            return Err(tr(de, "Der Servername ist ungültig.", "The server name is not valid.").into());
        }
        let mut e = self.e.clone();
        e.port = if port == 0 { 21 } else { port };
        e.host = host;
        e.name = match e.name.trim() {
            "" => e.host.clone(),
            n => n.replace(['\t', '\n', '\r'], " "),
        };
        e.user = e.user.trim().to_string();
        e.remote = e.remote.trim().to_string();
        e.local = e.local.trim().to_string();
        (e.cert, e.key) = (e.cert.trim().to_string(), e.key.trim().to_string());
        if let Some(p) = [&e.cert, &e.key].into_iter().find(|p| !p.is_empty() && !Path::new(p).is_file()) {
            return Err(format!("{}: {p}", tr(de, "Die Datei gibt es nicht", "The file does not exist")));
        }
        if !e.local.is_empty() && !Path::new(&e.local).is_dir() {
            return Err(format!(
                "{}: {}",
                tr(de, "Das lokale Verzeichnis gibt es nicht", "The local folder does not exist"),
                e.local
            ));
        }
        e.codepage = match CODES[self.cp].2 {
            Some(n) => n.to_string(),
            None if self.cp == CODES.len() - 1 => match self.other.trim() {
                "" => String::new(),
                t => match t.parse::<u32>() {
                    Ok(n) if n > 0 => n.to_string(),
                    _ => {
                        return Err(tr(
                            de,
                            "Die Codeseite ist eine Zahl, z. B. 1251.",
                            "The code page is a number, e.g. 1251.",
                        )
                        .into())
                    }
                },
            },
            None => String::new(),
        };
        e.proxy = match self.use_proxy {
            true if e.proxy.is_empty() => {
                return Err(tr(de, "Bitte einen Firewall-Server wählen.", "Please choose a firewall server.").into())
            }
            true => e.proxy,
            false => String::new(),
        };
        Ok(e)
    }

    /// Stores the connection in the list; Err = the message to show.
    fn save(&mut self, app: &mut App) -> Result<(), String> {
        let de = app.de;
        let mut e = self.entry(app)?;
        if e.name.chars().count() > 200 {
            return Err(tr(de, "Der Titel ist zu lang.", "The title is too long.").into());
        }
        if app.ftps.iter().any(|x| x.name == e.name && Some(&x.name) != self.edit.as_ref()) {
            return Err(format!("{}: {}", tr(de, "Dieser Titel ist schon vergeben", "This title is taken"), e.name));
        }
        self.set_pass(app, &mut e)?;
        if e.pass.is_empty() {
            e.protect = false;
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        let (stored, to) = (e.pass.clone(), target(&e));
        let previous = match self.edit.as_ref().and_then(|n| find(&app.ftps, n)) {
            Some(i) => {
                // a connection keeps its folder
                e.folder = app.ftps[i].folder.clone();
                Some((i, std::mem::replace(&mut app.ftps[i], e)))
            }
            None => {
                if app.ftps.len() >= MAX_ENTRIES {
                    return Err(tr(de, "Die Liste ist voll.", "The list is full.").into());
                }
                app.ftps.push(e);
                None
            }
        };
        if let Err(err) = app.try_save_conf() {
            if let Some((i, old)) = previous {
                app.ftps[i] = old;
            } else {
                app.ftps.pop();
            }
            return Err(format!(
                "{} ({err})",
                tr(de, "Verbindung konnte nicht gespeichert werden.", "Could not save connection.")
            ));
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        self.keep_in_ring(app, &stored, &to, &previous.map(|p| p.1.pass).unwrap_or_default());
        Ok(())
    }

    /// Puts a new password into the keyring and takes the one it had before out of it.
    #[cfg(all(unix, not(target_os = "macos")))]
    fn keep_in_ring(&mut self, app: &mut App, stored: &str, to: &str, old: &str) {
        ring_gone(app, old);
        let de = app.de;
        let new = stored.starts_with(keyring::PREFIX) && stored != old;
        let Some(slot) = keyring::slot(stored, to).filter(|_| new) else { return };
        let (label, pass) = (format!("Twin Panel: {to}"), Zeroizing::new(std::mem::take(&mut self.pass)));
        app.spawn(tr(de, "Schlüsselbund", "Keyring"), move |_, _| match slot.store(&label, &pass) {
            Ok(()) => Out::Msg(String::new(), String::new(), false),
            Err(e) => {
                let text = "Das Passwort kam nicht in den Schlüsselbund; beim Verbinden wird danach gefragt.";
                Out::Err(format!(
                    "{} ({e})",
                    tr(de, text, "The password is not in the keyring; you will be asked for it on connecting.")
                ))
            }
        });
    }
    /// What the buttons and the requests of one frame ask for; true = the window stays open.
    fn finish(&mut self, app: &mut App, f: Flags, closed: bool) -> bool {
        if f.anon {
            self.e.user = "anonymous".into();
            self.ask_each_time = true;
            self.pass.clear();
        }
        if f.forget {
            set_pin(&mut app.set, &self.e.host, self.e.port, None);
            app.save_conf();
        }
        if f.pick {
            self.pick.open(app, Path::new(&self.e.local));
            return true;
        }
        if f.proxy_new {
            app.tool(Firewall { old: None, e: FirewallForm::default(), err: String::new() });
            return true;
        }
        if let Some(n) = f.proxy_edit {
            app.tool(Firewall { old: Some(n.clone()), e: FirewallForm::of(&app.set, &n), err: String::new() });
            return true;
        }
        if closed || f.cancel {
            return false;
        }
        if f.ok {
            match self.save(app) {
                Ok(()) => return false,
                Err(m) => self.err = m,
            }
        }
        true
    }

    /// The password of the connection `e` as the choices ask for it: none, the saved one, or a new one sealed.
    fn set_pass(&mut self, app: &App, e: &mut Entry) -> Result<(), String> {
        let de = app.de;
        if self.ask_each_time {
            e.pass.clear();
        } else if self.locked && self.pass.is_empty() {
            self.check_destination(app, e)?;
        } else if self.pass.is_empty() {
            return Err(tr(
                de,
                "Passwort eingeben oder bei jeder Verbindung fragen.",
                "Enter a password or ask on each connection.",
            )
            .into());
        } else {
            e.protect = true;
            e.pass = self.seal_pass(de, e)?;
        }
        Ok(())
    }

    /// Without a new password the saved one is kept only when the destination stays the same.
    fn check_destination(&self, app: &App, e: &Entry) -> Result<(), String> {
        let de = app.de;
        if let Some(old) = self.edit.as_ref().and_then(|n| app.ftps.iter().find(|x| &x.name == n)) {
            if (&old.host, old.port, old.ssl, &old.user) != (&e.host, e.port, e.ssl, &e.user) {
                return Err(tr(
                    de,
                    "Neues Ziel. Passwort neu eingeben oder bei jeder Verbindung fragen.",
                    "New destination. Re-enter the password or ask on each connection.",
                )
                .into());
            }
        }
        Ok(())
    }

    /// The typed password sealed with the unlock phrase (portable) or with the account of this Windows user.
    fn seal_pass(&mut self, de: bool, e: &Entry) -> Result<String, String> {
        #[cfg(all(unix, not(target_os = "macos")))]
        if !self.portable {
            return Ok(keyring::number());
        }
        #[cfg(any(windows, target_os = "macos"))]
        if !self.portable {
            return seal(&self.pass).map_err(|_| {
                self.portable = true;
                self.tab = 0;
                tr(
                    de,
                    "Windows-Schutz nicht verfügbar. Hauptpasswort festlegen oder bei jeder Verbindung fragen.",
                    "Windows protection unavailable. Set an unlock phrase or ask on each connection.",
                )
                .to_string()
            });
        }
        if self.phrase.chars().count() < 12 || self.phrase.trim().is_empty() {
            return Err(tr(
                de,
                "Für das Hauptpasswort mindestens 12 Zeichen verwenden.",
                "Use at least 12 characters for the unlock phrase.",
            )
            .into());
        }
        if self.phrase != self.confirm {
            return Err(tr(de, "Die Hauptpasswörter stimmen nicht überein.", "The unlock phrases differ.").into());
        }
        vault::seal(e, &self.pass, &self.phrase)
            .map_err(|_| tr(de, "Verschlüsseln fehlgeschlagen.", "Encryption failed.").to_string())
    }

    /// The password part of the general tab, shown unless the password is asked on each connection.
    fn password_ui(&mut self, ui: &mut egui::Ui, de: bool, w: f32) {
        ui.horizontal(|ui| {
            label(ui, tr(de, "Passwort:", "Password:"));
            ui.add(egui::TextEdit::singleline(&mut self.pass).password(true).desired_width(w));
        });
        if self.locked && self.pass.is_empty() {
            ui.label(tr(
                de,
                "Leer lassen, um das gespeicherte Passwort zu behalten.",
                "Leave blank to keep the saved password.",
            ));
            return;
        }
        if account() {
            ui.checkbox(&mut self.portable, tr(de, "Eigenes Hauptpasswort verwenden", "Use a personal unlock phrase"));
        }
        if !self.portable {
            ui.label(if cfg!(windows) {
                tr(de, "Geschützt durch dein Windows-Konto.", "Protected by your Windows account.")
            } else {
                tr(de, "Liegt im Schlüsselbund deines Kontos.", "Kept in the keyring of your account.")
            });
            return;
        }
        ui.label(tr(
            de,
            "Hauptpasswort nur zum Entsperren, mindestens 12 Zeichen.",
            "Local unlock phrase, at least 12 characters.",
        ));
        for (field, hint) in [
            (&mut self.phrase, tr(de, "Hauptpasswort", "Unlock phrase")),
            (&mut self.confirm, tr(de, "Hauptpasswort wiederholen", "Repeat unlock phrase")),
        ] {
            ui.add(egui::TextEdit::singleline(&mut **field).password(true).hint_text(hint).desired_width(w));
        }
    }

    /// The tab "Allgemeines".
    fn general(&mut self, ui: &mut egui::Ui, de: bool, names: &[String], f: &mut Flags) {
        let w = 260.0;
        ui.horizontal(|ui| {
            label(ui, tr(de, "Titel:", "Title:"));
            ui.add(egui::TextEdit::singleline(&mut self.e.name).desired_width(w));
        });
        ui.horizontal(|ui| {
            label(ui, tr(de, "Servername[:Port]:", "Server name[:port]:"));
            ui.add(egui::TextEdit::singleline(&mut self.server).desired_width(w));
        });
        ui.horizontal(|ui| {
            ui.add_space(step::XS);
            ui.checkbox(&mut self.e.ssl, "FTPS (TLS)").tip(tr(
                de,
                "Verschlüsselt. Wie TLS beginnt, steht unter \"Erweitert\".",
                "Encrypted. How TLS begins is set under \"Advanced\".",
            ));
            let anon = tr(
                de,
                "Ohne eigenes Konto (die E-Mail-Adresse dient als Passwort)",
                "Without an account (the e-mail address serves as password)",
            );
            f.anon |= ui.add(egui::Button::new(anon).min_size(egui::vec2(260.0, 23.0))).clicked();
        });
        ui.horizontal(|ui| {
            label(ui, tr(de, "Benutzername:", "User name:"));
            ui.add(egui::TextEdit::singleline(&mut self.e.user).desired_width(w));
        });
        ui.checkbox(&mut self.ask_each_time, tr(de, "Bei jeder Verbindung fragen", "Ask on each connection"));
        ui.add_enabled_ui(!self.ask_each_time, |ui| self.password_ui(ui, de, w));
        if !self.e.ssl {
            ui.label(tr(de, "FTP überträgt das Passwort unverschlüsselt.", "FTP sends the password unencrypted."));
        }
        ui.horizontal(|ui| {
            label(ui, tr(de, "Entferntes Verz.:", "Remote folder:"));
            ui.add(egui::TextEdit::singleline(&mut self.e.remote).desired_width(w));
        });
        ui.horizontal(|ui| {
            label(ui, tr(de, "Lokales Verz.:", "Local folder:"));
            ui.add(egui::TextEdit::singleline(&mut self.e.local).desired_width(234.0));
            if ui
                .add(egui::Button::new(">>").min_size(egui::vec2(26.0, 22.0)))
                .tip(tr(de, "Verzeichnisbaum", "Folder tree"))
                .clicked()
            {
                f.pick = true;
            }
        });
        ui.checkbox(
            &mut self.e.passive,
            tr(de, "Passiv übertragen (hilft hinter Routern)", "Transfer passively (helps behind routers)"),
        );
        ui.checkbox(&mut self.use_proxy, tr(de, "Über einen Proxy verbinden", "Connect through a proxy"));
        if self.use_proxy && self.e.proxy.is_empty() {
            if let Some(n) = names.first() {
                self.e.proxy = n.clone();
            }
        }
        ui.horizontal(|ui| {
            ui.add_space(step::XL);
            proxy_row(ui, de, "ftp_proxy_pick", names, &mut self.e.proxy, self.use_proxy, f);
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            if ui.button(tr(de, "Erweitert ->", "Advanced ->")).clicked() {
                f.tab = Some(1);
            }
        });
    }

    /// The tab "Erweitert".
    fn advanced(&mut self, ui: &mut egui::Ui, de: bool, f: &mut Flags) {
        let label = |ui: &mut egui::Ui, text: &str| {
            ui.add_sized([150.0, 20.0], egui::Label::new(text));
        };
        ui.horizontal(|ui| {
            label(ui, tr(de, "Sende Befehle:", "Send commands:"));
            ui.add(egui::TextEdit::singleline(&mut self.e.cmds).desired_width(230.0)).tip(tr(
                de,
                "Nach der Anmeldung, durch ; getrennt",
                "After the login, separated by ;",
            ));
        });
        ui.horizontal(|ui| {
            label(ui, tr(de, "Server-Typ:", "Server type:"));
            // only the automatic detection: the other server types are not in this build
            ui.add_enabled_ui(false, |ui| {
                let mut cur = 0;
                form::combo(
                    ui,
                    "ftp_server_type",
                    &mut cur,
                    &[tr(de, "Automatische Erkennung", "Automatic detection")],
                    230.0,
                );
            });
        });
        ui.checkbox(
            &mut self.e.keep,
            tr(de, "Verbindung mit einem Befehl offen halten", "Keep the connection open with a command"),
        );
        ui.horizontal(|ui| {
            ui.add_space(step::XL);
            ui.label(tr(de, "Befehl:", "Command:"));
            ui.add_enabled_ui(self.e.keep, |ui| {
                let mut cur = self.e.keep_cmd;
                if form::combo(ui, "ftp_keep_cmd", &mut cur, &KEEP_CMDS, 80.0) {
                    self.e.keep_cmd = cur;
                }
                ui.label(tr(de, "Sendeintervall: Alle", "Send interval: every"));
                form::number(ui, &mut self.e.keep_secs, 1, 3600, 50.0);
                ui.label("s");
            });
        });
        ui.horizontal(|ui| {
            label(ui, tr(de, "Codierung der Dateinamen:", "Encoding of the file names:"));
            let items: Vec<&str> = CODES.iter().map(|(d, e, _)| if de { *d } else { *e }).collect();
            form::combo(ui, "ftp_codepage", &mut self.cp, &items, 230.0);
            if self.cp == CODES.len() - 1 {
                ui.add(egui::TextEdit::singleline(&mut self.other).desired_width(60.0));
            }
        });
        form::tri(
            ui,
            &mut self.e.mlsd,
            tr(de, "Listen mit MLSD holen (grau: selbst erkennen)", "Get lists with MLSD (grey: detect)"),
        );
        ui.checkbox(&mut self.e.cache, tr(de, "Besuchte Ordner zwischenspeichern", "Keep visited folders in a cache"));
        ui.horizontal(|ui| {
            label(ui, tr(de, "Zeitversatz der Zeiten:", "Time offset of the times:"));
            ui.add(egui::DragValue::new(&mut self.e.time_shift).range(-840..=840).suffix(" min")).tip(tr(
                de,
                "Nur wenn der Server Ortszeit statt UTC meldet: die Minuten dazu, die er vorgeht.",
                "Only if the server sends local time instead of UTC: the minutes it is ahead.",
            ));
        });
        ui.add_enabled_ui(self.e.ssl, |ui| self.tls_rows(ui, de, f));
    }

    /// The part of the tab "Erweitert" about TLS.
    fn tls_rows(&mut self, ui: &mut egui::Ui, de: bool, f: &mut Flags) {
        let label = |ui: &mut egui::Ui, text: &str| {
            ui.add_sized([150.0, 20.0], egui::Label::new(text));
        };
        ui.horizontal(|ui| {
            label(ui, tr(de, "TLS beginnt:", "TLS begins:"));
            let items = [
                tr(de, "Automatisch (sofort nur auf Port 990)", "Automatic (at once only on port 990)"),
                tr(de, "Auf Anforderung (AUTH TLS)", "On request (AUTH TLS)"),
                tr(de, "Sofort (implizit)", "At once (implicit)"),
            ];
            let mut cur = self.e.implicit.map_or(0, |i| 1 + i as usize);
            if form::combo(ui, "ftp_implicit", &mut cur, &items, 230.0) {
                self.e.implicit = [None, Some(false), Some(true)][cur];
            }
        });
        for (text, field, hint) in [
            (
                tr(de, "Client-Zertifikat:", "Client certificate:"),
                &mut self.e.cert,
                tr(de, "PEM-Datei, leer = keines", "PEM file, empty = none"),
            ),
            (
                tr(de, "Schlüssel dazu:", "Its key:"),
                &mut self.e.key,
                tr(de, "PEM-Datei, leer = im Zertifikat", "PEM file, empty = with the certificate"),
            ),
        ] {
            ui.horizontal(|ui| {
                label(ui, text);
                ui.add(egui::TextEdit::singleline(field).hint_text(hint).desired_width(230.0));
            });
        }
        // no PKCS#12: the small crate for it rests since 2022, the kept one stands on unfinished versions of others
        if [&self.e.cert, &self.e.key].iter().any(|f| is_pkcs12(f)) {
            ui.label(tr(
                de,
                "Dateien .p12 und .pfx gehen hier nicht. So wird eine PEM-Datei daraus:",
                "Files .p12 and .pfx do not work here. This makes a PEM file of one:",
            ));
            ui.monospace("openssl pkcs12 -in me.p12 -out me.pem -nodes");
            ui.label(tr(
                de,
                "Der Schlüssel steht darin offen: Die Datei gehört in einen Ordner, den nur Sie lesen können.",
                "The key is readable in it: the file belongs in a folder that only you can read.",
            ));
        }
        if let Some(p) = f.pin.clone() {
            ui.horizontal(|ui| {
                label(ui, tr(de, "Vertrautes Zertifikat:", "Trusted certificate:"));
                ui.label(format!("{}…", print_text(&p[..p.len().min(16)]))).tip(print_text(&p));
                f.forget |= ui.button(tr(de, "Vergessen", "Forget")).clicked();
            });
        }
    }
}
/// A certificate with its key in the form Windows and browsers export.
fn is_pkcs12(file: &str) -> bool {
    let f = file.trim().to_lowercase();
    f.ends_with(".p12") || f.ends_with(".pfx")
}

impl form::Tool for Details {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        if self.pick.is_open() {
            if let Some(dir) = self.pick.show(app, ctx, enter) {
                self.e.local = dir.text();
            }
            return true;
        }
        let de = app.de;
        let names = firewall_names(&app.set);
        let mut tab = self.tab;
        let mut f = Flags { pin: pin(&app.set, &self.e.host, self.e.port), ..Default::default() };
        let closed = form::window(ctx, "ftpdetails", tr(de, "FTP-Verbindung", "FTP connection"), 394.0, |ui| {
            form::tabs(ui, &mut tab, &[tr(de, "Allgemeines", "General"), tr(de, "Erweitert", "Advanced")]);
            if tab == 0 {
                self.general(ui, de, &names, &mut f);
            } else {
                self.advanced(ui, de, &mut f);
            }
            if !self.err.is_empty() {
                ui.colored_label(ui.visuals().error_fg_color, self.err.as_str());
            }
            ui.horizontal(|ui| {
                f.ok = ui.add(egui::Button::new("OK").min_size(egui::vec2(90.0, 23.0))).clicked();
                f.cancel =
                    ui.add(egui::Button::new(tr(de, "Abbrechen", "Cancel")).min_size(egui::vec2(90.0, 23.0))).clicked();
            });
        });
        self.tab = f.tab.unwrap_or(tab);
        self.finish(app, f, closed)
    }
}

/// A firewall server: its type, the server, a login. Its password is kept sealed.
pub struct Firewall {
    old: Option<String>,
    e: FirewallForm,
    err: String,
}

impl form::Tool for Firewall {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        let de = app.de;
        let mut ok = enter;
        let mut cancel = false;
        use ftp::ProxyKind::*;
        let kinds =
            ["HTTP (CONNECT)", "SOCKS5", "SOCKS4a", "FTP: USER name@server", "FTP: SITE server", "FTP: OPEN server"];
        let order = [Http, Socks5, Socks4, User, Site, Open];
        let closed = form::window(ctx, "ftpfirewall", tr(de, "Firewall-Server", "Firewall server"), 380.0, |ui| {
            let label = |ui: &mut egui::Ui, text: &str| {
                ui.add_sized([110.0, 20.0], egui::Label::new(text));
            };
            ui.horizontal(|ui| {
                label(ui, tr(de, "Titel:", "Title:"));
                ui.add(egui::TextEdit::singleline(&mut self.e.name).desired_width(250.0));
            });
            ui.horizontal(|ui| {
                label(ui, tr(de, "Typ:", "Type:"));
                let mut kind = order.iter().position(|k| *k == self.e.kind).unwrap_or(0);
                if form::combo(ui, "ftp_fw_kind", &mut kind, &kinds, 250.0) {
                    self.e.kind = order[kind];
                }
            });
            ui.horizontal(|ui| {
                label(ui, tr(de, "Server[:Port]:", "Server[:port]:"));
                ui.add(egui::TextEdit::singleline(&mut self.e.server).desired_width(250.0));
            });
            ui.horizontal(|ui| {
                label(ui, tr(de, "Benutzername:", "User name:"));
                ui.add(egui::TextEdit::singleline(&mut self.e.user).desired_width(250.0));
            });
            ui.horizontal(|ui| {
                label(ui, tr(de, "Passwort:", "Password:"));
                ui.add(egui::TextEdit::singleline(&mut self.e.pass).password(true).desired_width(250.0));
            });
            if !self.err.is_empty() {
                ui.colored_label(ui.visuals().error_fg_color, self.err.as_str());
            }
            more::buttons(ui, |ui| {
                ok |= more::push(ui, "OK");
                cancel = more::push(ui, tr(de, "Abbrechen", "Cancel"));
            });
        });
        if cancel || closed {
            return false;
        }
        if !ok {
            return true;
        }
        match self.store(app) {
            Ok(()) => false,
            Err(m) => {
                self.err = m;
                true
            }
        }
    }
}

impl Firewall {
    /// Writes the server into the settings; Err = what to change first.
    fn store(&mut self, app: &mut App) -> Result<(), String> {
        let de = app.de;
        let name = self.e.name.trim().replace(['\t', '\n', '\r'], " ");
        let (host, port) = match split_host_port(&self.e.server) {
            Some((h, 0)) => (h, self.e.kind.usual_port()),
            Some(hp) => hp,
            None => {
                return Err(tr(
                    de,
                    "Bitte den Server eingeben (Name oder Name:Port).",
                    "Please type the server (name or name:port).",
                )
                .into())
            }
        };
        if name.is_empty() {
            return Err(tr(de, "Bitte einen Titel eingeben.", "Please type a title.").into());
        }
        let mut rows = firewalls(&app.set);
        if rows.iter().any(|r| r.first().is_some_and(|n| *n == name) && Some(&name) != self.old.as_ref()) {
            return Err(tr(de, "Dieser Titel ist schon vergeben.", "This title is taken.").into());
        }
        if rows.len() >= 20 && self.old.is_none() {
            return Err(tr(de, "Es gibt schon 20 Firewall-Server.", "There are already 20 firewall servers.").into());
        }
        let sealed = seal(&self.e.pass).map_err(|m| {
            format!(
                "{}: {m}",
                tr(
                    de,
                    "Das Passwort des Firewall-Servers lässt sich nicht schützen",
                    "The password of the firewall server cannot be protected"
                )
            )
        })?;
        let row = vec![
            name.clone(),
            self.e.kind.record().to_string(),
            host,
            port.to_string(),
            self.e.user.trim().to_string(),
            sealed,
        ];
        match self.old.as_ref().and_then(|o| rows.iter().position(|r| r.first() == Some(o))) {
            Some(i) => rows[i] = row,
            None => rows.push(row),
        }
        app.set.set_recs(PROXY, &rows);
        // the connections that named the old title follow the new one
        if let Some(old) = &self.old {
            for e in app.ftps.iter_mut().filter(|e| &e.proxy == old) {
                e.proxy = name.clone();
            }
        }
        app.save_conf();
        Ok(())
    }
}
/// The quick connection (Ctrl+N: connect now) and "Neue URL..." (the URL becomes a saved connection, not connected).
pub struct Quick {
    url: bool,
    text: String,
    anon: bool,
    proxy_on: bool,
    proxy: String,
    err: String,
}

impl form::Tool for Quick {
    fn show(&mut self, app: &mut App, ctx: &egui::Context, enter: bool) -> bool {
        let de = app.de;
        let hist = form::history(&app.set, "ftpquick");
        let names = firewall_names(&app.set);
        let mut ok = enter;
        let mut cancel = false;
        let mut f = Flags::default();
        let title =
            if self.url { tr(de, "Neue URL", "New URL") } else { tr(de, "Schnellverbindung", "Quick connection") };
        let closed = form::window(ctx, "ftpquick", title, 360.0, |ui| {
            ui.label(tr(de, "Verbinden mit (Server oder URL):", "Connect to (server or URL):"));
            let te =
                form::field(ui, "ftp_quick", tr(de, "Server oder URL", "Server or URL"), &mut self.text, &hist, 340.0);
            if self.text.is_empty() {
                te.request_focus();
            }
            ui.checkbox(&mut self.anon, tr(de, "Anonyme Verbindung", "Anonymous connection"));
            ui.checkbox(&mut self.proxy_on, tr(de, "Über einen Proxy verbinden", "Connect through a proxy"));
            ui.horizontal(|ui| {
                ui.add_space(step::XL);
                proxy_row(ui, de, "ftp_quick_proxy", &names, &mut self.proxy, self.proxy_on, &mut f);
            });
            if !self.err.is_empty() {
                ui.colored_label(ui.visuals().error_fg_color, self.err.as_str());
            }
            more::buttons(ui, |ui| {
                ok |= more::push(ui, "OK");
                cancel = more::push(ui, tr(de, "Abbrechen", "Cancel"));
            });
        });
        if let Some(n) = f.proxy_edit {
            app.tool(Firewall { old: Some(n.clone()), e: FirewallForm::of(&app.set, &n), err: String::new() });
            return true;
        }
        if f.proxy_new {
            app.tool(Firewall { old: None, e: FirewallForm::default(), err: String::new() });
            return true;
        }
        if cancel || closed {
            return false;
        }
        if !ok {
            return true;
        }
        if !self.url && ftpget::is_web(self.text.trim()) {
            app.get_window(self.text.trim());
            return false;
        }
        let Some(a) = self.address(de) else {
            return true;
        };
        // Passwords supplied in a URL belong to this connection only.
        if a.pass.is_empty() {
            form::remember(&mut app.set, "ftpquick", self.text.trim());
        }
        let e = self.entry(app, a);
        if self.url {
            return self.add_url(app, e);
        }
        app.save_conf();
        app.ftp_with_pass(e);
        false
    }
}

impl Quick {
    /// The typed address, with the firewall choice checked; a problem is said in the window.
    fn address(&mut self, de: bool) -> Option<Address> {
        let a = match parse_address(&self.text, de) {
            Ok(a) => a,
            Err(m) => {
                self.err = m;
                return None;
            }
        };
        if self.proxy_on && self.proxy.is_empty() {
            self.err = tr(de, "Bitte einen Firewall-Server wählen.", "Please choose a firewall server.").into();
            return None;
        }
        Some(a)
    }

    /// The connection that the typed address names; anonymous logins get the fixed mail address as password.
    fn entry(&self, app: &App, a: Address) -> Entry {
        let anon = self.anon && a.user.is_empty();
        let mut e = Entry::of_address(&a, &app.set);
        if anon {
            (e.user, e.pass) = ("anonymous".into(), ANON_PASS.into());
        }
        if self.proxy_on {
            e.proxy = self.proxy.clone();
        }
        e
    }

    /// A URL goes into the list without its password, instead of connecting; true = the window stays open.
    fn add_url(&mut self, app: &mut App, mut e: Entry) -> bool {
        if app.ftps.len() >= MAX_ENTRIES {
            self.err = tr(app.de, "Die Liste ist voll.", "The list is full.").into();
            return true;
        }
        e.pass.clear();
        e.name = free_name(&app.ftps, &e.host);
        app.ftps.push(e);
        app.save_conf();
        false
    }
}
/// The certificate accepted for a server.
fn pin(set: &conf::Settings, host: &str, port: u16) -> Option<String> {
    let at = format!("{host}:{port}").to_lowercase();
    set.recs(PINS).into_iter().find(|r| r.len() == 2 && r[0] == at).map(|mut r| r.remove(1))
}

/// Keeps `print` as the only certificate of a server; None forgets it.
fn set_pin(set: &mut conf::Settings, host: &str, port: u16, print: Option<&str>) {
    let at = format!("{host}:{port}").to_lowercase();
    let mut recs = set.recs(PINS);
    recs.retain(|r| r[0] != at);
    // the newest first: the list keeps a limited number
    if let Some(p) = print {
        recs.insert(0, vec![at, p.to_string()]);
    }
    set.set_recs(PINS, &recs);
}

/// A fingerprint as certificate windows show it: "AB:CD:...", 16 bytes in a row.
fn print_text(p: &str) -> String {
    let pairs: Vec<String> = p.as_bytes().chunks(2).map(|b| String::from_utf8_lossy(b).to_uppercase()).collect();
    pairs.chunks(16).map(|c| c.join(":")).collect::<Vec<_>>().join("\n")
}

/// The question about a certificate the system does not trust, or that is not the one accepted before.
struct CertAsk {
    login: ftp::Login,
    cd: Option<String>,
    side: usize,
    bad: ftp::BadCert,
}

impl form::Tool for CertAsk {
    // Enter does nothing here: trusting a server is a decision, not a habit
    fn show(&mut self, app: &mut App, ctx: &egui::Context, _enter: bool) -> bool {
        let de = app.de;
        let changed = self.bad.why == ftp::Why::Changed;
        let title = match changed {
            true => tr(
                de,
                "Achtung: Das Zertifikat des Servers ist ein anderes",
                "Warning: the server's certificate is a different one",
            ),
            false => tr(de, "Zertifikat des Servers prüfen", "Check the server's certificate"),
        };
        let why = match self.bad.why {
            ftp::Why::Changed => tr(
                de,
                "Der Server zeigt nicht mehr das Zertifikat, dem du vertraut hast. Entweder wurde es erneuert, oder jemand gibt sich als dieser Server aus. Frage den Betreiber, bevor du vertraust.",
                "The server no longer shows the certificate you trusted. Either it was renewed, or somebody pretends to be this server. Ask its operator before you trust it.",
            ),
            ftp::Why::Issuer => tr(
                de,
                "Es ist selbst ausgestellt oder von einer Stelle, die dieser Computer nicht kennt.",
                "It is self-signed, or from an authority this computer does not know.",
            ),
            ftp::Why::Name => tr(de, "Es ist für einen anderen Servernamen ausgestellt.", "It was issued for another server name."),
            ftp::Why::Time => tr(de, "Es ist abgelaufen oder noch nicht gültig.", "It has expired or is not valid yet."),
            ftp::Why::Other => tr(de, "Es ist ungültig.", "It is not valid."),
        };
        let (mut yes, mut no) = (false, false);
        let closed = form::window(ctx, "ftpcert", title, 480.0, |ui| {
            ui.label(format!("{}:{}", self.login.host, self.login.port));
            ui.label(why);
            if let Some(old) = self.login.conf.trust.pin.as_ref().filter(|_| changed) {
                ui.label(tr(de, "Bisher, SHA-256:", "Until now, SHA-256:"));
                ui.monospace(print_text(old));
            }
            ui.label(tr(de, "Fingerabdruck, SHA-256:", "Fingerprint, SHA-256:"));
            ui.monospace(print_text(&self.bad.print));
            ui.label(tr(
                de,
                "Vertraue nur, wenn der Fingerabdruck stimmt. Danach gilt für diesen Server nur noch dieses Zertifikat.",
                "Trust it only when the fingerprint is right. From then on only this certificate counts for this server.",
            ));
            more::buttons(ui, |ui| {
                yes = more::push(ui, tr(de, "Vertrauen", "Trust"));
                no = more::push(ui, tr(de, "Abbrechen", "Cancel"));
            });
        });
        if yes {
            set_pin(&mut app.set, &self.login.host, self.login.port, Some(&self.bad.print));
            app.save_conf();
            self.login.conf.trust.pin = Some(self.bad.print.clone());
            app.ftp_open(self.login.clone(), self.cd.clone(), self.side);
        }
        !(yes || no || closed)
    }
}

/// A typed `ftp://` address: the open connection changes its folder, or a new one is made.
/// `side` = the panel it is for, None = the settings say where connections go.
pub fn open_address(app: &mut App, text: &str, side: Option<usize>) {
    let mut q =
        Quick { url: false, text: text.into(), anon: false, proxy_on: false, proxy: String::new(), err: String::new() };
    let Some(a) = q.address(app.de) else { return app.error(q.err) };
    let mut e = q.entry(app, a);
    let asked = |user: &str| e.user.is_empty() || e.user == user;
    if let Some(link) = app.link_to(&e.endpoint()).filter(|l| !e.remote.is_empty() && asked(&l.name())) {
        return app.ftp_show(side.unwrap_or(app.ftp_panel()), link, &e.remote, None);
    }
    // a server that is saved brings its login along, but none without TLS for an address that asks for it
    let saved = |k: &&Entry| {
        !k.dir && k.host.eq_ignore_ascii_case(&e.host) && k.port == e.port && asked(&k.user) && (k.ssl || !e.ssl)
    };
    if let Some(known) = app.ftps.iter().find(saved).filter(|_| e.pass.is_empty()).cloned() {
        let remote = std::mem::replace(&mut e, known).remote;
        if !remote.is_empty() {
            e.remote = remote;
        }
    }
    if side.is_some() {
        // a step back in the history leaves the other panel alone
        (e.side, e.local) = (side, String::new());
    }
    app.ftp_with_pass(e);
}

impl App {
    /// The panel the remote folder of a new connection goes to (the setting "ftp.neu_in").
    pub fn ftp_panel(&self) -> usize {
        match self.set.num("ftp.neu_in", 0, 3) {
            1 => 0,
            2 => 1,
            3 => 1 - self.active,
            _ => self.active,
        }
    }

    /// All a connection needs, from what its entry says; `typed` is a password typed for this connection only.
    /// What this program cannot do is refused before anything is started.
    pub fn ftp_login(&self, e: &Entry, typed: Option<String>) -> Result<ftp::Login, String> {
        let de = self.de;
        if let Some(m) = refusal(e, de) {
            return Err(m);
        }
        let proxy = firewall(&self.set, &e.proxy, self.de)?;
        if e.ssl && proxy.as_ref().is_some_and(|p| p.kind.by_login()) {
            return Err(tr(
                de,
                "FTPS geht nicht über einen Firewall-Server, der selbst FTP spricht. HTTP oder SOCKS geht.",
                "FTPS does not work through a firewall server that speaks FTP itself. HTTP or SOCKS does.",
            )
            .into());
        }
        let pass = match typed {
            Some(p) => p,
            None => e.secret()?,
        };
        let pass = if pass.is_empty() && is_anonymous(&e.user) { ANON_PASS.to_string() } else { pass };
        let user = if e.user.trim().is_empty() { "anonymous".to_string() } else { e.user.trim().to_string() };
        let conf = self.ftp_conf(ftp::Conf {
            tls: e.ssl,
            passive: e.passive,
            init: e.cmds.split(';').map(str::trim).filter(|c| !c.is_empty()).map(String::from).collect(),
            keep: e.keep.then(|| (KEEP_CMDS[e.keep_cmd.min(KEEP_CMDS.len() - 1)].to_string(), e.keep_secs)),
            codepage: codepage_of(e),
            mlsd: e.mlsd,
            time_shift: e.time_shift,
            cache: e.cache,
            proxy,
            implicit: e.implicit,
            trust: ftp::Trust { pin: pin(&self.set, &e.host, e.port), cert: e.cert.clone(), key: e.key.clone() },
            ..Default::default()
        });
        Ok(ftp::Login { host: e.host.clone(), port: e.port, user, pass, conf })
    }

    /// Connects with what the connection says.
    pub fn ftp_go(&mut self, e: &Entry, typed: Option<String>) -> Result<(), String> {
        let login = self.ftp_login(e, typed)?;
        let local = e.local.trim();
        if !local.is_empty() && !Path::new(local).is_dir() {
            return Err(format!(
                "{}: {local}",
                tr(self.de, "Das lokale Verzeichnis gibt es nicht", "The local folder does not exist")
            ));
        }
        let side = e.side.unwrap_or(self.ftp_panel());
        self.ftp_open(login, Some(e.remote.trim().to_string()).filter(|r| !r.is_empty()), side);
        if !local.is_empty() {
            // the local folder shows in the panel the remote folder does not go to
            let other = 1 - side;
            self.goto(other, PathBuf::from(local), None, None);
        }
        Ok(())
    }

    /// Opens a connection in the background; panel `i` then shows the folder `cd`, else the server's home. A
    /// connection of the other panel stays as it is.
    pub fn ftp_open(&mut self, login: ftp::Login, cd: Option<String>, i: usize) {
        let de = self.de;
        self.ftp_spawn(&format!("FTP: {}", login.host), move |stop, _| {
            let link = Link::to(login.clone());
            let got = link.run(stop, |c| {
                let (dir, note) = start_in(c, cd.as_deref(), de);
                let items = c.list(&dir)?;
                Ok((dir, note, items))
            });
            match got {
                Ok((dir, note, items)) => Out::Then(Box::new(move |app| {
                    app.ftp_shown(i, link, dir, items, None);
                    if let Some(note) = note {
                        app.info("FTP", note);
                    }
                })),
                Err(_) if stop.load(Relaxed) => extra::fail(super::ftpcopy::cancelled()),
                Err(e) => match ftp::BadCert::of(&e) {
                    Some(bad) => Out::Then(Box::new(move |app| app.tool(CertAsk { login, cd, side: i, bad }))),
                    None => Out::Err(e.to_string()),
                },
            }
        });
    }

    /// Connects with the password the keyring holds, asking for it when there is none.
    #[cfg(all(unix, not(target_os = "macos")))]
    fn ftp_from_keyring(&mut self, e: Entry) {
        let slot = keyring::slot(&e.pass, &target(&e));
        self.spawn(tr(self.de, "Schlüsselbund", "Keyring"), move |_, _| {
            let pass = slot.and_then(|s| s.load());
            Out::Then(Box::new(move |app: &mut App| match pass {
                Some(p) => {
                    if let Err(m) = app.ftp_go(&e, Some(p)) {
                        app.error(m);
                    }
                }
                None => app.tool(PassAsk { e, typed: Zeroizing::default(), unlock: false, failed: false }),
            }))
        })
    }

    /// Connects, asking for the password first when the connection has none saved.
    pub fn ftp_with_pass(&mut self, e: Entry) {
        let unlock = e.pass.starts_with(vault::PREFIX);
        #[cfg(all(unix, not(target_os = "macos")))]
        if e.pass.starts_with(keyring::PREFIX) && refusal(&e, self.de).is_none() {
            return self.ftp_from_keyring(e);
        }
        let needs = unlock || e.secret().map(|p| p.is_empty() && !is_anonymous(&e.user)).unwrap_or(true);
        if needs && refusal(&e, self.de).is_none() {
            self.tool(PassAsk { e, typed: Zeroizing::default(), unlock, failed: false });
            return;
        }
        if let Err(m) = self.ftp_go(&e, None) {
            self.error(m);
        }
    }

    /// The connection list (Ctrl+F, the menu, the command line); `pick` = the connection under the cursor.
    pub fn ftp_list_window(&mut self, pick: Option<&str>) {
        self.tool(List { sel: pick.map(String::from) });
    }

    /// The quick connection (Ctrl+N).
    pub fn ftp_quick_window(&mut self) {
        self.tool(Quick {
            url: false,
            text: String::new(),
            anon: false,
            proxy_on: false,
            proxy: String::new(),
            err: String::new(),
        });
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    fn conn(name: &str, folder: &str) -> Entry {
        Entry { name: name.into(), host: "example.org".into(), port: 21, folder: folder.into(), ..Default::default() }
    }

    fn dir(name: &str) -> Entry {
        Entry { name: name.into(), dir: true, ..Default::default() }
    }

    /// The stand-in server's command log.
    fn seen(fs: &ftp::FakeFs) -> String {
        String::from_utf8(fs.lock().unwrap().get("/.seen").cloned().flatten().unwrap()).unwrap()
    }

    #[test]
    fn certificates_of_the_wrong_kind_are_known_by_their_name() {
        assert!(is_pkcs12(" C:\\me.PFX ") && is_pkcs12("/me.p12"));
        assert!(!is_pkcs12("") && !is_pkcs12("/p12/me.pem"));
    }

    #[test]
    fn addresses_and_urls() {
        let a = parse_address("ftp://me:s%20x@example.org:2121/pub/a%20b", true).unwrap();
        assert_eq!(
            (a.host.as_str(), a.port, a.user.as_str(), a.pass.as_str(), a.path.as_str()),
            ("example.org", 2121, "me", "s x", "/pub/a b")
        );
        // the last "@" ends the login part, so a password may hold one
        let a = parse_address("ftp://me:p@ss@host", true).unwrap();
        assert_eq!((a.user.as_str(), a.pass.as_str(), a.host.as_str(), a.port), ("me", "p@ss", "host", 21));
        assert_eq!(parse_address("[::1]:2121", true).unwrap().host, "::1");
        assert_eq!(parse_address("  example.org  ", true).unwrap().host, "example.org");
        assert!(parse_address("ftps://secure.example", true).unwrap().ssl);
        assert!(!parse_address("ftp://plain.example", true).unwrap().ssl);
        for bad in ["", "ftp://", "ftp://host:0", "ftp://host:70000", "ftp://ho st", "http://x"] {
            let (de, en) = (parse_address(bad, true).unwrap_err(), parse_address(bad, false).unwrap_err());
            assert_ne!(de, en, "{bad}: each window in its language");
        }
        assert_eq!(split_host_port("example.org:2121"), Some(("example.org".into(), 2121)));
        assert_eq!(split_host_port("[::1]:21"), Some(("::1".into(), 21)));
        assert_eq!(split_host_port("example.org"), Some(("example.org".into(), 0)));
        assert_eq!(split_host_port("example.org:x"), None);
    }

    #[test]
    fn records_round_trip_and_old_lines_still_read() {
        let e = Entry {
            name: "Test\tTab%".into(),
            host: "example.org".into(),
            port: 2121,
            user: "me".into(),
            passive: true,
            pass: "p%w\tx".into(),
            remote: "/pub".into(),
            local: "/tmp".into(),
            cmds: "OPTS X;SITE Y".into(),
            keep: true,
            keep_cmd: 2,
            keep_secs: 30,
            codepage: "1251".into(),
            mlsd: Some(false),
            cache: true,
            proxy: "fw".into(),
            folder: "Folder".into(),
            implicit: Some(true),
            cert: "/me.pem".into(),
            ..Default::default()
        };
        assert_eq!(Entry::parse(&e.line()).unwrap(), e);
        // the lines of the first versions: name, host, port, user; the passive flag only from the fifth field on
        let old = Entry::parse("Test\texample.org\t2121\tme\t0").unwrap();
        assert_eq!((old.port, old.passive, old.mlsd, old.cache, old.codepage.as_str()), (2121, false, None, false, ""));
        assert!(Entry::parse("Test\texample.org\t2121\tme").unwrap().passive);
        assert!(Entry::parse("\thost").is_none());
    }

    #[test]
    fn legacy_passwords_and_invalid_records() {
        assert_eq!(seal("").unwrap(), "");
        assert_eq!(open_secret("secret").unwrap(), "secret");
        assert_eq!(unhex(&hex(&[0, 15, 255])).unwrap(), [0, 15, 255]);
        assert!(unhex("abc").is_none());
        assert!(open_secret("dpapi:zz").is_err());
        #[cfg(not(windows))]
        assert!(seal("geheim").is_err(), "account protection is Windows-only");
    }

    #[test]
    fn saved_ftps_password_uses_account_or_portable_protection() {
        let mut app = App::new(Some(PathBuf::from("unused.png")));
        let mut form = Details::new(&app, None, String::new());
        form.server = "files.example.org".into();
        form.e.user = "example".into();
        form.e.ssl = true;
        form.ask_each_time = false;
        form.pass = "pass-ä-🔒".into();
        if cfg!(windows) {
            match sys::protect(b"probe") {
                Ok(_) => {
                    form.save(&mut app).unwrap();
                    let saved = app.ftps.pop().unwrap();
                    assert!(saved.pass.starts_with("dpapi:"));
                    assert_eq!(saved.secret().unwrap(), form.pass);
                }
                Err(err) => {
                    eprintln!("Windows protection unavailable ({err}), verifying fallback");
                    assert!(form.save(&mut app).is_err());
                    assert!(form.portable && app.ftps.is_empty());
                }
            }
        }
        form.portable = true;
        form.phrase.push_str("synthetic unlock phrase");
        assert!(form.save(&mut app).is_err());
        assert!(app.ftps.is_empty());
        form.confirm = form.phrase.clone();
        form.save(&mut app).unwrap();
        let line = app.ftps[0].line();
        assert!(!line.contains(&form.pass) && !line.contains(form.phrase.as_str()));
        let mut saved = Entry::parse(&line).unwrap();
        assert!(saved.ssl && saved.protect && saved.secret().is_err());
        assert_eq!(vault::open(&saved, &form.phrase).unwrap(), form.pass);
        assert!(vault::open(&saved, "wrong passphrase").is_err());
        saved.ssl = false;
        assert!(vault::open(&saved, &form.phrase).is_err());
        saved.ssl = true;
        app.ftp_with_pass(saved.clone());
        assert!(matches!(app.dlg, Dlg::Tool(_)));
        let mut edit = Details::new(&app, Some(saved.name.clone()), String::new());
        edit.e.remote = "/docs".into();
        edit.save(&mut app).unwrap();
        assert_eq!(app.ftps[0].pass, saved.pass);
        edit.server = "elsewhere.example.org".into();
        assert!(edit.save(&mut app).is_err());
    }

    #[test]
    fn protected_data_survives_unrelated_edits_and_prompt_mode_saves_no_secret() {
        let mut app = App::new(Some(PathBuf::from("unused.png")));
        let mut e = conn("saved", "");
        e.user = "example".into();
        e.pass = "dpapi:zz".into();
        e.protect = true;
        app.ftps.push(e);
        let mut details = Details::new(&app, Some("saved".into()), String::new());
        assert!(details.locked);
        details.e.remote = "/new".into();
        details.save(&mut app).unwrap();
        assert_eq!(app.ftps[0].pass, "dpapi:zz");
        assert!(app.ftps[0].protect);
        assert_eq!(app.ftps[0].remote, "/new");
        details.ask_each_time = true;
        details.pass = "transient".into();
        details.save(&mut app).unwrap();
        assert!(app.ftps[0].pass.is_empty() && !app.ftps[0].protect);
        assert!(!app.ftps[0].line().contains("transient"));
        app.ftp_with_pass(app.ftps[0].clone());
        assert!(matches!(app.dlg, Dlg::Tool(_)));
    }

    #[test]
    fn what_is_not_connected_is_said_first() {
        assert!(refusal(&Entry { ssl: true, ..Default::default() }, false).is_none());
        assert!(refusal(&Entry { proxy: "fw".into(), passive: false, ..Default::default() }, true).is_some());
        assert!(refusal(&Entry { proxy: "fw".into(), passive: true, ..Default::default() }, true).is_none());
        assert!(refusal(&Entry::default(), true).is_none());
    }

    #[test]
    fn the_list_shows_folders_and_moves_connections_into_them() {
        let mut list = vec![conn("a", ""), dir("F"), conn("b", "F"), conn("c", "Gone")];
        // the top level first (a, and c whose folder is gone), then folder F with b
        assert_eq!(rows(&list), vec![0, 3, 1, 2]);
        assert!(move_entry(&mut list, "a", "F"));
        assert_eq!(list[0].folder, "F");
        assert!(!move_entry(&mut list, "a", "F"), "already there");
        assert!(!move_entry(&mut list, "F", ""), "folders stay where they are");
        assert!(!move_entry(&mut list, "a", "Nope"), "no such folder");
        assert!(move_entry(&mut list, "a", ""));
        assert_eq!(list[0].folder, "");
    }

    #[test]
    fn names_are_kept_unique_and_codes_map_to_the_list() {
        let list = vec![conn("a", ""), conn("a (2)", "")];
        assert_eq!(free_name(&list, "b"), "b");
        assert_eq!(free_name(&list, "a"), "a (3)");
        assert_eq!(code_index(""), (0, String::new()));
        assert_eq!(code_index("1251"), (5, String::new()));
        assert_eq!(code_index("777"), (CODES.len() - 1, "777".to_string()));
        assert_eq!(CODES.len(), 22);
    }

    #[test]
    fn login_commands_folders_listings_and_the_cache_reach_the_server() {
        let (port, fs) = ftp::fake_server(&[("/pub/a.txt", b"x")]);
        let stop = AtomicBool::new(false);
        let conf = ftp::Conf { init: vec!["NOOP".into()], mlsd: Some(false), cache: true, ..Default::default() };
        let mut c = ftp::Ftp::connect("127.0.0.1", port, "me", "pw", conf, &stop).unwrap();
        // the start folder: shown when it is there, a note when it is not
        assert_eq!(start_in(&mut c, Some("/pub"), true), ("/pub".into(), None));
        assert!(start_in(&mut c, Some("/nope"), true).1.is_some());
        assert!(seen(&fs).lines().any(|l| l == "NOOP"), "the login command was sent");
        // the cache: the folder is listed once until it is forgotten
        c.list("/pub").unwrap();
        c.list("/pub").unwrap();
        assert_eq!(seen(&fs).lines().filter(|l| l.starts_with("LIST")).count(), 1);
        c.forget();
        c.list("/pub").unwrap();
        assert_eq!(seen(&fs).lines().filter(|l| l.starts_with("LIST")).count(), 2);
        assert!(!seen(&fs).lines().any(|l| l.starts_with("MLSD")), "MLSD off by the setting");
        c.quit();
    }

    #[test]
    fn the_keep_alive_command_is_sent_when_the_connection_is_idle() {
        let (port, fs) = ftp::fake_server(&[]);
        let stop = AtomicBool::new(false);
        let conf = ftp::Conf { keep: Some(("PWD".into(), 90)), ..Default::default() };
        let mut c = ftp::Ftp::connect("127.0.0.1", port, "me", "pw", conf, &stop).unwrap();
        assert!(c.keep_in().unwrap() > Duration::from_secs(60));
        c.keep().unwrap();
        assert!(!seen(&fs).lines().any(|l| l == "PWD"), "not yet due");
        c.last = std::time::Instant::now() - Duration::from_secs(200);
        c.keep().unwrap();
        assert!(seen(&fs).lines().any(|l| l == "PWD"), "sent when due");
        c.quit();
    }

    #[test]
    fn the_settings_keep_the_firewall_records_apart() {
        let mut set = conf::Settings::default();
        set.set_recs(
            PROXY,
            &[vec!["fw".into(), "socks".into(), "proxy.example".into(), "1080".into(), "".into(), "".into()]],
        );
        let fw = firewall(&set, "fw", true).unwrap().unwrap();
        assert_eq!((fw.kind, fw.host.as_str(), fw.port), (ftp::ProxyKind::Socks5, "proxy.example", 1080));
        assert_eq!(ftp::ProxyKind::from_record("socks4"), ftp::ProxyKind::Socks4);
        assert!(firewall(&set, "missing", true).is_err());
        assert!(firewall(&set, "", true).unwrap().is_none());
        assert_eq!(firewall_names(&set), vec!["fw".to_string()]);
    }
}
