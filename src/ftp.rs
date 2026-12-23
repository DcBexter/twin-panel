//! FTP and FTPS client: passive and PORT mode, binary and text transfers, packed transfers (MODE Z),
//! transfers that are taken up again when the data stops.
#[path = "ftp_transport.rs"]
mod transport;
pub use transport::{crypto, BadCert, Trust, Why};
use transport::{Channel, Security};
#[path = "ftp_fxp.rs"]
mod fxp;
pub use fxp::direct;

use crate::sys;
use std::collections::BTreeMap;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
#[cfg(test)]
use std::net::SocketAddr;
use std::net::{IpAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(test)]
use std::sync::{Arc, Mutex};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const IO_TIMEOUT: Duration = Duration::from_secs(20);
/// Endings that travel as text when the transfer mode is "automatic".
// estimated: a list of this program's own
const TEXT: &str =
    "txt htm html shtml css js json xml php pl cgi asp jsp ini cfg conf bat cmd sh csv log md c h cpp pas py";

/// Settings page "FTP".
#[derive(Clone, Debug, PartialEq)]
pub struct Conf {
    pub tls: bool,
    /// how often a busy server is asked, and the seconds between two tries
    pub tries: u32,
    pub delay: u64,
    /// 0 by the file's ending, 1 as it is, 2 as text
    pub mode: u8,
    /// the data connection goes to the server; off = the server comes to us (PORT mode)
    pub passive: bool,
    /// PORT mode: only these ports of ours
    pub ports: Option<(u16, u16)>,
    /// PORT mode: the address the server is told - an address, a name, or a web page that answers with one
    pub external: String,
    /// MODE Z; .1 = not with a server in the own network
    pub pack: (bool, bool),
    /// seconds without data after which a transfer is taken up again
    pub resume: Option<u64>,
    /// every line of the talk with the server goes here
    pub log: Option<PathBuf>,
    /// lists are asked for with "-a": names with a leading dot, too
    pub hidden: bool,
    /// commands sent after the login, in order; a refused one does not end the connection
    pub init: Vec<String>,
    /// a command sent when the connection has been idle for the seconds named
    pub keep: Option<(String, u64)>,
    /// code page of the names; None = UTF-8 when the server takes it, else ANSI
    pub codepage: Option<u32>,
    /// MLSD for the listings: None = as long as the server takes it, Some(false) = never, Some(true) = always
    pub mlsd: Option<bool>,
    /// the listings of the folders seen are kept until a change of ours or a reread
    pub cache: bool,
    /// the firewall server the connection goes through (the control and the passive data connections)
    pub proxy: Option<Proxy>,
    /// minutes the server's clock is ahead: of UTC for the exact times, of this computer for plain lists
    pub time_shift: i64,
    /// TLS from the first byte: None = only on port 990
    pub implicit: Option<bool>,
    pub trust: Trust,
}

/// The kinds of firewall server. The last three speak FTP themselves and are told the server in the login:
/// USER name@server, SITE server, OPEN server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProxyKind {
    #[default]
    Http,
    Socks4,
    Socks5,
    User,
    Site,
    Open,
}

impl ProxyKind {
    pub fn from_record(s: &str) -> ProxyKind {
        match s {
            "socks" => ProxyKind::Socks5,
            "socks4" => ProxyKind::Socks4,
            "user" => ProxyKind::User,
            "site" => ProxyKind::Site,
            "open" => ProxyKind::Open,
            _ => ProxyKind::Http,
        }
    }

    pub fn record(self) -> &'static str {
        match self {
            ProxyKind::Http => "http",
            ProxyKind::Socks4 => "socks4",
            ProxyKind::Socks5 => "socks",
            ProxyKind::User => "user",
            ProxyKind::Site => "site",
            ProxyKind::Open => "open",
        }
    }

    /// The port when the address names none.
    pub fn usual_port(self) -> u16 {
        match self {
            ProxyKind::Http => 3128,
            ProxyKind::Socks4 | ProxyKind::Socks5 => 1080,
            _ => 21,
        }
    }

    /// The server is named in the login, not in a tunnel.
    pub fn by_login(self) -> bool {
        matches!(self, ProxyKind::User | ProxyKind::Site | ProxyKind::Open)
    }
}

/// A firewall server (with a login when `user` is set).
#[derive(Clone, Debug, PartialEq)]
pub struct Proxy {
    pub kind: ProxyKind,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub pass: String,
}

impl Default for Conf {
    fn default() -> Conf {
        Conf {
            tls: false,
            tries: 1,
            delay: 0,
            mode: 1,
            passive: true,
            ports: None,
            external: String::new(),
            pack: (false, true),
            resume: None,
            log: None,
            hidden: false,
            init: vec![],
            keep: None,
            codepage: None,
            mlsd: None,
            cache: false,
            proxy: None,
            time_shift: 0,
            implicit: None,
            trust: Trust::default(),
        }
    }
}

/// All a further connection to the same server needs.
#[derive(Clone)]
pub struct Login {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub pass: String,
    pub conf: Conf,
}

impl Login {
    pub fn connect(&self, stop: &AtomicBool) -> io::Result<Ftp> {
        Ftp::connect(&self.host, self.port, &self.user, &self.pass, self.conf.clone(), stop)
    }

    /// The server as addresses in this program name it: "host", "host:port", "ftps://host".
    pub fn endpoint(&self) -> String {
        let scheme = if self.conf.tls { "ftps://" } else { "" };
        format!("{scheme}{}", host_port(&self.host, self.port))
    }
}

/// "host", with ":port" unless that is the usual one; an IPv6 address in brackets.
pub fn host_port(host: &str, port: u16) -> String {
    let host = if host.contains(':') { format!("[{host}]") } else { host.to_string() };
    if port == 21 {
        host
    } else {
        format!("{host}:{port}")
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Item {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    /// sortable time key: minutes-resolution value that grows with time (e.g. ((((year*13+month)*32+day)*24+hour)*60+minute)
    pub mtime: i64,
    /// "dd.mm.yyyy hh:mm" (00:00 when the listing gives only a year), "" when unknown
    pub date: String,
    /// the rights as an octal mode (0o644), when the listing gives them
    pub mode: Option<u32>,
    /// a symbolic link: its target as the listing names it ("" when it names none)
    pub link: Option<String>,
}

pub struct Ftp {
    pub host: String,
    port: u16,
    user: String,
    /// kept for the connections made later: a transfer taken up again, transfers in the background
    pass: String,
    pub conf: Conf,
    ctl: BufReader<Channel>,
    security: Option<Security>,
    peer: IpAddr,
    /// the data travels packed (MODE Z)
    packed: bool,
    /// the server stands on text (TYPE A)
    text: bool,
    /// PORT mode: the next port of the range, and the address the server is told
    next: u16,
    outer: Option<IpAddr>,
    /// the code page the names travel in (65001 = UTF-8)
    cp: u32,
    /// when the last command went out: the keep-alive counts from here
    pub(crate) last: Instant,
    /// the listings kept (see `Conf::cache`), by folder and the listing settings
    cache: BTreeMap<String, Vec<Item>>,
    /// the automatic choice found MLSD refused once: LIST from now on (no wasted data connection)
    no_mlsd: bool,
    /// the server does not take these: (MDTM, MFMT)
    no_time: (bool, bool),
    /// all lines of the last answer
    said: String,
    /// this program ended the connection itself (see `fxp`)
    gone: bool,
}

/// The data connection: made already, or one the server still has to come to.
enum Data {
    Ready(TcpStream),
    Wait(TcpListener),
}

fn invalid(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

/// Checks the reply code class (1 = preliminary, 2 = done, 3 = need more) and returns the reply line.
fn expect(r: (u16, String), class: u16) -> io::Result<String> {
    if r.0 / 100 == class {
        Ok(r.1)
    } else {
        Err(io::Error::other(format!("unexpected reply: {}", r.1)))
    }
}

/// The three leading digits of a reply line.
fn reply_code(l: &str) -> Option<u16> {
    let b = l.as_bytes();
    if b.len() < 3 || !b[..3].iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some(b[..3].iter().fold(0, |n, d| n * 10 + (d - b'0') as u16))
}

/// The server does not know the command at all (as opposed to: it did not work for this file).
fn unknown_command(e: &io::Error) -> bool {
    reply_code(&e.to_string()).is_some_and(|c| (500..505).contains(&c))
}

/// Port from `227 ... (h1,h2,h3,h4,p1,p2)` (the IP is ignored on purpose).
fn parse_pasv(l: &str) -> Option<u16> {
    let s = match l.find('(') {
        Some(a) => &l[a + 1..],
        None => l.get(4..)?,
    };
    let s = s.trim_matches(|c: char| !c.is_ascii_digit());
    let n: Vec<u32> = s.split(',').map(|x| x.trim().parse().ok()).collect::<Option<_>>()?;
    match n[..] {
        [_, _, _, _, a, b] if a < 256 && b < 256 => Some((a * 256 + b) as u16),
        _ => None,
    }
}

/// The command that sends a server to this address for the data.
fn port_line(ip: IpAddr, port: u16) -> String {
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            format!("PORT {},{},{},{},{},{}", o[0], o[1], o[2], o[3], port >> 8, port & 255)
        }
        IpAddr::V6(v) => format!("EPRT |2|{v}|{port}|"),
    }
}

/// Port from `229 ... (|||port|)`.
fn parse_epsv(l: &str) -> Option<u16> {
    let a = l.find('(')?;
    let b = a + l[a..].find(')')?;
    let inner = &l[a + 1..b];
    inner.split(inner.chars().next()?).nth(3)?.trim().parse().ok()
}

/// One line for the log file of the page "FTP".
// ponytail: the file is opened for every line; keep it open once a log slows a transfer down
fn log(conf: &Conf, line: &str) {
    if let Some(file) = &conf.log {
        // a log that cannot be written must not stop the transfer
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(file) {
            let _ = writeln!(f, "{} {line}", chrono::Local::now().format("%d.%m.%Y %H:%M:%S"));
        }
    }
}

/// A server in the own network: there packing costs more than it saves.
fn near(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => v.is_private() || v.is_loopback() || v.is_link_local(),
        IpAddr::V6(v) => v.is_loopback() || v.segments()[0] & 0xfe00 == 0xfc00 || v.segments()[0] & 0xffc0 == 0xfe80,
    }
}

/// The connection went quiet or broke: what a transfer can be taken up again after.
fn lost(e: &io::Error) -> bool {
    use io::ErrorKind::*;
    matches!(e.kind(), TimedOut | WouldBlock | ConnectionReset | ConnectionAborted | BrokenPipe | UnexpectedEof)
        || reply_code(&e.to_string()) == Some(426)
}

/// An error of ours, not of the line to the server.
fn own(e: io::Error) -> (io::Error, bool) {
    (e, false)
}

/// Moves bytes from `r` to `w` until `total` reaches `max`. `lines`: 1 = line ends become the
/// net's (CR LF), 2 = they become this system's. An error says with `true` that it came from `r`.
fn pump(
    r: &mut dyn Read,
    w: &mut dyn Write,
    total: &mut u64,
    max: Option<u64>,
    lines: u8,
) -> Result<(), (io::Error, bool)> {
    let mut buf = vec![0u8; 32768];
    let mut out = Vec::new();
    let mut cr = false; // the last byte was a CR (kept back when lines == 2)
    loop {
        let want = max.map_or(buf.len() as u64, |m| m.saturating_sub(*total).min(buf.len() as u64)) as usize;
        let n = read_some(r, &mut buf[..want]).map_err(|e| (e, true))?;
        let part: &[u8] = match lines {
            0 => &buf[..n],
            _ => {
                convert_lines(&buf[..n], lines, &mut cr, &mut out);
                &out
            }
        };
        w.write_all(part).map_err(|e| (e, false))?;
        *total += n as u64;
        if n == 0 {
            return Ok(());
        }
    }
}

/// The most a listing may be; a bigger one is an error rather than a list cut off in the middle.
const LISTING_MAX: u64 = 64 << 20;

/// All of `r`, if it is no more than `max` bytes.
fn read_capped(r: &mut dyn Read, max: u64) -> io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    r.take(max + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > max {
        return Err(invalid("the listing is too big"));
    }
    Ok(buf)
}

/// One read into `buf`, retried while interrupted. An empty `buf` reads nothing.
fn read_some(r: &mut dyn Read, buf: &mut [u8]) -> io::Result<usize> {
    if buf.is_empty() {
        return Ok(0);
    }
    loop {
        match r.read(buf) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            other => return other,
        }
    }
}

/// The line ends of `src` in the form `lines` asks for, into `out`. `cr` carries a CR across chunks.
fn convert_lines(src: &[u8], lines: u8, cr: &mut bool, out: &mut Vec<u8>) {
    out.clear();
    for &b in src {
        match lines {
            1 if b == b'\n' && !*cr => out.push(b'\r'),
            2 if *cr && b != b'\n' => out.push(b'\r'),
            _ => {}
        }
        *cr = b == b'\r';
        if lines == 1 || !*cr {
            out.push(b);
        }
    }
    if src.is_empty() && lines == 2 && *cr {
        out.push(b'\r');
    }
}

impl Ftp {
    /// Asks again while the server says it is busy (a 4xx answer): `conf.tries` times with
    /// `conf.delay` seconds between; `stop` ends the waiting.
    pub fn connect(host: &str, port: u16, user: &str, pass: &str, conf: Conf, stop: &AtomicBool) -> io::Result<Ftp> {
        let mut n = 1;
        loop {
            match Ftp::open(host, port, user, pass, conf.clone()) {
                Err(e) if n < conf.tries && reply_code(&e.to_string()).is_some_and(|c| c / 100 == 4) => {
                    n += 1;
                    log(&conf, &format!("* the server is busy, try {n} of {} follows", conf.tries));
                    let until = Instant::now() + Duration::from_secs(conf.delay);
                    while Instant::now() < until && !stop.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    if stop.load(Ordering::Relaxed) {
                        return Err(e);
                    }
                }
                r => return r,
            }
        }
    }

    /// A new connection in place of this one, after the old one went quiet.
    fn revive(&mut self) -> io::Result<()> {
        *self = Ftp::open(&self.host, self.port, &self.user, &self.pass, self.conf.clone())?;
        Ok(())
    }

    /// 10 s connect timeout, 20 s read/write timeouts on the control connection.
    /// Reads the 220 greeting, sends USER (230 = done, 331 = send PASS), then tries "OPTS UTF8 ON" (result ignored), "TYPE I" and, when asked for, "MODE Z".
    fn open(host: &str, port: u16, user: &str, pass: &str, conf: Conf) -> io::Result<Ftp> {
        let security = conf.tls.then(|| Security::new(host, &conf.trust)).transpose()?;
        Self::open_channel(host, port, user, pass, conf, security)
    }

    fn open_channel(
        host: &str,
        port: u16,
        user: &str,
        pass: &str,
        conf: Conf,
        security: Option<Security>,
    ) -> io::Result<Ftp> {
        if conf.tls != security.is_some() {
            return Err(invalid("Missing FTPS configuration"));
        }
        let implicit = conf.implicit.unwrap_or(port == 990);
        let (s, peer) = match &conf.proxy {
            Some(p) if p.kind.by_login() => {
                // such a server reads along to pass on the data connections: once TLS hides PASV and PORT from it, no
                // listing and no file gets through. Without TLS nobody asked to go on.
                if conf.tls {
                    return Err(invalid("FTPS does not work through a firewall server of this type"));
                }
                straight(&p.host, p.port)?
            }
            _ => dial(&conf, host, port)?,
        };
        s.set_read_timeout(Some(IO_TIMEOUT))?;
        s.set_write_timeout(Some(IO_TIMEOUT))?;
        log(&conf, &format!("* {host}:{port} ({peer})"));
        let (user, pass) = (user.to_string(), pass.to_string());
        let init = conf.init.clone();
        let mut f = Ftp {
            host: host.into(),
            port,
            user,
            pass,
            conf,
            ctl: BufReader::new(Channel::plain(s)),
            security,
            peer,
            packed: false,
            text: false,
            next: 0,
            outer: None,
            cp: 65001,
            last: Instant::now(),
            cache: BTreeMap::new(),
            no_mlsd: false,
            no_time: (false, false),
            said: String::new(),
            gone: false,
        };
        if implicit {
            if let Some(tls) = &f.security {
                f.ctl.get_mut().secure(tls)?;
            }
        }
        let greeting = f.reply()?;
        expect(greeting, 2)?;
        if f.security.is_some() && !implicit {
            f.auth_tls()?;
        }
        f.login()?;
        f.negotiate()?;
        f.run_init(&init);
        Ok(f)
    }

    /// AUTH TLS on the plain control connection, then the control connection is encrypted.
    fn auth_tls(&mut self) -> io::Result<()> {
        let (code, _) = self.cmd("AUTH TLS")?;
        if code != 234 || !self.ctl.buffer().is_empty() {
            return Err(invalid("FTPS: AUTH TLS failed"));
        }
        self.ctl.get_mut().secure(self.security.as_ref().unwrap())?;
        Ok(())
    }

    /// The login, through the firewall server where that wants its own first; FTPS also protects the data channel.
    fn login(&mut self) -> io::Result<()> {
        let (mut user, pass) = (self.user.clone(), self.pass.clone());
        if let Some(p) = self.conf.proxy.clone().filter(|p| p.kind.by_login()) {
            if !p.user.is_empty() {
                self.sign_in(&p.user, &p.pass)?;
            }
            let target = host_port(&self.host, self.port);
            match p.kind {
                ProxyKind::User => user = format!("{user}@{target}"),
                // refused: the login of the server is not sent to somebody else
                ProxyKind::Site => drop(self.ok(&format!("SITE {target}"), 2)?),
                _ => drop(self.ok(&format!("OPEN {target}"), 2)?),
            }
        }
        self.sign_in(&user, &pass)?;
        if self.security.is_some() {
            self.ok("PBSZ 0", 2)?;
            self.ok("PROT P", 2)?;
        }
        Ok(())
    }

    /// USER, then PASS if asked for.
    fn sign_in(&mut self, user: &str, pass: &str) -> io::Result<()> {
        let (code, line) = self.cmd(&format!("USER {user}"))?;
        match code {
            230 => Ok(()),
            331 => {
                let r = self.cmd(&format!("PASS {pass}"))?;
                expect(r, 2).map(|_| ())
            }
            _ => Err(io::Error::other(format!("unexpected reply: {line}"))),
        }
    }

    /// Codepage, binary transfer type and packing (MODE Z) for this connection.
    fn negotiate(&mut self) -> io::Result<()> {
        let utf8 = self.cmd("OPTS UTF8 ON").is_ok();
        self.cp = self.conf.codepage.unwrap_or(if utf8 { 65001 } else { 0 });
        let r = self.cmd("TYPE I")?;
        expect(r, 2)?;
        if self.conf.pack.0 && !(self.conf.pack.1 && near(self.peer)) {
            // a server that does not know it simply goes on unpacked
            self.packed = self.cmd("MODE Z").is_ok_and(|r| r.0 / 100 == 2);
        }
        Ok(())
    }

    /// The commands of the settings; a refused one changes nothing.
    fn run_init(&mut self, init: &[String]) {
        for c in init {
            let verb = c.split_whitespace().next().unwrap_or("").to_ascii_uppercase();
            if self.security.is_none() || !matches!(verb.as_str(), "PROT" | "PBSZ" | "CCC" | "AUTH" | "REIN") {
                let _ = self.cmd(c);
            }
        }
    }

    /// One reply line without line ending (lossy UTF-8, bounded length).
    fn line(&mut self) -> io::Result<String> {
        let mut buf = Vec::new();
        let n = (&mut self.ctl).take(8192).read_until(b'\n', &mut buf)?;
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "FTP connection closed"));
        }
        Ok(String::from_utf8_lossy(&buf).trim_end().to_string())
    }

    /// Reads a (possibly multi-line) reply; 4xx/5xx become an error carrying the server's line.
    fn reply(&mut self) -> io::Result<(u16, String)> {
        let mut l = self.line()?;
        self.said = l.clone();
        let code = reply_code(&l).ok_or_else(|| invalid(format!("bad FTP reply: {l}")))?;
        if l.as_bytes().get(3) == Some(&b'-') {
            let pre = l[..3].to_string();
            let mut done = false;
            for _ in 0..10_000 {
                l = self.line()?;
                self.said += &format!("\n{l}");
                if l.starts_with(&pre) && l.as_bytes().get(3).is_none_or(|&b| b == b' ') {
                    done = true;
                    break;
                }
            }
            if !done {
                return Err(invalid("FTP reply too long"));
            }
        }
        // no password reaches the log or a message, also not in an answer that repeats it
        let secret = |p: &str| !p.is_empty() && l.contains(p);
        let known = secret(&self.pass) || self.conf.proxy.as_ref().is_some_and(|p| secret(&p.pass));
        let safe = if known { format!("{code} ***") } else { l.clone() };
        log(&self.conf, &format!("< {safe}"));
        if code >= 400 {
            return Err(io::Error::other(safe));
        }
        Ok((code, l))
    }

    /// Sends a command and reads its reply.
    fn cmd(&mut self, line: &str) -> io::Result<(u16, String)> {
        self.say(line)?;
        let r = self.reply();
        self.last = Instant::now();
        r
    }

    /// Sends a command; its reply is to be read.
    fn say(&mut self, line: &str) -> io::Result<()> {
        if line.contains(['\r', '\n']) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "line break in FTP command"));
        }
        // the password never reaches the log
        match line.split_whitespace().next().is_some_and(|s| s.eq_ignore_ascii_case("PASS")) {
            true => log(&self.conf, "> PASS ***"),
            false => log(&self.conf, &format!("> {line}")),
        }
        let text = format!("{line}\r\n");
        let bytes = match self.cp {
            65001 => text.into_bytes(),
            cp => sys::encode(cp, &text).unwrap_or_else(|| text.into_bytes()),
        };
        self.ctl.get_mut().write_all(&bytes)?;
        self.ctl.get_mut().flush()
    }

    /// Sends the keep-alive command of the settings when the connection has been idle for its time.
    pub fn keep(&mut self) -> io::Result<()> {
        match self.keep_in() {
            Some(left) if left.is_zero() => {
                let (cmd, _) = self.conf.keep.clone().unwrap_or_default();
                self.cmd(&cmd).map(|_| ())
            }
            _ => Ok(()),
        }
    }

    /// The time until the keep-alive command is due; None = the settings have none.
    pub fn keep_in(&self) -> Option<Duration> {
        let (_, secs) = self.conf.keep.as_ref()?;
        Some(Duration::from_secs(*secs).saturating_sub(self.last.elapsed()))
    }

    /// Sends `line` and requires a reply of the given class.
    fn ok(&mut self, line: &str, class: u16) -> io::Result<String> {
        let r = self.cmd(line)?;
        expect(r, class)
    }

    /// The address the server is told in PORT mode when the settings name one.
    fn outer(&mut self) -> io::Result<Option<IpAddr>> {
        let s = self.conf.external.trim().to_string();
        if s.is_empty() || self.outer.is_some() {
            return Ok(self.outer);
        }
        let ip: Option<IpAddr> = if s.starts_with("http://") || s.starts_with("https://") {
            // a web page that answers with the address; the system's curl fetches it
            let out =
                crate::sys::quiet(std::process::Command::new("curl").args(["-L", "-s", "-f", "-m", "10"]).arg(&s))
                    .output()?;
            let page = String::from_utf8_lossy(&out.stdout).into_owned();
            page.split(|c: char| !(c.is_ascii_hexdigit() || c == '.' || c == ':'))
                .find_map(|t| t.parse().ok())
                .filter(|ip: &IpAddr| !ip.is_unspecified())
        } else {
            s.parse().ok().or_else(|| (s.as_str(), 0).to_socket_addrs().ok()?.next().map(|a| a.ip()))
        };
        self.outer = Some(ip.ok_or_else(|| invalid(format!("FTP: no address behind {s}")))?);
        Ok(self.outer)
    }

    /// PORT mode: a port of ours for the server to come to.
    fn listen(&mut self) -> io::Result<TcpListener> {
        let me = self.ctl.get_ref().socket.local_addr()?.ip();
        let l = match self.conf.ports {
            Some((a, b)) if a <= b => {
                let mut found = None;
                for _ in a..=b {
                    let p = if (a..=b).contains(&self.next) { self.next } else { a };
                    self.next = if p == b { a } else { p + 1 };
                    if let Ok(l) = TcpListener::bind((me, p)) {
                        found = Some(l);
                        break;
                    }
                }
                found.ok_or_else(|| {
                    io::Error::new(io::ErrorKind::AddrInUse, format!("FTP: no free port from {a} to {b}"))
                })?
            }
            _ => TcpListener::bind((me, 0))?,
        };
        let port = l.local_addr()?.port();
        let line = port_line(self.outer()?.unwrap_or(me), port);
        self.ok(&line, 2)?;
        Ok(l)
    }

    /// Prepares the data connection: passive (PASV, else EPSV) to the control peer's IP, or a port of ours.
    fn data_conn(&mut self) -> io::Result<Data> {
        if !self.conf.passive {
            return self.listen().map(Data::Wait);
        }
        let port = match self.ok("PASV", 2).and_then(|l| parse_pasv(&l).ok_or_else(|| invalid("bad PASV reply"))) {
            Ok(p) => p,
            Err(_) => {
                let l = self.ok("EPSV", 2)?;
                parse_epsv(&l).ok_or_else(|| invalid("bad EPSV reply"))?
            }
        };
        // to the server's address, through the firewall server when the settings name one
        let host = if self.peer.is_unspecified() { self.host.clone() } else { self.peer.to_string() };
        dial(&self.conf, &host, port).map(|(s, _)| Data::Ready(s))
    }

    /// The data connection once the server said that it starts.
    fn data_open(&mut self, d: Data) -> io::Result<Channel> {
        let s = match d {
            Data::Ready(s) => s,
            Data::Wait(l) => {
                l.set_nonblocking(true)?;
                let until = Instant::now() + IO_TIMEOUT;
                loop {
                    match l.accept() {
                        // only the server itself may come
                        Ok((s, from)) if from.ip() == self.peer => {
                            s.set_nonblocking(false)?;
                            break s;
                        }
                        Ok(_) => {}
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < until => {
                            std::thread::sleep(Duration::from_millis(5))
                        }
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                            return Err(io::Error::new(
                                e.kind(),
                                "FTP: the server did not come for the data (PORT mode); the passive mode may help",
                            ));
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
        };
        // the time without data after which a transfer is taken up again
        let quiet = self.conf.resume.map_or(IO_TIMEOUT, |s| Duration::from_secs(s.max(1)));
        s.set_read_timeout(Some(quiet))?;
        s.set_write_timeout(Some(quiet))?;
        let mut channel = Channel::plain(s);
        if let Some(tls) = &self.security {
            channel.secure(tls)?;
        }
        Ok(channel)
    }

    /// Sets the server to text or binary for this file; true = text.
    fn kind(&mut self, path: &str) -> io::Result<bool> {
        let text = self.as_text(path);
        if text != self.text {
            self.ok(if text { "TYPE A" } else { "TYPE I" }, 2)?;
            self.text = text;
        }
        Ok(text)
    }

    /// PWD -> the path inside the quotes of the 257 reply.
    pub fn pwd(&mut self) -> io::Result<String> {
        let l = self.ok("PWD", 2)?;
        let s = l.get(4..).unwrap_or("");
        let s = &s[s.find('"').ok_or_else(|| invalid("bad PWD reply"))? + 1..];
        let (mut out, mut it) = (String::new(), s.chars().peekable());
        while let Some(c) = it.next() {
            if c != '"' {
                out.push(c);
            } else if it.peek() == Some(&'"') {
                out.push('"');
                it.next();
            } else {
                return Ok(out);
            }
        }
        Err(invalid("bad PWD reply"))
    }

    pub fn cwd(&mut self, dir: &str) -> io::Result<()> {
        self.ok(&format!("CWD {dir}"), 2).map(|_| ())
    }

    /// Bytes of a file on the server.
    pub fn size(&mut self, path: &str) -> io::Result<u64> {
        let l = self.ok(&format!("SIZE {path}"), 2)?;
        l.get(4..).and_then(|s| s.trim().parse().ok()).ok_or_else(|| invalid("bad SIZE reply"))
    }

    /// Entries of `dir` (CWD dir, then LIST over a data connection); "." and ".." are left out.
    pub fn list(&mut self, dir: &str) -> io::Result<Vec<Item>> {
        // the listing settings are part of the key: a change of them asks again
        let key = format!("{}{}{dir}", self.conf.hidden as u8, self.conf.mlsd.map_or(2, |m| m as u8));
        if self.conf.cache {
            if let Some(v) = self.cache.get(&key) {
                return Ok(v.clone());
            }
        }
        let items = self.fetch(dir)?;
        if self.conf.cache {
            self.cache.insert(key, items.clone());
        }
        Ok(items)
    }

    /// The listing of `dir` from the server: MLSD where the settings and the server allow it, else LIST.
    fn fetch(&mut self, dir: &str) -> io::Result<Vec<Item>> {
        self.cwd(dir)?;
        let mut items = self.fetch_listing()?;
        self.resolve_links(dir, &mut items)?;
        Ok(items)
    }

    fn fetch_listing(&mut self) -> io::Result<Vec<Item>> {
        if self.conf.mlsd != Some(false) && !self.no_mlsd {
            match self.listing("MLSD") {
                // a server without MLSD answers with a 5xx line: the automatic choice falls back to LIST, and keeps to it
                Err(e) if self.conf.mlsd.is_none() && reply_code(&e.to_string()).is_some_and(|c| c / 100 == 5) => {
                    self.no_mlsd = true
                }
                r => return r,
            }
        }
        self.listing(if self.conf.hidden { "LIST -a" } else { "LIST" })
    }

    /// A link is a folder when the server takes a CWD to it. Only the links cost a command.
    // ponytail: beyond the first 200 links of a folder they all count as files, so that a huge one still opens
    fn resolve_links(&mut self, dir: &str, items: &mut [Item]) -> io::Result<()> {
        let mut any = false;
        for i in items.iter_mut().filter(|i| i.link.is_some()).take(200) {
            any = true;
            i.is_dir = self.cwd(&format!("{}/{}", dir.trim_end_matches('/'), i.name)).is_ok();
        }
        if any {
            self.cwd(dir)?;
        }
        Ok(())
    }

    /// One listing command over a data connection, read in the names' code page.
    fn listing(&mut self, cmd: &str) -> io::Result<Vec<Item>> {
        let d = self.data_conn()?;
        self.ok(cmd, 1)?;
        let d = self.data_open(d)?;
        let mut r: Box<dyn Read> = if self.packed { Box::new(flate2::read::ZlibDecoder::new(d)) } else { Box::new(d) };
        let got = read_capped(&mut *r, LISTING_MAX);
        drop(r);
        // the final reply is read either way, so that the control connection stays in step
        let fin = self.reply();
        let buf = got?;
        expect(fin?, 2)?;
        let (y, m) = today();
        let text = names_text(self.cp, &buf);
        let shift = self.conf.time_shift;
        let items = match cmd {
            "MLSD" => text.lines().filter_map(|l| parse_mlsd(l, shift)).collect::<Vec<_>>(),
            _ => text.lines().filter_map(|l| parse_line(l, y, m)).map(|i| shifted(i, shift)).collect(),
        };
        Ok(items.into_iter().filter(|i| i.name != "." && i.name != "..").collect())
    }

    /// RETR into `w`; with `max` the transfer stops after that many bytes (close the data connection, then read and ignore the final reply). Returns the bytes that came.
    /// A binary transfer that goes quiet is taken up again where it stopped, over a new connection.
    pub fn get(&mut self, path: &str, w: &mut dyn Write, max: Option<u64>) -> io::Result<u64> {
        self.get_at(path, w, max, 0)
    }

    /// `get` behind the first `from` bytes, which `w` already has. Text transfers cannot go on in the middle.
    pub fn get_at(&mut self, path: &str, w: &mut dyn Write, max: Option<u64>, from: u64) -> io::Result<u64> {
        let (mut total, mut again) = (from, 0);
        loop {
            let text = self.kind(path)?;
            if text && from > 0 {
                return Err(invalid("a text transfer cannot be resumed"));
            }
            match self.get_part(path, w, max, &mut total, text) {
                Err((e, true)) if !text && again < self.conf.tries && self.conf.resume.is_some() => {
                    again += 1;
                    log(&self.conf, &format!("* no data ({e}): {path} goes on at byte {total}"));
                    self.revive()?;
                }
                r => return r.map(|_| total - from).map_err(|e| e.0),
            }
        }
    }

    /// One go at a download; an error with `true` = the line went quiet and the final reply was not waited for.
    fn get_part(
        &mut self,
        path: &str,
        w: &mut dyn Write,
        max: Option<u64>,
        total: &mut u64,
        text: bool,
    ) -> Result<(), (io::Error, bool)> {
        let d = self.data_conn().map_err(own)?;
        if *total > 0 {
            self.ok(&format!("REST {total}"), 3).map_err(own)?;
        }
        self.ok(&format!("RETR {path}"), 1).map_err(own)?;
        let d = self.data_open(d).map_err(own)?;
        let mut r: Box<dyn Read> = if self.packed { Box::new(flate2::read::ZlibDecoder::new(d)) } else { Box::new(d) };
        let res = pump(&mut *r, w, total, max, if text && !cfg!(windows) { 2 } else { 0 });
        drop(r);
        match res {
            // the final reply may never come: the caller makes a new connection
            Err((e, true)) if self.conf.resume.is_some() && lost(&e) => return Err((e, true)),
            Err((e, _)) => {
                let _ = self.reply();
                return Err(own(e));
            }
            Ok(()) => {}
        }
        let fin = self.reply();
        if !max.is_some_and(|m| *total >= m) {
            // "426": the server gave up in the middle - that, too, is taken up again
            let fin = fin.map_err(|e| {
                let gone = self.conf.resume.is_some() && lost(&e);
                (e, gone)
            })?;
            expect(fin, 2).map_err(own)?;
        }
        Ok(())
    }

    /// STOR from `r`, which has the first `from` bytes in common with the server. Returns the size it comes to.
    /// A binary transfer that breaks goes on behind what the server has.
    pub fn put_at<R: Read + Seek>(&mut self, path: &str, r: &mut R, from: u64) -> io::Result<u64> {
        self.cache.clear();
        let (mut total, mut again) = (from, 0);
        r.seek(SeekFrom::Start(from))?;
        loop {
            let text = self.kind(path)?;
            if text && from > 0 {
                return Err(invalid("a text transfer cannot be resumed"));
            }
            match self.put_part(path, r, &mut total, text) {
                Err((e, true)) if !text && again < self.conf.tries && self.conf.resume.is_some() => {
                    again += 1;
                    self.revive()?;
                    total = self.size(path).unwrap_or(0);
                    log(&self.conf, &format!("* the transfer broke ({e}): {path} goes on at byte {total}"));
                    r.seek(SeekFrom::Start(total))?;
                }
                res => return res.map(|_| total).map_err(|e| e.0),
            }
        }
    }

    /// One go at an upload; with `total` above 0 it is added to what the server has.
    fn put_part(&mut self, path: &str, r: &mut dyn Read, total: &mut u64, text: bool) -> Result<(), (io::Error, bool)> {
        let d = self.data_conn().map_err(own)?;
        self.ok(&format!("{} {path}", if *total > 0 { "APPE" } else { "STOR" }), 1).map_err(own)?;
        let mut d = self.data_open(d).map_err(own)?;
        let lines = text as u8;
        let res = if self.packed {
            let mut z = flate2::write::ZlibEncoder::new(&mut d, flate2::Compression::fast());
            pump(r, &mut z, total, None, lines).and_then(|_| z.finish().map(|_| ()).map_err(own))
        } else {
            pump(r, &mut d, total, None, lines)
        };
        let res = res.and_then(|_| d.finish().map_err(own));
        drop(d);
        match res {
            Err((e, false)) if self.conf.resume.is_some() && lost(&e) => return Err((e, true)),
            Err((e, _)) => {
                let _ = self.reply();
                return Err(own(e));
            }
            Ok(()) => {}
        }
        let fin = self.reply().and_then(|r| expect(r, 2));
        fin.map(|_| ()).map_err(|e| {
            let gone = self.conf.resume.is_some() && lost(&e);
            (e, gone)
        })
    }

    pub fn mkdir(&mut self, path: &str) -> io::Result<()> {
        self.cache.clear();
        self.ok(&format!("MKD {path}"), 2).map(|_| ())
    }

    pub fn rmdir(&mut self, path: &str) -> io::Result<()> {
        self.cache.clear();
        self.ok(&format!("RMD {path}"), 2).map(|_| ())
    }

    pub fn delete(&mut self, path: &str) -> io::Result<()> {
        self.cache.clear();
        self.ok(&format!("DELE {path}"), 2).map(|_| ())
    }

    pub fn rename(&mut self, from: &str, to: &str) -> io::Result<()> {
        self.cache.clear();
        self.ok(&format!("RNFR {from}"), 3)?;
        self.ok(&format!("RNTO {to}"), 2).map(|_| ())
    }

    /// SITE CHMOD: the rights as an octal mode, e.g. 0o644.
    pub fn chmod(&mut self, path: &str, mode: u32) -> io::Result<()> {
        self.cache.clear();
        self.ok(&format!("SITE CHMOD {mode:o} {path}"), 2).map(|_| ())
    }

    /// Whether the server has something of this name, also what its listing hides (names with a leading dot).
    pub fn exists(&mut self, path: &str) -> io::Result<bool> {
        let (dir, name) = split_path(path);
        self.cache.clear();
        Ok(self.list(dir)?.iter().any(|i| i.name == name) || self.size(path).is_ok() || self.cwd(path).is_ok())
    }

    /// The exact time of a file: MLSD gave it already, else MDTM is asked; the listing's rough one is the last resort.
    pub fn time(&mut self, path: &str, it: &Item) -> i64 {
        let exact = it.mtime != 0 && !self.no_mlsd && self.conf.mlsd != Some(false);
        if exact || self.no_time.0 {
            return it.mtime;
        }
        match self.cmd(&format!("MDTM {path}")) {
            Ok((213, l)) => {
                stamp14(l.get(4..).unwrap_or("").trim()).map_or(it.mtime, |t| t - self.conf.time_shift * 60)
            }
            Err(e) => {
                self.no_time.0 = unknown_command(&e);
                it.mtime
            }
            Ok(_) => it.mtime,
        }
    }

    /// Gives a file on the server its time, where the server can: MFMT, or the older form of MDTM.
    pub fn set_time(&mut self, path: &str, secs: i64) {
        let Some(t) = chrono::DateTime::from_timestamp(secs + self.conf.time_shift * 60, 0) else { return };
        let t = t.format("%Y%m%d%H%M%S");
        if self.no_time.1 {
            return;
        }
        self.cache.clear();
        if let Err(e) = self.cmd(&format!("MFMT {t} {path}")) {
            let older = self.cmd(&format!("MDTM {t} {path}"));
            self.no_time.1 = unknown_command(&e) && older.is_err();
        }
    }

    /// Whether this file travels as text: then its size changes on the way and it cannot be resumed.
    pub fn as_text(&self, path: &str) -> bool {
        let ext = split_path(path).1.rsplit_once('.').map_or(String::new(), |x| x.1.to_ascii_lowercase());
        match self.conf.mode {
            0 => TEXT.split(' ').any(|t| t == ext),
            m => m == 2,
        }
    }

    /// Any command line for the raw command window; the whole answer comes back. Refused are commands that need a
    /// data connection and those whose state this program keeps: a REST or TYPE behind its back would spoil the next transfer.
    pub fn raw(&mut self, line: &str) -> io::Result<String> {
        const OWN: &str = "PORT EPRT PASV EPSV LIST NLST MLSD RETR STOR STOU APPE REST TYPE MODE STRU USER PASS ACCT REIN AUTH PBSZ PROT CCC";
        let verb = line.split_whitespace().next().unwrap_or("").to_ascii_uppercase();
        if OWN.split(' ').any(|o| o == verb) {
            return Err(invalid(format!("{verb}: this program sends that itself")));
        }
        self.cache.clear();
        self.cmd(line)?;
        let said = std::mem::take(&mut self.said);
        Ok(if self.pass.is_empty() { said } else { said.replace(&self.pass, "***") })
    }

    /// Forgets the listings kept (the person asked for a reread).
    pub fn forget(&mut self) {
        self.cache.clear();
    }

    /// Sends QUIT, ignores errors.
    pub fn quit(mut self) {
        let _ = self.cmd("QUIT");
    }
}

/// (year, month) of today (UTC) from the system clock.
fn today() -> (i32, u32) {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let z = secs.div_euclid(86400) + 719_468; // days since 0000-03-01
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    ((yoe + era * 400 + (m <= 2) as i64) as i32, m as u32)
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// Whitespace-separated tokens (at most `max`), each with the rest of the string after it.
fn toks(s: &str, max: usize) -> Vec<(&str, &str)> {
    let (mut v, mut rest) = (Vec::new(), s);
    while v.len() < max {
        let t = rest.trim_start();
        if t.is_empty() {
            break;
        }
        let end = t.find(char::is_whitespace).unwrap_or(t.len());
        v.push((&t[..end], &t[end..]));
        rest = &t[end..];
    }
    v
}

fn is_num(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn item(name: &str, is_dir: bool, size: u64, (y, mo, d, h, mi): (i64, i64, i64, i64, i64)) -> Option<Item> {
    if name.is_empty()
        || !(1..=12).contains(&mo)
        || !(1..=31).contains(&d)
        || !(0..24).contains(&h)
        || !(0..60).contains(&mi)
    {
        return None;
    }
    Some(Item {
        name: name.to_string(),
        is_dir,
        size,
        mtime: crate::fsops::local_stamp(y, mo, d, h, mi, 0),
        date: format!("{d:02}.{mo:02}.{y:04} {h:02}:{mi:02}"),
        ..Default::default()
    })
}

/// "hh:mm" or "hh:mmAM" / "hh:mmPM".
fn hhmm(t: &str) -> Option<(i64, i64)> {
    let u = t.to_ascii_uppercase();
    let (body, pm) = match (u.strip_suffix("PM"), u.strip_suffix("AM")) {
        (Some(b), _) => (b, Some(true)),
        (_, Some(b)) => (b, Some(false)),
        _ => (u.as_str(), None),
    };
    let (h, m) = body.split_once(':')?;
    let (h, m): (i64, i64) = (h.parse().ok()?, m.parse().ok()?);
    Some((pm.map_or(h, |pm| h % 12 + if pm { 12 } else { 0 }), m))
}

/// `drwxr-xr-x 2 owner group 4096 Jan 12 14:33 name`
fn parse_unix(line: &str, year: i32, month: u32) -> Option<Item> {
    let t = toks(line, 10);
    let perm = t.first()?.0;
    let kind = perm.chars().next()?;
    if perm.len() < 10 || !matches!(kind, '-' | 'd' | 'l' | 'b' | 'c' | 'p' | 's') {
        return None;
    }
    // "<size> <Mon> <day> <time|year> <name>": find the month token between two numbers
    let i = (2..t.len().saturating_sub(2))
        .find(|&i| MONTHS.iter().any(|m| m.eq_ignore_ascii_case(t[i].0)) && is_num(t[i - 1].0) && is_num(t[i + 1].0))?;
    let mo = MONTHS.iter().position(|m| m.eq_ignore_ascii_case(t[i].0))? as i64 + 1;
    let (day, tm) = (t[i + 1].0.parse().ok()?, t[i + 2].0);
    let ts = match tm.split_once(':') {
        Some((h, m)) => {
            let y = if mo as u32 > month { year - 1 } else { year };
            (y as i64, mo, day, h.parse().ok()?, m.parse().ok()?)
        }
        None => (tm.parse().ok()?, mo, day, 0, 0),
    };
    let name = t[i + 2].1.trim_start();
    let (name, link) = match name.split_once(" -> ") {
        Some((n, target)) if kind == 'l' => (n, Some(target.to_string())),
        _ if kind == 'l' => (name, Some(String::new())),
        _ => (name, None),
    };
    let mut it = item(name, kind == 'd', t[i - 1].0.parse().unwrap_or(0), ts)?;
    it.mode = rwx_mode(&perm[1..]);
    it.link = link;
    Some(it)
}

/// The rights of a Unix listing ("rwxr-xr-x") as an octal mode. s and t count as execute, S and T do not.
fn rwx_mode(s: &str) -> Option<u32> {
    let b = s.as_bytes();
    if b.len() != 9 {
        return None;
    }
    Some((0..9).fold(0, |m, i| if matches!(b[i], b'-' | b'S' | b'T') { m } else { m | 1 << (8 - i) }))
}

/// `01-12-20  02:33PM       <DIR>          name` / `01-12-2020  02:33PM  12345 file.txt`
fn parse_dos(line: &str) -> Option<Item> {
    let t = toks(line, 3);
    if t.len() < 3 {
        return None;
    }
    let (mo, rest) = t[0].0.split_once('-')?;
    let (d, y) = rest.split_once('-')?;
    let (mo, d, mut y): (i64, i64, i64) = (mo.parse().ok()?, d.parse().ok()?, y.parse().ok()?);
    if y < 100 {
        y += if y < 70 { 2000 } else { 1900 };
    }
    let (h, mi) = hhmm(t[1].0)?;
    let (is_dir, size) = if t[2].0.eq_ignore_ascii_case("<DIR>") { (true, 0) } else { (false, t[2].0.parse().ok()?) };
    item(t[2].1.trim_start(), is_dir, size, (y, mo, d, h, mi))
}

/// One line of a LIST reply: Unix "ls -l" style (`drwxr-xr-x 2 owner group 4096 Jan 12 14:33 name with spaces`, `-rw-r--r-- 1 o g 123 Jan 12 2020 file`, symlinks `lrwxrwxrwx ... name -> target` are reported under `name` as a folder=false entry) and MS-DOS/IIS style (`01-12-20  02:33PM       <DIR>          name`, `01-12-2020  02:33PM  12345 file.txt`). `year`/`month` are today's (a "Mon dd hh:mm" entry without a year belongs to `year`, or to `year - 1` if its month is later than `month`). None for lines that are no entry (e.g. "total 12").
pub fn parse_line(line: &str, year: i32, month: u32) -> Option<Item> {
    let line = line.trim_end_matches(['\r', '\n']);
    if line.starts_with(|c: char| c.is_ascii_digit()) {
        parse_dos(line)
    } else {
        parse_unix(line, year, month)
    }
}

/// One line of an MLSD listing: "fact=value;fact=value; name" (RFC 3659). Folders, files and symbolic links count.
/// The modify times are UTC unless the server is `shift` minutes ahead of it. Shown in this computer's zone.
pub fn parse_mlsd(line: &str, shift: i64) -> Option<Item> {
    let (facts, name) = line.trim_end_matches(['\r', '\n']).split_once(' ')?;
    let (mut kind, mut size, mut modify, mut mode) = ("file", 0u64, "", None);
    for f in facts.split(';') {
        match f.split_once('=') {
            Some((k, v)) if k.eq_ignore_ascii_case("type") => kind = v,
            Some((k, v)) if k.eq_ignore_ascii_case("size") => size = v.parse().unwrap_or(0),
            Some((k, v)) if k.eq_ignore_ascii_case("modify") => modify = v,
            Some((k, v)) if k.eq_ignore_ascii_case("unix.mode") => mode = u32::from_str_radix(v, 8).ok(),
            _ => {}
        }
    }
    let lower = kind.to_ascii_lowercase();
    const SLINK: &str = "os.unix=slink";
    let (is_dir, link) = match lower.as_str() {
        "dir" => (true, None),
        "file" => (false, None),
        // "cdir" and "pdir" are the folder itself and its parent; devices are left out
        _ if lower.starts_with(SLINK) => (false, Some(kind[SLINK.len()..].trim_start_matches(':').to_string())),
        _ => return None,
    };
    if name.is_empty() {
        return None;
    }
    let secs = stamp14(modify).map_or(0, |t| t - shift * 60);
    let mut it = at(name, is_dir, size, secs);
    it.mode = mode;
    it.link = link;
    Some(it)
}

/// The Unix seconds of "YYYYMMDDhhmmss" (UTC), maybe with fractions of a second behind it.
fn stamp14(s: &str) -> Option<i64> {
    let t = chrono::NaiveDateTime::parse_from_str(s.get(..14)?, "%Y%m%d%H%M%S").ok()?;
    Some(t.and_utc().timestamp())
}

/// An entry with its Unix time (0 = not known); the date text is in this computer's zone.
fn at(name: &str, is_dir: bool, size: u64, secs: i64) -> Item {
    Item { name: name.to_string(), is_dir, size, mtime: secs, date: date_text(secs), ..Default::default() }
}

pub fn date_text(secs: i64) -> String {
    let t = chrono::DateTime::from_timestamp(secs, 0).filter(|_| secs != 0);
    t.map_or(String::new(), |t| t.with_timezone(&chrono::Local).format("%d.%m.%Y %H:%M").to_string())
}

/// A LIST entry with the server's clock put right.
// ponytail: old files have only a day in such a list, which reads as 00:00; those stay on their day
fn shifted(mut i: Item, shift: i64) -> Item {
    if shift != 0 && !i.date.ends_with("00:00") {
        i.mtime -= shift * 60;
        i.date = date_text(i.mtime);
    }
    i
}

/// The folder and the name of a path on the server.
pub fn split_path(path: &str) -> (&str, &str) {
    match path.trim_end_matches('/').rsplit_once('/') {
        Some(("", n)) => ("/", n),
        Some(x) => x,
        None => ("/", path.trim_end_matches('/')),
    }
}

/// The names of a listing in the code page `cp` (65001 = UTF-8); a code page the system cannot read falls back to UTF-8.
pub fn names_text(cp: u32, b: &[u8]) -> String {
    match cp {
        65001 => String::from_utf8_lossy(b).into_owned(),
        cp => sys::decode(cp, b).unwrap_or_else(|| String::from_utf8_lossy(b).into_owned()),
    }
}

/// A connection to host:port and the address it went to.
fn straight(host: &str, port: u16) -> io::Result<(TcpStream, IpAddr)> {
    let mut last = io::Error::new(io::ErrorKind::NotFound, "host has no address");
    for a in (host, port).to_socket_addrs()? {
        match TcpStream::connect_timeout(&a, CONNECT_TIMEOUT) {
            Ok(s) => return Ok((s, a.ip())),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// A connection to host:port, straight or through the tunnel of the firewall server of the settings.
/// Returns the stream and the address of the server itself (a proxy's address is not that).
fn dial(conf: &Conf, host: &str, port: u16) -> io::Result<(TcpStream, IpAddr)> {
    let Some(p) = conf.proxy.as_ref().filter(|p| !p.kind.by_login()) else {
        return straight(host, port);
    };
    // behind a firewall the name may only be known to the firewall server: then it gets the name instead of an address
    let known = (host, port).to_socket_addrs().ok().and_then(|mut a| a.next());
    let ip = known.map_or(IpAddr::from([0, 0, 0, 0]), |a| a.ip());
    let target = known.map_or(host.to_string(), |a| a.ip().to_string());
    let (mut s, _) = straight(&p.host, p.port)?;
    s.set_read_timeout(Some(CONNECT_TIMEOUT))?;
    s.set_write_timeout(Some(CONNECT_TIMEOUT))?;
    match p.kind {
        ProxyKind::Http => http_connect(&mut s, p, &target, port)?,
        ProxyKind::Socks5 => socks5(&mut s, p, &target, port)?,
        // SOCKS4a gives the name to the firewall server, which looks it up itself
        _ => socks4(&mut s, p, host, port)?,
    }
    Ok((s, ip))
}

/// Asks an HTTP firewall server for a tunnel to host:port (the CONNECT method, Basic login when set).
fn http_connect(s: &mut TcpStream, p: &Proxy, host: &str, port: u16) -> io::Result<()> {
    let target = if host.contains(':') { format!("[{host}]:{port}") } else { format!("{host}:{port}") };
    let mut req = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n");
    if !p.user.is_empty() {
        req += &format!("Proxy-Authorization: Basic {}\r\n", base64(format!("{}:{}", p.user, p.pass).as_bytes()));
    }
    req += "\r\n";
    s.write_all(req.as_bytes())?;
    // the answer's head is read byte by byte, so that nothing of the tunnel is read away
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut b = [0u8];
        if head.len() > 8192 || s.read(&mut b)? == 0 {
            return Err(io::Error::other("the firewall server gave no answer"));
        }
        head.push(b[0]);
    }
    let line = String::from_utf8_lossy(&head).lines().next().unwrap_or("").to_string();
    match line.split_whitespace().nth(1) {
        Some("200") => Ok(()),
        _ => Err(io::Error::other(format!("firewall server: {line}"))),
    }
}

/// The SOCKS5 handshake (RFC 1928, user name and password per RFC 1929) for host:port by name.
fn socks5(s: &mut TcpStream, p: &Proxy, host: &str, port: u16) -> io::Result<()> {
    let refused = |what: &str| io::Error::other(format!("SOCKS5: {what}"));
    if p.user.is_empty() {
        s.write_all(&[5, 1, 0])?;
    } else {
        s.write_all(&[5, 2, 0, 2])?;
    }
    let mut r = [0u8; 2];
    s.read_exact(&mut r)?;
    match r[1] {
        0 => {}
        2 => {
            let (u, w) = (p.user.as_bytes(), p.pass.as_bytes());
            if u.len() > 255 || w.len() > 255 {
                return Err(refused("the name or the password is too long"));
            }
            let mut m = vec![1, u.len() as u8];
            m.extend_from_slice(u);
            m.push(w.len() as u8);
            m.extend_from_slice(w);
            s.write_all(&m)?;
            s.read_exact(&mut r)?;
            if r[1] != 0 {
                return Err(refused("the user name or the password was refused"));
            }
        }
        _ => return Err(refused("the server takes no login method of ours")),
    }
    let h = host.as_bytes();
    if h.len() > 255 {
        return Err(refused("the host name is too long"));
    }
    let mut req = vec![5, 1, 0, 3, h.len() as u8];
    req.extend_from_slice(h);
    req.extend_from_slice(&port.to_be_bytes());
    s.write_all(&req)?;
    let mut head = [0u8; 4];
    s.read_exact(&mut head)?;
    if head[1] != 0 {
        return Err(refused(&format!("the server refused the connection (code {})", head[1])));
    }
    // the address the server answers with, and its port
    let len = match head[3] {
        1 => 4,
        4 => 16,
        3 => {
            let mut n = [0u8];
            s.read_exact(&mut n)?;
            n[0] as usize
        }
        _ => return Err(refused("bad address in the answer")),
    };
    let mut rest = vec![0u8; len + 2];
    s.read_exact(&mut rest)
}

/// SOCKS4a (the host name goes to the firewall server): no password, only the user id.
fn socks4(s: &mut TcpStream, p: &Proxy, host: &str, port: u16) -> io::Result<()> {
    let refused = |what: &str| io::Error::other(format!("SOCKS4: {what}"));
    if host.len() > 255 || host.contains('\0') || p.user.contains('\0') {
        return Err(refused("the name or the user id is not allowed"));
    }
    let mut req = vec![4, 1];
    req.extend_from_slice(&port.to_be_bytes());
    req.extend_from_slice(&[0, 0, 0, 1]); // 0.0.0.1 marks the SOCKS4a form with a name
    req.extend_from_slice(p.user.as_bytes());
    req.push(0);
    req.extend_from_slice(host.as_bytes());
    req.push(0);
    s.write_all(&req)?;
    let mut r = [0u8; 8];
    s.read_exact(&mut r)?;
    match r[1] {
        90 => Ok(()),
        code => Err(refused(&format!("the server refused the connection (code {code})"))),
    }
}

/// Standard base64 with padding (the Basic login of an HTTP firewall server).
pub fn base64(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    b.chunks(3)
        .flat_map(|c| {
            let n = c.iter().enumerate().fold(0u32, |n, (i, &x)| n | (x as u32) << (16 - 8 * i));
            (0..4).map(move |i| if i <= c.len() { T[((n >> (18 - 6 * i)) & 63) as usize] as char } else { '=' })
        })
        .collect()
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
pub type FakeFs = Arc<Mutex<BTreeMap<String, Option<Vec<u8>>>>>; // absolute path -> Some(bytes) for a file, None for a folder

#[cfg(test)]
fn fake_path(cwd: &str, arg: &str) -> String {
    let full = if arg.starts_with('/') { arg.to_string() } else { format!("{cwd}/{arg}") };
    let mut parts: Vec<&str> = Vec::new();
    for s in full.split('/') {
        match s {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    format!("/{}", parts.join("/"))
}

#[cfg(test)]
fn fake_parent(p: &str) -> String {
    match p.rsplit_once('/') {
        Some((a, _)) if !a.is_empty() => a.to_string(),
        _ => "/".to_string(),
    }
}

/// A file that holds "->/path" plays a link to that path.
#[cfg(test)]
fn fake_link(v: &Option<Vec<u8>>) -> Option<String> {
    v.as_ref()?.strip_prefix(b"->").map(|t| String::from_utf8_lossy(t).to_string())
}

#[cfg(test)]
fn fake_listing(fs: &FakeFs, dir: &str, all: bool) -> String {
    let mut s = String::from("total 0\r\n");
    for (k, v) in fs.lock().unwrap().iter() {
        if k != "/" && !k.starts_with("/.") && fake_parent(k) == dir {
            let name = &k[k.rfind('/').unwrap_or(0) + 1..];
            if name.starts_with('.') && !all {
                continue;
            }
            let link = fake_link(v);
            let t = if link.is_some() { 'l' } else { v.as_ref().map_or('d', |_| '-') };
            let to = link.map_or(String::new(), |l| format!(" -> {l}"));
            let size = v.as_ref().map_or(4096, |b| b.len());
            s += &format!("{t}rwxr-xr-x 1 owner group {size} Jan 12 2020 {name}{to}\r\n");
        }
    }
    s
}

#[cfg(test)]
fn fake_mlsd(fs: &FakeFs, dir: &str) -> String {
    let mut s = String::new();
    for (k, v) in fs.lock().unwrap().iter() {
        if k != "/" && !k.starts_with("/.") && fake_parent(k) == dir {
            let name = &k[k.rfind('/').unwrap_or(0) + 1..];
            let (t, size) = (if v.is_none() { "dir" } else { "file" }, v.as_ref().map_or(0, |b| b.len()));
            s += &format!("type={t};size={size};modify=20200112100000; {name}\r\n");
        }
    }
    s
}

/// Where the fake server's data connection comes from: a port of its own (PASV) or one of the client's (PORT).
#[cfg(test)]
enum FakeData {
    Listen(TcpListener),
    Dial(SocketAddr),
}

#[cfg(test)]
fn fake_open(d: FakeData) -> io::Result<TcpStream> {
    match d {
        FakeData::Listen(l) => Ok(l.accept()?.0),
        FakeData::Dial(a) => TcpStream::connect(a),
    }
}

/// Takes a one-time marker ("/.stall", "/.cut") out of the fake file system.
#[cfg(test)]
fn fake_once(fs: &FakeFs, mark: &str) -> bool {
    fs.lock().unwrap().remove(mark).is_some()
}

#[cfg(test)]
fn fake_kind(fs: &FakeFs, p: &str) -> Option<bool> {
    fs.lock().unwrap().get(p).map(|v| v.is_none()) // Some(true) = folder
}

/// What one control connection of the fake server keeps between its commands.
#[cfg(test)]
struct FakeSession {
    fs: FakeFs,
    w: TcpStream,
    cwd: String,
    data: Option<FakeData>,
    rnfr: Option<String>,
    packed: bool,
    rest: usize,
}

#[cfg(test)]
fn fake_session(s: TcpStream, fs: FakeFs) -> io::Result<()> {
    let mut rd = BufReader::new(s.try_clone()?);
    let mut w = s;
    // "/.busy": that many connections are turned away first
    if let Some(Some(n)) = fs.lock().unwrap().get_mut("/.busy") {
        if n[0] > 0 {
            n[0] -= 1;
            return w.write_all(b"421 too many users\r\n");
        }
    }
    let mut ses = FakeSession { fs, w, cwd: "/".to_string(), data: None, rnfr: None, packed: false, rest: 0 };
    ses.w.write_all(b"220 fake ftp\r\n")?;
    let mut line = String::new();
    loop {
        line.clear();
        if rd.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let l = line.trim_end();
        // every command is kept under "/.seen" for the tests
        if let Some(Some(seen)) = ses.fs.lock().unwrap().get_mut("/.seen") {
            seen.extend_from_slice(format!("{l}\n").as_bytes());
        }
        let (c, arg) = l.split_once(' ').unwrap_or((l, ""));
        let c = c.to_ascii_uppercase();
        if c == "QUIT" {
            ses.w.write_all(b"221 bye\r\n")?;
            return Ok(());
        }
        let p = fake_path(&ses.cwd, arg);
        let r = ses.command(&c, arg, &p)?;
        ses.w.write_all(format!("{r}\r\n").as_bytes())?;
    }
}

#[cfg(test)]
impl FakeSession {
    /// The reply to one command (`c` in upper case, `arg` as sent, `p` the path it names).
    fn command(&mut self, c: &str, arg: &str, p: &str) -> io::Result<String> {
        Ok(match c {
            // a server without MLSD unless the test asks for it with "/.mlsd"
            "MLSD" if !self.fs.lock().unwrap().contains_key("/.mlsd") => "502 not implemented".into(),
            "USER" => "331 password please".into(),
            "PASS" => "230 welcome".into(),
            "OPTS" | "TYPE" => "200 ok".into(),
            "MODE" => {
                self.packed = arg.eq_ignore_ascii_case("Z");
                "200 ok".into()
            }
            "REST" => {
                self.rest = arg.parse().unwrap_or(0);
                "350 restarting".into()
            }
            "SIZE" => self.size(p),
            // the times set are kept beside the files, as "/.time<path>"
            "MFMT" => {
                let (t, path) = arg.split_once(' ').unwrap_or((arg, ""));
                let key = format!("/.time{}", fake_path(&self.cwd, path));
                self.fs.lock().unwrap().insert(key, Some(t.as_bytes().to_vec()));
                format!("213 Modify={t}; {path}")
            }
            "MDTM" => match self.fs.lock().unwrap().get(&format!("/.time{p}")) {
                Some(Some(t)) => format!("213 {}", String::from_utf8_lossy(t)),
                _ => "213 20200112100000".into(),
            },
            "PWD" => format!("257 \"{}\" is current", self.cwd),
            "CWD" | "CDUP" => self.change_dir(c, p),
            "PASV" => self.pasv()?,
            "PORT" => self.port(arg),
            "LIST" | "MLSD" | "RETR" => self.transfer(c, arg, p)?,
            "STOR" | "APPE" => self.store(c, p)?,
            "MKD" => self.mkd(p),
            "RMD" => self.rmd(p),
            "DELE" => self.dele(p),
            "RNFR" => self.rename_from(p),
            "RNTO" => self.rename_to(p),
            "SITE" if self.fs.lock().unwrap().contains_key("/.nochmod") => "504 no".into(),
            // SITE CHMOD 644 /path: the path must exist
            "SITE" => match arg.split_once(' ').and_then(|(_, rest)| rest.split_once(' ')) {
                Some((_, path)) if self.fs.lock().unwrap().contains_key(&fake_path(&self.cwd, path)) => {
                    "200 chmod ok".into()
                }
                _ => "550 no such file".into(),
            },
            _ => "502 not implemented".into(),
        })
    }

    fn size(&self, p: &str) -> String {
        if self.fs.lock().unwrap().contains_key("/.nosize") {
            return "502 not implemented".into();
        }
        match self.fs.lock().unwrap().get(p) {
            Some(Some(b)) => format!("213 {}", b.len()),
            _ => "550 no such file".into(),
        }
    }

    fn change_dir(&mut self, c: &str, p: &str) -> String {
        let p = if c == "CDUP" { fake_parent(&self.cwd) } else { p.to_string() };
        let p = self.fs.lock().unwrap().get(&p).and_then(fake_link).unwrap_or(p);
        if fake_kind(&self.fs, &p) == Some(true) {
            self.cwd = p;
            "250 ok".into()
        } else {
            "550 no such folder".into()
        }
    }

    fn pasv(&mut self) -> io::Result<String> {
        let l = TcpListener::bind("127.0.0.1:0")?;
        let pt = l.local_addr()?.port();
        self.data = Some(FakeData::Listen(l));
        Ok(format!("227 Entering Passive Mode (127,0,0,1,{},{})", pt >> 8, pt & 255))
    }

    fn port(&mut self, arg: &str) -> String {
        // "/.noport": this server goes nowhere it is sent
        if self.fs.lock().unwrap().contains_key("/.noport") {
            return "500 illegal PORT".into();
        }
        let n: Vec<u16> = arg.split(',').filter_map(|x| x.parse().ok()).collect();
        match n[..] {
            [a, b, c, d, hi, lo] => {
                self.data =
                    Some(FakeData::Dial(SocketAddr::from(([a as u8, b as u8, c as u8, d as u8], hi * 256 + lo))));
                "200 ok".into()
            }
            _ => "501 bad PORT".into(),
        }
    }

    /// LIST, MLSD and RETR: the bytes go out over the data connection set up before.
    fn transfer(&mut self, c: &str, arg: &str, p: &str) -> io::Result<String> {
        let bytes = if c == "LIST" {
            Some(fake_listing(&self.fs, &self.cwd, arg == "-a").into_bytes())
        } else if c == "MLSD" {
            Some(fake_mlsd(&self.fs, &self.cwd).into_bytes())
        } else {
            self.fs.lock().unwrap().get(p).cloned().flatten()
        };
        let from = std::mem::take(&mut self.rest);
        Ok(match (bytes, self.data.take()) {
            (None, _) => "550 no such file".into(),
            (_, None) => "425 use PASV or PORT first".into(),
            (Some(bytes), Some(way)) => {
                self.w.write_all(b"150 opening data connection\r\n")?;
                let d = fake_open(way)?;
                self.send(c, d, &bytes[from.min(bytes.len())..])
            }
        })
    }

    fn send(&self, c: &str, mut d: TcpStream, bytes: &[u8]) -> String {
        if c == "RETR" && fake_once(&self.fs, "/.stall") {
            // half of it, then nothing: the client has to come again
            let _ = d.write_all(&bytes[..bytes.len() / 2]);
            std::thread::sleep(Duration::from_millis(2500));
            return "426 stalled".into();
        }
        let ok = if self.packed {
            let mut z = flate2::write::ZlibEncoder::new(d, flate2::Compression::fast());
            z.write_all(bytes).is_ok() && z.finish().is_ok()
        } else {
            d.write_all(bytes).is_ok()
        };
        if ok {
            "226 done".into()
        } else {
            "426 aborted".into()
        }
    }

    /// STOR and APPE: the file is stored when its folder exists and it is not a folder itself.
    fn store(&mut self, c: &str, p: &str) -> io::Result<String> {
        let storable = fake_kind(&self.fs, &fake_parent(p)) == Some(true) && fake_kind(&self.fs, p) != Some(true);
        match (storable, self.data.take()) {
            (false, _) => Ok("550 cannot store".into()),
            (_, None) => Ok("425 use PASV or PORT first".into()),
            (true, Some(way)) => self.receive(c, way, p),
        }
    }

    fn receive(&mut self, c: &str, way: FakeData, p: &str) -> io::Result<String> {
        self.w.write_all(b"150 send data\r\n")?;
        let d = fake_open(way)?;
        let cut = fake_once(&self.fs, "/.cut");
        let mut buf = Vec::new();
        let mut from: Box<dyn Read> =
            if self.packed { Box::new(flate2::read::ZlibDecoder::new(d)) } else { Box::new(d) };
        if cut {
            // the first 1000 bytes arrive, then the line breaks
            (&mut from).take(1000).read_to_end(&mut buf)?;
        } else {
            from.read_to_end(&mut buf)?;
        }
        // "/.lose": the last byte is lost, and nobody says so
        if fake_once(&self.fs, "/.lose") {
            buf.pop();
        }
        let mut g = self.fs.lock().unwrap();
        match g.get_mut(p) {
            Some(Some(old)) if c == "APPE" => old.extend(buf),
            _ => {
                g.insert(p.to_string(), Some(buf));
            }
        }
        drop(g);
        drop(from);
        Ok(if cut { "426 cut".into() } else { "226 stored".into() })
    }

    fn mkd(&self, p: &str) -> String {
        if fake_kind(&self.fs, p).is_none() && fake_kind(&self.fs, &fake_parent(p)) == Some(true) {
            self.fs.lock().unwrap().insert(p.to_string(), None);
            format!("257 \"{p}\" created")
        } else {
            "550 cannot create".into()
        }
    }

    fn rmd(&self, p: &str) -> String {
        let mut g = self.fs.lock().unwrap();
        let pre = format!("{p}/");
        if p != "/" && g.get(p) == Some(&None) && !g.keys().any(|k| k.starts_with(&pre)) {
            g.remove(p);
            "250 removed".into()
        } else {
            "550 cannot remove (missing or not empty)".into()
        }
    }

    fn dele(&self, p: &str) -> String {
        let mut g = self.fs.lock().unwrap();
        if matches!(g.get(p), Some(Some(_))) {
            g.remove(p);
            "250 deleted".into()
        } else {
            "550 no such file".into()
        }
    }

    fn rename_from(&mut self, p: &str) -> String {
        if fake_kind(&self.fs, p).is_some() {
            self.rnfr = Some(p.to_string());
            "350 ready for RNTO".into()
        } else {
            "550 no such file".into()
        }
    }

    fn rename_to(&mut self, p: &str) -> String {
        let Some(from) = self.rnfr.take() else {
            return "503 RNFR first".into();
        };
        let mut g = self.fs.lock().unwrap();
        // "/.norename": no file gets this name; "/.replace": what is there gives way, as most servers do it
        if g.get("/.norename").is_some_and(|v| v.as_deref() == Some(p.as_bytes()))
            || (g.contains_key(p) && !g.contains_key("/.replace"))
            || g.get(&fake_parent(p)) != Some(&None)
        {
            return "550 cannot rename".into();
        }
        let pre = format!("{from}/");
        let moved: Vec<String> = g.keys().filter(|k| **k == from || k.starts_with(&pre)).cloned().collect();
        for k in moved {
            let v = g.remove(&k).unwrap_or(None);
            g.insert(format!("{p}{}", &k[from.len()..]), v);
        }
        "250 renamed".into()
    }
}

/// Starts the fake server on 127.0.0.1 with a free port, in a detached thread; it serves any number of connections (one thread each). Accepts any user/password. Returns (port, shared file system).
#[cfg(test)]
pub fn fake_server(files: &[(&str, &[u8])]) -> (u16, FakeFs) {
    let mut m: BTreeMap<String, Option<Vec<u8>>> = BTreeMap::new();
    m.insert("/".into(), None);
    for (path, bytes) in files {
        let parts: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        let mut cur = String::new();
        for (i, part) in parts.iter().enumerate() {
            cur.push('/');
            cur.push_str(part);
            if i + 1 < parts.len() {
                m.entry(cur.clone()).or_insert(None);
            }
        }
        m.insert(cur, Some(bytes.to_vec()));
    }
    m.insert("/.seen".into(), Some(Vec::new()));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let fs: FakeFs = Arc::new(Mutex::new(m));
    let shared = fs.clone();
    std::thread::spawn(move || {
        for s in listener.incoming().flatten() {
            let fs = shared.clone();
            std::thread::spawn(move || {
                let _ = fake_session(s, fs);
            });
        }
    });
    (port, fs)
}

#[cfg(test)]
#[path = "ftp_tls_tests.rs"]
mod tls_tests;

#[cfg(test)]
#[path = "ftp_proxy_tests.rs"]
mod proxy_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_talks_to_fake_server() {
        let big: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let (port, fs) = fake_server(&[
            ("/pub/a.txt", b"hello"),
            ("/pub/big.bin", big.as_slice()),
            ("/pub/sub dir/x", b"x"),
            ("/top.txt", b"top"),
        ]);
        let mut ftp =
            Ftp::connect("127.0.0.1", port, "user", "secret", Conf::default(), &AtomicBool::new(false)).unwrap();
        assert_eq!(ftp.pwd().unwrap(), "/");

        let mut root = ftp.list("/").unwrap();
        root.sort_by(|a, b| a.name.cmp(&b.name));
        let names: Vec<(&str, bool, u64)> = root.iter().map(|i| (i.name.as_str(), i.is_dir, i.size)).collect();
        assert_eq!(names, [("pub", true, 4096), ("top.txt", false, 3)]);
        assert_eq!(root[1].date, "12.01.2020 00:00");

        let mut sub = ftp.list("/pub").unwrap();
        sub.sort_by(|a, b| a.name.cmp(&b.name));
        let names: Vec<(&str, bool, u64)> = sub.iter().map(|i| (i.name.as_str(), i.is_dir, i.size)).collect();
        assert_eq!(names, [("a.txt", false, 5), ("big.bin", false, 300_000), ("sub dir", true, 4096)]);

        let mut out = Vec::new();
        assert_eq!(ftp.get("/pub/a.txt", &mut out, None).unwrap(), 5);
        assert_eq!(out, b"hello");
        let mut out = Vec::new();
        assert_eq!(ftp.get("/pub/big.bin", &mut out, None).unwrap(), 300_000);
        assert_eq!(out, big);

        let mut out = Vec::new();
        assert_eq!(ftp.get("/pub/big.bin", &mut out, Some(3)).unwrap(), 3);
        assert_eq!(out, &big[..3]);
        assert_eq!(ftp.list("/pub").unwrap().len(), 3, "connection still usable after a cut transfer");

        assert_eq!(ftp.put_at("/pub/new.txt", &mut io::Cursor::new(b"uploaded".to_vec()), 0).unwrap(), 8);
        assert_eq!(fs.lock().unwrap().get("/pub/new.txt"), Some(&Some(b"uploaded".to_vec())));

        ftp.mkdir("/pub/d").unwrap();
        assert_eq!(fs.lock().unwrap().get("/pub/d"), Some(&None));
        ftp.rename("/pub/new.txt", "/pub/d/n2.txt").unwrap();
        assert!(fs.lock().unwrap().get("/pub/new.txt").is_none());
        assert!(ftp.rmdir("/pub/d").unwrap_err().to_string().contains("550"), "not empty");
        ftp.rename("/pub/sub dir", "/pub/sub2").unwrap();
        assert!(fs.lock().unwrap().contains_key("/pub/sub2/x") && !fs.lock().unwrap().contains_key("/pub/sub dir"));
        ftp.delete("/pub/d/n2.txt").unwrap();
        ftp.rmdir("/pub/d").unwrap();
        assert!(fs.lock().unwrap().get("/pub/d").is_none());

        let e = ftp.mkdir("evil\r\nDELE /top.txt").unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
        assert!(fs.lock().unwrap().contains_key("/top.txt"));
        assert!(ftp.cwd("/nope").unwrap_err().to_string().contains("550"));
        assert_eq!(ftp.pwd().unwrap(), "/pub", "still usable after errors");

        assert_eq!(parse_pasv("227 Entering Passive Mode (10,0,0,5,19,137)."), Some(5001));
        assert_eq!(parse_pasv("227 Entering Passive Mode 10,0,0,5,19,137"), Some(5001));
        assert_eq!(parse_pasv("227 nonsense"), None);
        assert_eq!(parse_epsv("229 Entering Extended Passive Mode (|||6446|)"), Some(6446));
        assert_eq!(parse_epsv("229 nonsense"), None);
        ftp.quit();
    }

    /// The settings of the page "FTP", one after the other.
    #[test]
    fn settings_of_the_page() {
        let big: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let (port, fs) = fake_server(&[("/a.txt", b"x\r\ny"), ("/big.bin", big.as_slice())]);
        let mark = |name: &str, n: u8| fs.lock().unwrap().insert(name.to_string(), Some(vec![n]));
        let has = |name: &str| fs.lock().unwrap().get(name).cloned().flatten();
        let go = AtomicBool::new(false);
        let dir = std::env::temp_dir().join(format!("twin-panel-ftpconf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("ftp.log");
        let _ = std::fs::remove_file(&file);
        let said = || std::fs::read_to_string(&file).unwrap_or_default();
        let conf = |f: &dyn Fn(&mut Conf)| {
            let mut c = Conf { log: Some(file.clone()), ..Conf::default() };
            f(&mut c);
            c
        };
        let open = |c: Conf| Ftp::connect("127.0.0.1", port, "user", "secret", c, &go);

        // PORT mode: the server comes to a port of ours out of the range; the log holds the talk but not the password
        let mut ftp = open(conf(&|c| {
            c.passive = false;
            c.ports = Some((41000, 41999));
        }))
        .unwrap();
        assert_eq!(ftp.list("/").unwrap().len(), 2);
        let mut out = Vec::new();
        ftp.get("/big.bin", &mut out, None).unwrap();
        assert_eq!(out, big);
        let log = said();
        let ports: Vec<u16> = log
            .lines()
            .filter_map(|l| l.split("> PORT 127,0,0,1,").nth(1))
            .map(|p| p.split(',').fold(0, |n, x| n * 256 + x.parse::<u16>().unwrap()))
            .collect();
        // the first listing tries MLSD (refused by this server) before LIST: three data connections, then no MLSD again
        assert!(
            ports.len() == 3
                && ports.iter().all(|p| (41000..=41999).contains(p))
                && ports[0] != ports[1]
                && ports[1] != ports[2],
            "{log}"
        );
        assert_eq!(log.matches("> MLSD").count(), 1, "{log}");
        assert!(
            log.contains("> PASS ***") && !log.contains("secret") && log.contains("< 226") && !log.contains("PASV"),
            "{log}"
        );
        // ... under the address the settings name
        ftp.conf.external = "192.0.2.7".into();
        assert_eq!(ftp.outer().unwrap(), Some("192.0.2.7".parse().unwrap()));
        ftp.quit();
        let mut ftp = open(conf(&|c| {
            c.passive = false;
            c.external = "localhost".into();
        }))
        .unwrap();
        assert!(ftp.outer().unwrap().is_some_and(|ip| ip.is_loopback()));
        ftp.quit();
        let mut ftp = open(conf(&|c| {
            c.passive = false;
            c.external = "127.0.0.1".into();
        }))
        .unwrap();
        assert_eq!(ftp.list("/").unwrap().len(), 2);
        ftp.quit();

        // packed transfers, but not with a server in the own network when the settings say so
        open(conf(&|c| c.pack = (true, true))).unwrap().quit();
        assert!(!said().contains("> MODE Z"));
        let mut ftp = open(conf(&|c| c.pack = (true, false))).unwrap();
        assert!(said().contains("> MODE Z"));
        assert_eq!(ftp.list("/").unwrap().len(), 2);
        let mut out = Vec::new();
        ftp.get("/big.bin", &mut out, None).unwrap();
        assert_eq!(out, big);
        ftp.put_at("/packed.bin", &mut io::Cursor::new(big.clone()), 0).unwrap();
        assert_eq!(has("/packed.bin"), Some(big.clone()));
        ftp.quit();
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        assert!(near(ip("192.168.1.5")) && near(ip("10.0.0.1")) && near(ip("fe80::1")) && near(ip("fd00::1")));
        assert!(!near(ip("8.8.8.8")) && !near(ip("2001:db8::1")));

        // text travels with the net's line ends; "automatic" goes by the ending
        let mut ftp = open(conf(&|c| c.mode = 2)).unwrap();
        assert_eq!(ftp.put_at("/t.bin", &mut io::Cursor::new(b"x\ny\r\nz".to_vec()), 0).unwrap(), 6);
        assert_eq!(has("/t.bin"), Some(b"x\r\ny\r\nz".to_vec()));
        let mut out = Vec::new();
        ftp.get("/a.txt", &mut out, None).unwrap();
        assert_eq!(out, if cfg!(windows) { &b"x\r\ny"[..] } else { &b"x\ny"[..] });
        ftp.quit();
        let n = said().matches("> TYPE A").count();
        let mut ftp = open(conf(&|c| c.mode = 0)).unwrap();
        for name in ["/u.txt", "/u.bin", "/v.HTML"] {
            ftp.put_at(name, &mut io::Cursor::new(b"1\n2".to_vec()), 0).unwrap();
        }
        assert_eq!(
            (has("/u.txt"), has("/u.bin"), has("/v.HTML")),
            (Some(b"1\r\n2".to_vec()), Some(b"1\n2".to_vec()), Some(b"1\r\n2".to_vec()))
        );
        assert_eq!(said().matches("> TYPE A").count(), n + 2);
        ftp.quit();

        // a busy server is asked again, as often as the settings say, with the pause between; "cancel" ends the waiting
        mark("/.busy", 2);
        let e = open(conf(&|c| c.tries = 2)).err().unwrap();
        assert!(e.to_string().starts_with("421"), "{e}");
        mark("/.busy", 2);
        open(conf(&|c| c.tries = 3)).unwrap().quit();
        mark("/.busy", 1);
        let t = Instant::now();
        open(conf(&|c| {
            c.tries = 2;
            c.delay = 1;
        }))
        .unwrap()
        .quit();
        assert!(t.elapsed() >= Duration::from_secs(1));
        mark("/.busy", 1);
        go.store(true, Ordering::Relaxed);
        let e = open(conf(&|c| {
            c.tries = 5;
            c.delay = 30;
        }))
        .err()
        .unwrap();
        assert!(e.to_string().starts_with("421") && t.elapsed() < Duration::from_secs(20), "{e}");
        go.store(false, Ordering::Relaxed);
        mark("/.busy", 0);

        // a download that goes quiet is taken up again where it stopped - when the settings say so
        mark("/.stall", 0);
        let mut ftp = open(conf(&|c| c.tries = 3)).unwrap();
        let e = ftp.get("/big.bin", &mut Vec::new(), None).unwrap_err();
        assert!(e.to_string().starts_with("426"), "{e}");
        ftp.quit();
        mark("/.stall", 0);
        let mut ftp = open(conf(&|c| {
            c.tries = 3;
            c.resume = Some(1);
        }))
        .unwrap();
        let mut out = Vec::new();
        assert_eq!(ftp.get("/big.bin", &mut out, None).unwrap(), 300_000);
        assert_eq!(out, big);
        assert!(said().contains("> REST 150000"), "{}", said());

        // an upload that breaks goes on behind what the server has
        mark("/.cut", 0);
        assert_eq!(ftp.put_at("/up.bin", &mut io::Cursor::new(big.clone()), 0).unwrap(), 300_000);
        assert_eq!(has("/up.bin"), Some(big.clone()));
        assert!(said().contains("> SIZE /up.bin") && said().contains("> APPE /up.bin"), "{}", said());

        // a second connection to the same server, for a transfer beside this one
        ftp.quit();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_listing_over_the_cap_is_an_error() {
        let mut at_cap: &[u8] = b"0123456789";
        assert_eq!(read_capped(&mut at_cap, 10).unwrap(), b"0123456789");
        let mut over: &[u8] = b"01234567890";
        assert_eq!(read_capped(&mut over, 10).unwrap_err().to_string(), "the listing is too big");
    }

    #[test]
    fn listing_lines() {
        let (y, m) = (2024, 6);
        let i = parse_line("drwxr-xr-x 2 owner group 4096 Jan 12 14:33 name with spaces", y, m).unwrap();
        assert_eq!((i.name.as_str(), i.is_dir, i.size), ("name with spaces", true, 4096));
        assert_eq!(i.date, "12.01.2024 14:33");

        let f = parse_line("-rw-r--r-- 1 o g 123 Jan 12 2020 file", y, m).unwrap();
        assert_eq!((f.name.as_str(), f.is_dir, f.size), ("file", false, 123));
        assert_eq!(f.date, "12.01.2020 00:00");
        assert!(f.mtime < i.mtime);

        // year rollover: December is later than June -> last year; June itself -> this year
        assert_eq!(parse_line("-rw-r--r-- 1 o g 1 Dec 25 10:00 x", y, m).unwrap().date, "25.12.2023 10:00");
        assert_eq!(parse_line("-rw-r--r-- 1 o g 1 Jun 30 10:00 x", y, m).unwrap().date, "30.06.2024 10:00");

        let l = parse_line("lrwxrwxrwx 1 o g 11 Jan 12 2020 link name -> some/target dir", y, m).unwrap();
        assert_eq!((l.name.as_str(), l.is_dir, l.size), ("link name", false, 11));

        let d = parse_line("01-12-20  02:33PM       <DIR>          name", y, m).unwrap();
        assert_eq!((d.name.as_str(), d.is_dir, d.size), ("name", true, 0));
        assert_eq!(d.date, "12.01.2020 14:33");
        let d = parse_line("01-12-2020  02:33PM  12345 file with space.txt", y, m).unwrap();
        assert_eq!((d.name.as_str(), d.is_dir, d.size), ("file with space.txt", false, 12345));
        assert_eq!(d.date, "12.01.2020 14:33");
        assert_eq!(parse_line("01-12-2020  12:05AM  1 a", y, m).unwrap().date, "12.01.2020 00:05");

        for junk in [
            "total 12",
            "",
            "   ",
            "drwxr-xr-x",
            "-rw-r--r-- 1 o g 1 Foo 12 2020 x",
            "日本語 ünï",
            "99-99-99 99:99 <DIR> x",
        ] {
            assert_eq!(parse_line(junk, y, m), None, "{junk:?}");
        }
        let (ty, tm) = today();
        assert!(ty >= 2024 && (1..=12).contains(&tm));
    }
}
