//! The FTP server of the tests: it keeps its files in memory and knows what the client asks for.
use super::*;

pub type FakeFs = Arc<Mutex<BTreeMap<String, Option<Vec<u8>>>>>; // absolute path -> Some(bytes) for a file, None for a folder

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

fn fake_parent(p: &str) -> String {
    match p.rsplit_once('/') {
        Some((a, _)) if !a.is_empty() => a.to_string(),
        _ => "/".to_string(),
    }
}

/// A file that holds "->/path" plays a link to that path.
fn fake_link(v: &Option<Vec<u8>>) -> Option<String> {
    v.as_ref()?.strip_prefix(b"->").map(|t| String::from_utf8_lossy(t).to_string())
}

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
enum FakeData {
    Listen(TcpListener),
    Dial(SocketAddr),
}

fn fake_open(d: FakeData) -> io::Result<TcpStream> {
    match d {
        FakeData::Listen(l) => Ok(l.accept()?.0),
        FakeData::Dial(a) => TcpStream::connect(a),
    }
}

/// Takes a one-time marker ("/.stall", "/.cut") out of the fake file system.
fn fake_once(fs: &FakeFs, mark: &str) -> bool {
    fs.lock().unwrap().remove(mark).is_some()
}

fn fake_kind(fs: &FakeFs, p: &str) -> Option<bool> {
    fs.lock().unwrap().get(p).map(|v| v.is_none()) // Some(true) = folder
}

/// What one control connection of the fake server keeps between its commands.
struct FakeSession {
    fs: FakeFs,
    w: TcpStream,
    cwd: String,
    data: Option<FakeData>,
    rnfr: Option<String>,
    packed: bool,
    rest: usize,
}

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
